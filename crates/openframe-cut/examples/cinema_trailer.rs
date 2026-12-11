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
use openframe_project::{load_opn, new_opn_file, save_opn, Clip, MediaInfo, Transform as ClipTransform};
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

/// Draws crisp minimalist cinema typography with a soft dark drop shadow.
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
    draw_text_tracked(pm, font, size, text, x + 2.0, y + 5.0, [4, 6, 10, 110], tracking_px, center);
    draw_text_tracked(pm, font, size, text, x + 1.0, y + 2.0, [4, 6, 10, 175], tracking_px, center);
    draw_text_tracked(pm, font, size, text, x, y, [rgb[0], rgb[1], rgb[2], 255], tracking_px, center);
}

#[derive(Clone, Copy)]
enum MotionKind {
    DollyIn,
    PanRight,
    PushInFast,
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
    fade_in: bool,
    fade_out: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    // Native 60fps for silky-smooth camera motion and optical fades
    let frames = (dur_s * 60.0).round() as usize;
    let zp_expr = match motion {
        MotionKind::DollyIn => format!(
            "zoompan=z='1.0+0.10*on/{frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
        MotionKind::PanRight => format!(
            "zoompan=z='1.12':x='(iw-iw/zoom)*on/{frames}':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
        MotionKind::PushInFast => format!(
            "zoompan=z='1.04+0.14*on/{frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
        MotionKind::DollyOut => format!(
            "zoompan=z='1.14-0.12*on/{frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
        MotionKind::MajesticPullBack => format!(
            "zoompan=z='1.12-0.10*on/{frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={frames}:s=1920x1080:fps=60"
        ),
    };

    let mut vf_parts = vec![
        "scale=3840:2160:force_original_aspect_ratio=increase".to_string(),
        "crop=3840:2160".to_string(),
        zp_expr,
        "eq=brightness=0.04:contrast=1.06:saturation=1.07".to_string(),
        "vignette=PI/6.8".to_string(),
        "noise=alls=2:allf=t".to_string(),
    ];
    if fade_in {
        vf_parts.push("fade=t=in:st=0:d=0.65".to_string());
    }
    if fade_out {
        let out_st = (dur_s - 0.9).max(0.5);
        vf_parts.push(format!("fade=t=out:st={out_st:.2}:d=0.90"));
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
        args.extend(["-b:v".into(), "14M".into()]);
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

/// Renders real studio multi-sampled Grand Piano + Slow Strings + Cello via macOS CoreAudio Swift script,
/// then masters with gentle EQ + fade + -14 LUFS loudness normalization.
async fn render_studio_score(
    workspace_root: &Path,
    ffmpeg_bin: &Path,
    out_wav: &Path,
    duration_s: f64,
) -> Result<(), Box<dyn std::error::Error>> {
    let raw_wav = out_wav.with_extension("raw.wav");
    let swift_script = workspace_root.join("scripts/render-cinema-score.swift");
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

    let fade_out_st = (duration_s - 1.6).max(1.0);
    let af = format!(
        "highpass=f=30,lowpass=f=14000,afade=t=in:st=0:d=0.5,afade=t=out:st={fade_out_st:.2}:d=1.6,loudnorm=I=-14:TP=-1.0"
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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let resources_dir = workspace_root.join("resources");
    let out_dir = workspace_root.join("demo_output");
    let frames_dir = out_dir.join("cinema_frames");
    let clips_dir = out_dir.join("cinema_clips");
    let overlays_dir = out_dir.join("cinema_overlays");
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
        title_name: &'static str,
        marker_label: &'static str,
        dur_s: f64,
        motion: MotionKind,
        fade_in: bool,
        fade_out: bool,
        anim: &'static str,
        fade_in_s: f64,
        fade_out_s: f64,
    }

    let shots = [
        ShotSpec {
            img: "shot_01_lens.png",
            clip_name: "shot_01_lens.mp4",
            title_name: "title_01.png",
            marker_label: "Açılış — Anamorfik Lens",
            dur_s: 3.85,
            motion: MotionKind::DollyIn,
            fade_in: false,
            fade_out: false,
            anim: "slide-up",
            fade_in_s: 0.65,
            fade_out_s: 0.55,
        },
        ShotSpec {
            img: "shot_02_studio.png",
            clip_name: "shot_02_studio.mp4",
            title_name: "title_02.png",
            marker_label: "Stüdyo — Saf Rust Gücü",
            dur_s: 3.35,
            motion: MotionKind::PanRight,
            fade_in: false,
            fade_out: false,
            anim: "slide-left",
            fade_in_s: 0.60,
            fade_out_s: 0.50,
        },
        ShotSpec {
            img: "shot_03_sound.png",
            clip_name: "shot_03_sound.mp4",
            title_name: "title_03.png",
            marker_label: "Akustik — Ses",
            dur_s: 2.50,
            motion: MotionKind::PushInFast,
            fade_in: false,
            fade_out: false,
            anim: "zoom-in",
            fade_in_s: 0.50,
            fade_out_s: 0.45,
        },
        ShotSpec {
            img: "shot_04_color.png",
            clip_name: "shot_04_color.mp4",
            title_name: "title_04.png",
            marker_label: "Prizma — Renk",
            dur_s: 2.50,
            motion: MotionKind::DollyOut,
            fade_in: false,
            fade_out: false,
            anim: "fade",
            fade_in_s: 0.50,
            fade_out_s: 0.45,
        },
        ShotSpec {
            img: "shot_05_istanbul.png",
            clip_name: "shot_05_istanbul.mp4",
            title_name: "title_05.png",
            marker_label: "İstanbul — Openframe",
            dur_s: 5.40,
            motion: MotionKind::MajesticPullBack,
            fade_in: false,
            fade_out: true,
            anim: "slide-up",
            fade_in_s: 0.80,
            fade_out_s: 0.90,
        },
    ];

    let cf = 0.55f64;
    let total_dur = shots.iter().map(|s| s.dur_s).sum::<f64>() - cf * (shots.len() as f64 - 1.0);

    // 1. Render 60fps motion clips from 4K-upscaled AI cinema keyframes
    let mut v1_paths = Vec::with_capacity(shots.len());
    for s in &shots {
        let img_path = frames_dir.join(s.img);
        if !img_path.is_file() {
            return Err(format!("Missing cinema keyframe: {}", img_path.display()).into());
        }
        let out_mp4 = clips_dir.join(s.clip_name);
        println!("Rendering 60fps cinema motion shot {} ({:.2}s)...", s.clip_name, s.dur_s);
        render_motion_clip(
            &ffmpeg,
            &img_path,
            &out_mp4,
            s.dur_s,
            s.motion,
            use_hw,
            s.fade_in,
            s.fade_out,
        )
        .await?;
        v1_paths.push(out_mp4);
    }

    // 2. Render minimalist transparent typography PNG overlays (smoothly faded by export.rs)
    println!("Rendering minimalist typography overlays...");
    {
        let mut pm = Pixmap::new(W, H).unwrap();
        draw_cinema_text(&mut pm, &font_display, 94.0, "HER KARE", 128.0, 480.0, [248, 249, 252], 3.0, false);
        draw_cinema_text(&mut pm, &font_display, 94.0, "BİR HİKAYE.", 128.0, 586.0, [238, 178, 118], 3.0, false);
        pm.save_png(overlays_dir.join(shots[0].title_name))?;
    }
    {
        let mut pm = Pixmap::new(W, H).unwrap();
        draw_cinema_text(&mut pm, &font_display, 72.0, "SAF RUST GÜCÜ", 128.0, 848.0, [248, 249, 252], 2.5, false);
        draw_cinema_text(&mut pm, &font_mono, 23.0, "APPLE SILICON VIDEOTOOLBOX", 132.0, 898.0, [215, 222, 234], 5.5, false);
        pm.save_png(overlays_dir.join(shots[1].title_name))?;
    }
    {
        let mut pm = Pixmap::new(W, H).unwrap();
        draw_cinema_text(&mut pm, &font_display, 136.0, "SES.", 960.0, 565.0, [250, 245, 238], 8.0, true);
        pm.save_png(overlays_dir.join(shots[2].title_name))?;
    }
    {
        let mut pm = Pixmap::new(W, H).unwrap();
        draw_cinema_text(&mut pm, &font_display, 136.0, "RENK.", 960.0, 565.0, [250, 245, 238], 8.0, true);
        pm.save_png(overlays_dir.join(shots[3].title_name))?;
    }
    {
        let mut pm = Pixmap::new(W, H).unwrap();
        draw_cinema_text(&mut pm, &font_display, 108.0, "OPENFRAME", 960.0, 315.0, [250, 251, 254], 6.0, true);
        draw_cinema_text(&mut pm, &font_mono, 24.0, "YEREL  •  HIZLI  •  AÇIK", 960.0, 376.0, [238, 182, 126], 9.0, true);
        pm.save_png(overlays_dir.join(shots[4].title_name))?;
    }

    // 3. Render real multi-sampled studio Grand Piano + Slow Strings + Cello score via CoreAudio
    let score_wav = out_dir.join("cinema_score_mastered.wav");
    println!("Rendering CoreAudio Grand Piano + Strings + Cello score ({:.2}s)...", total_dur);
    render_studio_score(&workspace_root, &ffmpeg, &score_wav, total_dur).await?;

    // 4. Assemble Openframe_Cinema.opn at 60fps
    let mut opn = new_opn_file("Openframe_Cinema", "tr");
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

        let title_path = overlays_dir.join(spec.title_name);
        let ov_start = cursor + 0.35;
        let ov_dur = (probed.duration_s - 0.90).max(1.2);
        let mut ov_extra = Map::new();
        ov_extra.insert("anim".into(), json!(spec.anim));
        ov_extra.insert("fadeInS".into(), json!(spec.fade_in_s));
        ov_extra.insert("fadeOutS".into(), json!(spec.fade_out_s));
        project.clips.push(Clip {
            id: format!("v2_title_{}", i + 1),
            track: "V2".into(),
            asset: title_path.to_string_lossy().into_owned(),
            at_s: ov_start,
            in_s: 0.0,
            out_s: ov_dur,
            label: Some(format!("Başlık {}", i + 1)),
            off: None,
            muted: None,
            gain_db: None,
            speed: Some(1.0),
            transform: Some(ClipTransform { opacity: 0.96, ..Default::default() }),
            image: None,
            grade: None,
            title_out: None,
            reversed: None,
            extra: ov_extra,
        });

        add_marker(&mut project, cursor, Some(spec.marker_label.to_string()), Some("#e69156".into()));
        cursor += probed.duration_s - cf;
    }

    // Add mastered CoreAudio studio score on A2
    let score_probe = probe_media(&tools, &score_wav).await?;
    let _peaks = extract_peaks(&tools, &score_wav, 64).await?;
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
        id: "a2_cinema_score".into(),
        track: "A2".into(),
        asset: score_src.path,
        at_s: 0.0,
        in_s: 0.0,
        out_s: score_probe.duration_s,
        label: Some("CoreAudio Grand Piano & Strings".into()),
        off: None,
        muted: None,
        gain_db: Some(0.0),
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra: Map::new(),
    });

    // ONLY 2 subtle, tasteful studio SFX leading into the Istanbul climax
    let sfx_events = [
        ("riser-synth-2s.opus", 8.00, -17.0),
        ("impact-cinematic.opus", 9.95, -13.0),
    ];
    for (si, (fname, at_s, db)) in sfx_events.iter().enumerate() {
        let spath = resources_dir.join("sounds/builtin").join(fname);
        if spath.is_file() {
            if let Ok(sp) = probe_media(&tools, &spath).await {
                let s_src = add_media(
                    &mut project,
                    spath.to_str().unwrap(),
                    MediaInfo {
                        duration_s: sp.duration_s,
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
                    id: format!("a3_sfx_{}", si + 1),
                    track: "A3".into(),
                    asset: s_src.path,
                    at_s: *at_s,
                    in_s: 0.0,
                    out_s: sp.duration_s.max(0.2),
                    label: Some(fname.trim_end_matches(".opus").to_string()),
                    off: None,
                    muted: None,
                    gain_db: Some(*db),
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

    let opn_path = out_dir.join("Openframe_Cinema.opn");
    save_opn(&opn_path, &opn, None)?;
    let reloaded = load_opn(&opn_path, None)?;

    let export_mp4 = out_dir.join("openframe_cinema.mp4");
    println!("Exporting final 60fps 1080p cinema trailer...");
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
    println!("\n=== OPENFRAME 60FPS CINEMA TRAILER COMPLETE ===");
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
