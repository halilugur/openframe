use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use openframe_core::{
    detect_hardware_encoder, extract_peaks, extract_thumbnail, probe_media, BundledTools,
};
use openframe_cut::{
    add_marker, add_media, compute_pieces_and_duration, run_project_export, set_shape,
    ExportRequest,
};
use openframe_project::{
    load_opn, new_opn_file, save_opn, Clip, MediaInfo, Transform as ClipTransform,
};
use serde_json::{json, Map};
use tiny_skia::Pixmap;
use tokio::process::Command;

const W: u32 = 1920;
const H: u32 = 1080;

fn load_font(candidates: &[&str]) -> Result<FontVec, Box<dyn std::error::Error>> {
    for path in candidates {
        if let Ok(bytes) = fs::read(path) {
            if let Ok(font) = FontVec::try_from_vec_and_index(bytes, 0) {
                return Ok(font);
            }
        }
    }
    Err("No usable system font found".into())
}

fn blend_pixel(buf: &mut [u8], x: i32, y: i32, r: u8, g: u8, b: u8, a: f32) {
    if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 || a <= 0.001 {
        return;
    }
    let idx = ((y as usize * W as usize) + x as usize) * 4;
    let sa = a.clamp(0.0, 1.0);
    let inv = 1.0 - sa;
    let sr = r as f32 * sa;
    let sg = g as f32 * sa;
    let sb = b as f32 * sa;
    buf[idx] = (sr + buf[idx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 1] = (sg + buf[idx + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 2] = (sb + buf[idx + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 3] = (sa * 255.0 + buf[idx + 3] as f32 * inv).round().clamp(0.0, 255.0) as u8;
}

fn measure_tracked(font: &FontVec, size: f32, text: &str, tracking_px: f32) -> f32 {
    let scaled = font.as_scaled(PxScale::from(size));
    let mut w = 0.0f32;
    let mut prev = None;
    let chars: Vec<char> = text.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            w += scaled.kern(p, gid);
        }
        w += scaled.h_advance(gid);
        if i + 1 < chars.len() {
            w += tracking_px;
        }
        prev = Some(gid);
    }
    w
}

fn draw_text_tracked(
    pm: &mut Pixmap,
    font: &FontVec,
    size: f32,
    text: &str,
    x: f32,
    baseline_y: f32,
    rgba: [u8; 4],
    tracking_px: f32,
    center: bool,
) {
    let scaled = font.as_scaled(PxScale::from(size));
    let total_w = if center {
        measure_tracked(font, size, text, tracking_px)
    } else {
        0.0
    };
    let mut pen_x = if center { x - total_w * 0.5 } else { x };
    let alpha_scale = rgba[3] as f32 / 255.0;
    let buf = pm.data_mut();
    let mut prev = None;

    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, gid);
        }
        let glyph = gid.with_scale_and_position(
            PxScale::from(size),
            ab_glyph::point(pen_x, baseline_y),
        );
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                blend_pixel(buf, px, py, rgba[0], rgba[1], rgba[2], cov * alpha_scale);
            });
        }
        pen_x += scaled.h_advance(gid) + tracking_px;
        prev = Some(gid);
    }
}

fn draw_cinema_text(
    pm: &mut Pixmap,
    font: &FontVec,
    size: f32,
    text: &str,
    x: f32,
    y: f32,
    rgb: [u8; 3],
    tracking_px: f32,
    center: bool,
) {
    draw_text_tracked(pm, font, size, text, x + 2.0, y + 5.0, [4, 6, 10, 115], tracking_px, center);
    draw_text_tracked(pm, font, size, text, x + 1.0, y + 2.0, [4, 6, 10, 180], tracking_px, center);
    draw_text_tracked(pm, font, size, text, x, y, [rgb[0], rgb[1], rgb[2], 255], tracking_px, center);
}

#[derive(Clone, Copy)]
enum MotionKind {
    DollyIn,
    PushInSlow,
    PanRight,
    DollyOut,
    MajesticPullBack,
}

async fn render_motion_clip(
    ffmpeg_bin: &Path,
    src_img: &Path,
    out_mp4: &Path,
    dur_s: f64,
    motion: MotionKind,
    use_hw: bool,
    fade_out: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let frames = (dur_s * 60.0).round() as usize;
    let zp_expr = match motion {
        MotionKind::DollyIn => format!(
            "zoompan=z='1.0+0.10*on/{frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
        MotionKind::PushInSlow => format!(
            "zoompan=z='1.02+0.09*on/{frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
        MotionKind::PanRight => format!(
            "zoompan=z='1.12':x='(iw-iw/zoom)*on/{frames}':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
        MotionKind::DollyOut => format!(
            "zoompan=z='1.13-0.11*on/{frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
        MotionKind::MajesticPullBack => format!(
            "zoompan=z='1.12-0.10*on/{frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
    };

    let mut vf_parts = vec![
        "scale=3840:2160:force_original_aspect_ratio=increase".to_string(),
        "crop=3840:2160".to_string(),
        zp_expr,
        "eq=brightness=0.03:contrast=1.06:saturation=1.06".to_string(),
        "vignette=PI/6.8".to_string(),
        "noise=alls=2:allf=t".to_string(),
    ];
    if fade_out {
        let out_st = (dur_s - 1.50).max(0.5);
        vf_parts.push(format!("fade=t=out:st={out_st:.2}:d=1.50"));
    }
    vf_parts.push("format=yuv420p".to_string());

    let vcodec = if use_hw { "h264_videotoolbox" } else { "libx264" };
    let mut args = vec![
        "-y".to_string(),
        "-i".to_string(),
        src_img.to_string_lossy().into_owned(),
        "-vf".to_string(),
        vf_parts.join(","),
        "-c:v".to_string(),
        vcodec.to_string(),
    ];
    if use_hw {
        args.extend(["-b:v".into(), "16M".into()]);
    } else {
        args.extend(["-crf".into(), "17".into()]);
    }
    args.extend([
        "-t".into(),
        format!("{dur_s:.3}"),
        "-movflags".into(),
        "+faststart".into(),
        out_mp4.to_string_lossy().into_owned(),
    ]);

    let out = Command::new(ffmpeg_bin)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await?;

    if !out.status.success() {
        return Err(format!(
            "Motion clip failed for {}: {}",
            src_img.display(),
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(())
}

async fn render_orchestral_score(
    workspace_root: &Path,
    ffmpeg_bin: &Path,
    out_wav: &Path,
    duration_s: f64,
) -> Result<(), Box<dyn std::error::Error>> {
    let raw_wav = out_wav.with_extension("raw.wav");
    let swift_script = workspace_root.join("scripts/render-shortfilm-score.swift");
    let sw = Command::new("swift")
        .arg(&swift_script)
        .arg(&raw_wav)
        .arg(format!("{duration_s:.3}"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await?;

    if !sw.status.success() || !raw_wav.is_file() {
        return Err(format!(
            "CoreAudio score render failed: {}",
            String::from_utf8_lossy(&sw.stderr)
        )
        .into());
    }

    let fade_out_st = (duration_s - 1.80).max(1.0);
    let af = format!(
        "highpass=f=30,lowpass=f=14500,afade=t=in:st=0:d=0.50,afade=t=out:st={fade_out_st:.2}:d=1.80,loudnorm=I=-14:TP=-1.0"
    );
    let ff = Command::new(ffmpeg_bin)
        .args(["-y", "-i"])
        .arg(&raw_wav)
        .args(["-af", &af, "-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"])
        .arg(out_wav)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await?;
    let _ = fs::remove_file(&raw_wav);
    if !ff.status.success() {
        return Err(format!(
            "Score mastering failed: {}",
            String::from_utf8_lossy(&ff.stderr)
        )
        .into());
    }
    Ok(())
}

/// Generates realistic procedural stereo coastal ocean surf ambience with interior dips and dawn softening.
async fn render_ocean_ambience(
    ffmpeg_bin: &Path,
    out_wav: &Path,
    duration_s: f64,
) -> Result<(), Box<dyn std::error::Error>> {
    let fade_out_st = (duration_s - 1.50).max(1.0);
    // Swells dip softly during indoor shots (4.5s..13.5s) and lighten slightly at sunrise (>27s)
    let vol_expr = "volume='if(between(t,4.7,14.1),0.45,if(gt(t,28.7),0.65,1.0))':eval=frame";
    let fc = format!(
        "anoisesrc=color=pink:sample_rate=48000:duration={duration_s:.3}:seed=7,\
         lowpass=f=680,highpass=f=55,tremolo=f=0.14:d=0.55,\
         aecho=0.8:0.88:23:0.35,{vol_expr},\
         afade=t=in:st=0:d=1.0,afade=t=out:st={fade_out_st:.2}:d=1.50,\
         aformat=sample_fmts=s16:sample_rates=48000:channel_layouts=stereo[aout]"
    );
    let out = Command::new(ffmpeg_bin)
        .args(["-y", "-filter_complex", &fc, "-map", "[aout]"])
        .arg(out_wav)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await?;

    if !out.status.success() {
        return Err(format!(
            "Ocean ambience failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let resources_dir = workspace_root.join("resources");
    let out_dir = workspace_root.join("demo_output");
    let frames_dir = out_dir.join("shortfilm_frames");
    let clips_dir = out_dir.join("shortfilm_clips");
    let overlays_dir = out_dir.join("shortfilm_overlays");
    let thumbs_dir = out_dir.join("thumbs");
    for d in [&clips_dir, &overlays_dir, &thumbs_dir] {
        fs::create_dir_all(d)?;
    }

    let tools = BundledTools::discover(Some(resources_dir.clone()));
    let ffmpeg = tools.ffmpeg_cmd();
    let hw = detect_hardware_encoder(&tools).await;
    let use_hw = hw.h264.is_some();

    let font_display = load_font(&[
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/Helvetica.ttc",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ])?;
    let font_mono = load_font(&[
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/Menlo.ttc",
        "/System/Library/Fonts/SFNS.ttf",
    ])?;

    struct ShotSpec {
        img: &'static str,
        clip_name: &'static str,
        marker_label: &'static str,
        dur_s: f64,
        motion: MotionKind,
        fade_out: bool,
    }

    let shots = [
        ShotSpec {
            img: "shot_01_cliff.png",
            clip_name: "shot_01_cliff.mp4",
            marker_label: "Sahne 1 — Fener Kayalıkları",
            dur_s: 5.40,
            motion: MotionKind::DollyIn,
            fade_out: false,
        },
        ShotSpec {
            img: "shot_02_stairs.png",
            clip_name: "shot_02_stairs.mp4",
            marker_label: "Sahne 2 — Döner Merdiven",
            dur_s: 5.40,
            motion: MotionKind::PushInSlow,
            fade_out: false,
        },
        ShotSpec {
            img: "shot_03_clockwork.png",
            clip_name: "shot_03_clockwork.mp4",
            marker_label: "Sahne 3 — Mekanizma",
            dur_s: 5.40,
            motion: MotionKind::PanRight,
            fade_out: false,
        },
        ShotSpec {
            img: "shot_04_ignition.png",
            clip_name: "shot_04_ignition.mp4",
            marker_label: "Sahne 4 — Fresnel Ateşlemesi",
            dur_s: 5.30,
            motion: MotionKind::DollyIn,
            fade_out: false,
        },
        ShotSpec {
            img: "shot_05_beam_sea.png",
            clip_name: "shot_05_beam_sea.mp4",
            marker_label: "Sahne 5 — Karanlığı Yaran Işık",
            dur_s: 5.50,
            motion: MotionKind::PanRight,
            fade_out: false,
        },
        ShotSpec {
            img: "shot_06_boat.png",
            clip_name: "shot_06_boat.mp4",
            marker_label: "Sahne 6 — Dönüş",
            dur_s: 5.90,
            motion: MotionKind::DollyOut,
            fade_out: false,
        },
        ShotSpec {
            img: "shot_07_epilogue.png",
            clip_name: "shot_07_epilogue.mp4",
            marker_label: "Sahne 7 — Şafak ve Sonsöz",
            dur_s: 7.30,
            motion: MotionKind::MajesticPullBack,
            fade_out: true,
        },
    ];

    let cf = 0.70f64;
    let total_dur = shots.iter().map(|s| s.dur_s).sum::<f64>() - cf * (shots.len() as f64 - 1.0);

    // 1. Render 7 smooth 60fps cinema shots
    let mut v1_paths = Vec::with_capacity(shots.len());
    for s in &shots {
        let img_path = frames_dir.join(s.img);
        if !img_path.is_file() {
            return Err(format!("Missing shortfilm keyframe: {}", img_path.display()).into());
        }
        let out_mp4 = clips_dir.join(s.clip_name);
        println!("Rendering 60fps cinema shot {} ({:.2}s)...", s.clip_name, s.dur_s);
        render_motion_clip(&ffmpeg, &img_path, &out_mp4, s.dur_s, s.motion, use_hw, s.fade_out).await?;
        v1_paths.push(out_mp4);
    }

    // 2. Render 4 tasteful typography overlays (leaving Shots 2, 4, 6 pure visual storytelling)
    println!("Rendering short film typography overlays...");
    let title_specs = [
        (0usize, "title_01_open.png", 1.10f64, 3.30f64, "slide-up", 0.75f64, 0.65f64),
        (2usize, "title_03_spark.png", 10.20f64, 3.55f64, "slide-left", 0.70f64, 0.60f64),
        (4usize, "title_05_pierce.png", 19.50f64, 3.60f64, "fade", 0.70f64, 0.65f64),
        (6usize, "title_07_end.png", 29.75f64, 4.80f64, "slide-up", 0.85f64, 1.05f64),
    ];

    {
        let mut pm = Pixmap::new(W, H).unwrap();
        draw_cinema_text(&mut pm, &font_display, 106.0, "SON IŞIK", 136.0, 818.0, [250, 248, 244], 6.0, false);
        draw_cinema_text(&mut pm, &font_mono, 21.0, "BİR OPENFRAME KISA FİLMİ", 140.0, 868.0, [238, 178, 118], 7.0, false);
        pm.save_png(overlays_dir.join("title_01_open.png"))?;
    }
    {
        let mut pm = Pixmap::new(W, H).unwrap();
        draw_cinema_text(&mut pm, &font_display, 54.0, "Bazen tek bir kıvılcım...", 128.0, 560.0, [246, 244, 240], 2.5, false);
        pm.save_png(overlays_dir.join("title_03_spark.png"))?;
    }
    {
        let mut pm = Pixmap::new(W, H).unwrap();
        draw_cinema_text(&mut pm, &font_display, 54.0, "...bütün karanlığı böler.", 128.0, 860.0, [248, 245, 238], 2.5, false);
        pm.save_png(overlays_dir.join("title_05_pierce.png"))?;
    }
    {
        let mut pm = Pixmap::new(W, H).unwrap();
        draw_cinema_text(&mut pm, &font_display, 108.0, "SON IŞIK", 960.0, 295.0, [252, 250, 246], 7.0, true);
        draw_cinema_text(&mut pm, &font_mono, 22.0, "OPENFRAME İLE KURGULANDI  •  60 FPS", 960.0, 355.0, [238, 178, 118], 6.5, true);
        pm.save_png(overlays_dir.join("title_07_end.png"))?;
    }

    // 3. Render CoreAudio 5-instrument film score & procedural coastal ocean ambience
    let score_wav = out_dir.join("shortfilm_score_mastered.wav");
    let ocean_wav = out_dir.join("shortfilm_ocean.wav");
    println!("Rendering CoreAudio 5-instrument film score ({:.2}s)...", total_dur);
    render_orchestral_score(&workspace_root, &ffmpeg, &score_wav, total_dur).await?;
    println!("Generating stereo ocean surf ambience ({:.2}s)...", total_dur);
    render_ocean_ambience(&ffmpeg, &ocean_wav, total_dur).await?;

    // 4. Assemble Son_Isik_ShortFilm.opn at 60fps
    let mut opn = new_opn_file("Son_Isik_ShortFilm", "tr");
    let mut project = opn.sequences[0].project.clone();
    set_shape(&mut project, 1920, 1080, Some(60.0))?;

    let mut cursor = 0.0f64;
    for (i, (spec, mp4_path)) in shots.iter().zip(v1_paths.iter()).enumerate() {
        let probed = probe_media(&tools, mp4_path).await?;
        let _ = extract_thumbnail(&tools, mp4_path, 1.0, &thumbs_dir).await?;
        let src = add_media(
            &mut project,
            mp4_path.to_str().unwrap(),
            MediaInfo {
                duration_s: probed.duration_s,
                has_video: true,
                has_audio: false,
                width: probed.width,
                height: probed.height,
                fps: probed.fps,
                extra: Map::new(),
            },
            true,
        );
        project.clips.push(Clip {
            id: format!("v1_shot_{}", i + 1),
            track: "V1".into(),
            asset: src.path,
            at_s: cursor,
            in_s: 0.0,
            out_s: probed.duration_s,
            label: Some(spec.marker_label.to_string()),
            off: None,
            muted: None,
            gain_db: None,
            speed: Some(1.0),
            transform: None,
            image: None,
            grade: None,
            title_out: None,
            reversed: None,
            extra: Map::new(),
        });

        add_marker(&mut project, cursor, Some(spec.marker_label.to_string()), Some("#e69156".into()));
        cursor += probed.duration_s - cf;
    }

    for (idx, (shot_idx, fname, at_s, dur_s, anim, fade_in_s, fade_out_s)) in title_specs.iter().enumerate() {
        let p = overlays_dir.join(fname);
        let mut extra = Map::new();
        extra.insert("anim".into(), json!(anim));
        extra.insert("fadeInS".into(), json!(fade_in_s));
        extra.insert("fadeOutS".into(), json!(fade_out_s));
        project.clips.push(Clip {
            id: format!("v2_title_{}", shot_idx + 1),
            track: "V2".into(),
            asset: p.to_string_lossy().into_owned(),
            at_s: *at_s,
            in_s: 0.0,
            out_s: *dur_s,
            label: Some(format!("Başlık {}", idx + 1)),
            off: None,
            muted: None,
            gain_db: None,
            speed: Some(1.0),
            transform: Some(ClipTransform { opacity: 0.96, ..Default::default() }),
            image: None,
            grade: None,
            title_out: None,
            reversed: None,
            extra,
        });
    }

    // A1: Stereo coastal ocean surf ambience (-19 dB)
    let ocean_probe = probe_media(&tools, &ocean_wav).await?;
    let _ = extract_peaks(&tools, &ocean_wav, 96).await?;
    let ocean_src = add_media(
        &mut project,
        ocean_wav.to_str().unwrap(),
        MediaInfo {
            duration_s: ocean_probe.duration_s,
            has_video: false,
            has_audio: true,
            width: None,
            height: None,
            fps: None,
            extra: Map::new(),
        },
        false,
    );
    project.clips.push(Clip {
        id: "a1_ocean_surf".into(),
        track: "A1".into(),
        asset: ocean_src.path,
        at_s: 0.0,
        in_s: 0.0,
        out_s: ocean_probe.duration_s,
        label: Some("Deniz Dalga Ambiyansı".into()),
        off: None,
        muted: None,
        gain_db: Some(-19.0),
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra: Map::new(),
    });

    // A2: CoreAudio 5-instrument orchestral score (-1.0 dB)
    let score_probe = probe_media(&tools, &score_wav).await?;
    let _ = extract_peaks(&tools, &score_wav, 96).await?;
    let score_src = add_media(
        &mut project,
        score_wav.to_str().unwrap(),
        MediaInfo {
            duration_s: score_probe.duration_s,
            has_video: false,
            has_audio: true,
            width: None,
            height: None,
            fps: None,
            extra: Map::new(),
        },
        false,
    );
    project.clips.push(Clip {
        id: "a2_orchestral_score".into(),
        track: "A2".into(),
        asset: score_src.path,
        at_s: 0.0,
        in_s: 0.0,
        out_s: score_probe.duration_s,
        label: Some("Orkestra & Piyano Müziği".into()),
        off: None,
        muted: None,
        gain_db: Some(-1.0),
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra: Map::new(),
    });

    // A3: Subtle story SFX from built-in sounds catalog
    let builtin_sounds = resources_dir.join("sounds/builtin");
    let sfx_cues = [
        ("sfx_clock_1", "click-clock.opus", 10.20f64, -16.0f64, "Saat Çarkı 1"),
        ("sfx_clock_2", "click-clock.opus", 11.20, -17.0, "Saat Çarkı 2"),
        ("sfx_riser", "riser-synth-2s.opus", 12.50, -15.0, "Ateşleme Yükselişi"),
        ("sfx_impact", "impact-soft.opus", 14.40, -11.0, "Fener Işığı Darbesi"),
        ("sfx_whoosh", "whoosh-soft-pass.opus", 19.10, -18.0, "Işık Hüzmesi Geçişi"),
    ];
    for (id, file, at_s, gain_db, label) in sfx_cues {
        let path = builtin_sounds.join(file);
        if path.is_file() {
            if let Ok(pr) = probe_media(&tools, &path).await {
                let s = add_media(
                    &mut project,
                    path.to_str().unwrap(),
                    MediaInfo {
                        duration_s: pr.duration_s,
                        has_video: false,
                        has_audio: true,
                        width: None,
                        height: None,
                        fps: None,
                        extra: Map::new(),
                    },
                    false,
                );
                project.clips.push(Clip {
                    id: id.into(),
                    track: "A3".into(),
                    asset: s.path,
                    at_s,
                    in_s: 0.0,
                    out_s: pr.duration_s,
                    label: Some(label.into()),
                    off: None,
                    muted: None,
                    gain_db: Some(gain_db),
                    speed: Some(1.0),
                    transform: None,
                    image: None,
                    grade: None,
                    title_out: None,
                    reversed: None,
                    extra: Map::new(),
                });
            }
        }
    }

    let (_pieces, proj_dur) = compute_pieces_and_duration(&project);
    opn.sequences[0].project = project;

    let opn_path = out_dir.join("Son_Isik_ShortFilm.opn");
    save_opn(&opn_path, &opn, None)?;
    let reloaded = load_opn(&opn_path, None)?;

    let export_mp4 = out_dir.join("son_isik_short_film.mp4");
    println!("Exporting final 60fps 1080p short film -> {}...", export_mp4.display());
    let (exported_file, used_hw_export) = run_project_export(
        &tools,
        &reloaded.sequences[0].project,
        &ExportRequest {
            output_path: export_mp4.clone(),
            codec: None,
            use_hardware: use_hw,
            crf: Some(17),
            audio_bitrate: Some("256k".into()),
            crossfade_s: cf,
        },
    )
    .await?;

    let final_probe = probe_media(&tools, &exported_file).await?;
    println!("\n=== OPENFRAME SHORT FILM 'SON IŞIK' COMPLETE ===");
    println!("Project  : {} (durationS={:.2}s, clips={})", opn_path.display(), proj_dur, reloaded.sequences[0].project.clips.len());
    println!("Export   : {} ({} bytes, hardware={})", exported_file.display(), fs::metadata(&exported_file)?.len(), used_hw_export);
    println!(
        "Probed   : {:.2}s, {}x{} @ {:?}fps, video={:?}, audio={:?}",
        final_probe.duration_s,
        final_probe.width.unwrap_or(0),
        final_probe.height.unwrap_or(0),
        final_probe.fps,
        final_probe.video_codec,
        final_probe.audio_codec
    );

    Ok(())
}
