use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use openframe_ai::detect_audio_beats;
use openframe_core::{
    detect_hardware_encoder, extract_peaks, extract_thumbnail, generate_proxy, probe_media,
    BundledTools, JobQueue,
};
use openframe_cut::{
    add_marker, add_media, compute_pieces_and_duration, export_srt, find_missing_media,
    generate_cinema_lut_cube, new_sequence, open_sequence, render_caption_overlay_png,
    run_project_export, set_clip_fades, set_clip_grade, set_ducking, set_project_lut, set_shape,
    set_track_fx, set_transition, CaptionCue, CaptionWord, ColorGrade, DuckingConfig,
    ExportRequest, TrackFx,
};
use openframe_project::{load_opn, new_opn_file, save_opn, Clip, MediaInfo, Transform as ClipTransform};
use serde_json::{json, Map};
use tokio::process::Command;

#[derive(Clone, Copy)]
enum MotionKind {
    DollyIn,
    PushInSlow,
    PanRight,
    DollyOut,
    MajesticPullBack,
}

async fn render_clean_motion_shot(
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

    // No baked-in vignette or heavy color grade here — .cube LUT + ColorGrade handles grading cleanly in export!
    let mut vf_parts = vec![
        "scale=3840:2160:force_original_aspect_ratio=increase".to_string(),
        "crop=3840:2160".to_string(),
        zp_expr,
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
            "Motion shot failed for {}: {}",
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
        return Err(format!("CoreAudio failed: {}", String::from_utf8_lossy(&sw.stderr)).into());
    }

    let fade_out_st = (duration_s - 1.80).max(1.0);
    let af = format!(
        "highpass=f=30,lowpass=f=15000,afade=t=in:st=0:d=0.45,afade=t=out:st={fade_out_st:.2}:d=1.80,loudnorm=I=-13:TP=-1.0"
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
        return Err(format!("Score mastering failed: {}", String::from_utf8_lossy(&ff.stderr)).into());
    }
    Ok(())
}

async fn render_ocean_ambience(
    ffmpeg_bin: &Path,
    out_wav: &Path,
    duration_s: f64,
) -> Result<(), Box<dyn std::error::Error>> {
    let fade_out_st = (duration_s - 1.50).max(1.0);
    let vol_expr = "volume='if(between(t,4.7,14.1),0.42,if(gt(t,28.7),0.60,1.0))':eval=frame";
    let fc = format!(
        "anoisesrc=color=pink:sample_rate=48000:duration={duration_s:.3}:seed=11,\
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
        return Err(format!("Ocean ambience failed: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let resources_dir = workspace_root.join("resources");
    let out_dir = workspace_root.join("demo_output");
    let frames_dir = out_dir.join("shortfilm_frames");
    let clips_dir = out_dir.join("directors_cut_clips");
    let overlays_dir = out_dir.join("directors_cut_overlays");
    let luts_dir = out_dir.join("luts");
    let proxies_dir = out_dir.join("proxies");
    let thumbs_dir = out_dir.join("thumbs");
    for d in [&clips_dir, &overlays_dir, &luts_dir, &proxies_dir, &thumbs_dir] {
        fs::create_dir_all(d)?;
    }

    let tools = BundledTools::discover(Some(resources_dir.clone()));
    let ffmpeg = tools.ffmpeg_cmd();
    let hw = detect_hardware_encoder(&tools).await;
    let use_hw = hw.h264.is_some();
    let jobs = JobQueue::new();

    // 1. Generate real 33x33x33 .cube cinema 3D LUTs
    let kodak_lut_path = luts_dir.join("kodak_2383.cube");
    let golden_lut_path = luts_dir.join("golden_hour.cube");
    generate_cinema_lut_cube(&kodak_lut_path, "kodak-2383")?;
    generate_cinema_lut_cube(&golden_lut_path, "golden-hour")?;
    println!("Generated 3D LUTs -> {}, {}", kodak_lut_path.display(), golden_lut_path.display());

    struct ShotSpec {
        img: &'static str,
        clip_name: &'static str,
        marker_label: &'static str,
        dur_s: f64,
        motion: MotionKind,
        fade_out: bool,
        use_golden_lut: bool,
    }

    let shots = [
        ShotSpec {
            img: "shot_01_cliff.png",
            clip_name: "dc_01_cliff.mp4",
            marker_label: "Sahne 1 — Fener Kayalıkları",
            dur_s: 5.40,
            motion: MotionKind::DollyIn,
            fade_out: false,
            use_golden_lut: false,
        },
        ShotSpec {
            img: "shot_02_stairs.png",
            clip_name: "dc_02_stairs.mp4",
            marker_label: "Sahne 2 — Döner Merdiven",
            dur_s: 5.40,
            motion: MotionKind::PushInSlow,
            fade_out: false,
            use_golden_lut: false,
        },
        ShotSpec {
            img: "shot_03_clockwork.png",
            clip_name: "dc_03_clockwork.mp4",
            marker_label: "Sahne 3 — Mekanizma",
            dur_s: 5.40,
            motion: MotionKind::PanRight,
            fade_out: false,
            use_golden_lut: false,
        },
        ShotSpec {
            img: "shot_04_ignition.png",
            clip_name: "dc_04_ignition.mp4",
            marker_label: "Sahne 4 — Fresnel Ateşlemesi",
            dur_s: 5.30,
            motion: MotionKind::DollyIn,
            fade_out: false,
            use_golden_lut: false,
        },
        ShotSpec {
            img: "shot_05_beam_sea.png",
            clip_name: "dc_05_beam_sea.mp4",
            marker_label: "Sahne 5 — Karanlığı Yaran Işık",
            dur_s: 5.50,
            motion: MotionKind::PanRight,
            fade_out: false,
            use_golden_lut: false,
        },
        ShotSpec {
            img: "shot_06_boat.png",
            clip_name: "dc_06_boat.mp4",
            marker_label: "Sahne 6 — Dönüş",
            dur_s: 5.90,
            motion: MotionKind::DollyOut,
            fade_out: false,
            use_golden_lut: false,
        },
        ShotSpec {
            img: "shot_07_epilogue.png",
            clip_name: "dc_07_epilogue.mp4",
            marker_label: "Sahne 7 — Şafak ve Sonsöz",
            dur_s: 7.30,
            motion: MotionKind::MajesticPullBack,
            fade_out: true,
            use_golden_lut: true,
        },
    ];

    let cf = 0.70f64;
    let total_dur = shots.iter().map(|s| s.dur_s).sum::<f64>() - cf * (shots.len() as f64 - 1.0);

    // 2. Render 7 base 60fps camera motion plates
    let mut v1_paths = Vec::with_capacity(shots.len());
    for s in &shots {
        let img_path = frames_dir.join(s.img);
        if !img_path.is_file() {
            return Err(format!("Missing verified frame: {}", img_path.display()).into());
        }
        let out_mp4 = clips_dir.join(s.clip_name);
        println!("Rendering 60fps base motion shot {}...", s.clip_name);
        render_clean_motion_shot(&ffmpeg, &img_path, &out_mp4, s.dur_s, s.motion, use_hw, s.fade_out).await?;
        v1_paths.push(out_mp4);
    }

    // Generate a 720p proxy for Shot 1
    let j_proxy = jobs.enqueue("proxy", "Shot 1 720p Proxy");
    let proxy_path = generate_proxy(&tools, &v1_paths[0], &proxies_dir).await?;
    jobs.complete(&j_proxy.id, Some(proxy_path.to_string_lossy().into_owned()));

    // 3. Render CoreAudio 5-instrument score + ocean surf ambience
    let score_wav = out_dir.join("directors_cut_score.wav");
    let ocean_wav = out_dir.join("directors_cut_ocean.wav");
    render_orchestral_score(&workspace_root, &ffmpeg, &score_wav, total_dur).await?;
    render_ocean_ambience(&ffmpeg, &ocean_wav, total_dur).await?;

    // Musical beat detection on orchestrated score
    let beats = detect_audio_beats(&ffmpeg, &score_wav, 1.8).await?;
    println!("Detected {} orchestral beat accents via RMS energy-flux.", beats.len());

    // 4. Adaptive contrast caption overlays & SRT export
    let cues = vec![
        CaptionCue {
            id: "cap_1".into(),
            start_s: 1.10,
            end_s: 4.40,
            text: "SON IŞIK\nBİR OPENFRAME KISA FİLMİ".into(),
            words: vec![
                CaptionWord { text: "SON".into(), start_s: 1.10, end_s: 2.5, emphasis: true, emoji: None },
                CaptionWord { text: "IŞIK".into(), start_s: 2.5, end_s: 4.40, emphasis: true, emoji: None },
            ],
        },
        CaptionCue {
            id: "cap_3".into(),
            start_s: 10.20,
            end_s: 13.75,
            text: "Bazen tek bir kıvılcım...".into(),
            words: Vec::new(),
        },
        CaptionCue {
            id: "cap_5".into(),
            start_s: 19.50,
            end_s: 23.10,
            text: "...bütün karanlığı böler.".into(),
            words: Vec::new(),
        },
        CaptionCue {
            id: "cap_6".into(),
            start_s: 24.40,
            end_s: 27.90,
            text: "Işık, en karanlık suya bile yön verir.".into(),
            words: Vec::new(),
        },
        CaptionCue {
            id: "cap_7".into(),
            start_s: 29.75,
            end_s: 34.55,
            text: "SON IŞIK\nYÖNETMEN KURGUSU  •  OPENFRAME 60 FPS".into(),
            words: Vec::new(),
        },
    ];
    let srt_path = out_dir.join("son_isik_directors_cut.srt");
    fs::write(&srt_path, export_srt(&cues))?;

    let overlay_specs = [
        (&cues[0], "title-dark", "dc_title_1.png", "slide-up", 0.75f64, 0.65f64),
        (&cues[1], "cinema", "dc_cap_3.png", "slide-left", 0.65, 0.55),
        (&cues[2], "cinema", "dc_cap_5.png", "fade", 0.65, 0.60),
        (&cues[3], "cinema", "dc_cap_6.png", "slide-up", 0.65, 0.55),
        (&cues[4], "light-sky", "dc_title_7.png", "slide-up", 0.85, 1.05),
    ];

    // 5. Assemble Son_Isik_DirectorsCut.opn exercising full NLE pipeline
    let mut opn = new_opn_file("Son_Isik_DirectorsCut", "tr");
    let mut project = opn.sequences[0].project.clone();
    set_shape(&mut project, 1920, 1080, Some(60.0))?;
    set_project_lut(&mut project, Some(kodak_lut_path.to_str().unwrap()));
    project.extra.insert("captions".into(), serde_json::to_value(&cues)?);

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
        let clip_id = format!("v1_dc_{}", i + 1);
        project.clips.push(Clip {
            id: clip_id.clone(),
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
        set_transition(&mut project, &clip_id, "fade", cf)?;

        // Per-shot color grade + 3D .cube LUT
        let grade = if spec.use_golden_lut {
            ColorGrade {
                exposure: 0.02,
                contrast: 1.05,
                saturation: 1.09,
                temperature: 0.06,
                vignette: 0.18,
                lut_path: Some(golden_lut_path.to_string_lossy().into_owned()),
                ..Default::default()
            }
        } else {
            ColorGrade {
                exposure: 0.025,
                contrast: 1.06,
                saturation: 1.05,
                temperature: 0.02,
                vignette: 0.28,
                lut_path: Some(kodak_lut_path.to_string_lossy().into_owned()),
                ..Default::default()
            }
        };
        set_clip_grade(&mut project, &clip_id, Some(grade))?;

        add_marker(&mut project, cursor, Some(spec.marker_label.to_string()), Some("#e69156".into()));
        cursor += probed.duration_s - cf;
    }

    // Add adaptive contrast V2 title & caption overlays with cubic easing
    for (idx, (cue, look_id, fname, anim, fade_in_s, fade_out_s)) in overlay_specs.iter().enumerate() {
        let out_png = overlays_dir.join(fname);
        render_caption_overlay_png(cue, look_id, 1920, 1080, &out_png)?;
        let clip_id = format!("v2_dc_ov_{}", idx + 1);
        project.clips.push(Clip {
            id: clip_id.clone(),
            track: "V2".into(),
            asset: out_png.to_string_lossy().into_owned(),
            at_s: cue.start_s,
            in_s: 0.0,
            out_s: (cue.end_s - cue.start_s).max(0.5),
            label: Some(format!("Altyazı/Başlık {}", idx + 1)),
            off: None,
            muted: None,
            gain_db: None,
            speed: Some(1.0),
            transform: Some(ClipTransform { opacity: 0.98, ..Default::default() }),
            image: None,
            grade: None,
            title_out: None,
            reversed: None,
            extra: Map::new(),
        });
        set_clip_fades(&mut project, &clip_id, Some(*fade_in_s), Some(*fade_out_s), Some(anim))?;
    }

    // A1: Stereo ocean surf ambience (with gentle highpass/lowpass DSP, ducked under orchestral score peaks)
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
        id: "a1_dc_ocean".into(),
        track: "A1".into(),
        asset: ocean_src.path,
        at_s: 0.0,
        in_s: 0.0,
        out_s: ocean_probe.duration_s,
        label: Some("Deniz Dalga Ambiyansı".into()),
        off: None,
        muted: None,
        gain_db: Some(-14.0),
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra: Map::new(),
    });

    // A2: CoreAudio 5-instrument orchestral score (+0.5 dB, TrackFx warmth EQ & studio compress)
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
        id: "a2_dc_score".into(),
        track: "A2".into(),
        asset: score_src.path,
        at_s: 0.0,
        in_s: 0.0,
        out_s: score_probe.duration_s,
        label: Some("5 Enstrüman Orkestra Partisyonu".into()),
        off: None,
        muted: None,
        gain_db: Some(0.5),
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra: Map::new(),
    });

    // A3: Subtle story SFX cues
    let builtin_sounds = resources_dir.join("sounds/builtin");
    let sfx_cues = [
        ("sfx_dc_clock1", "click-clock.opus", 10.20f64, -12.0f64, "Saat Çarkı 1"),
        ("sfx_dc_clock2", "click-clock.opus", 11.20, -13.0, "Saat Çarkı 2"),
        ("sfx_dc_riser", "riser-synth-2s.opus", 12.50, -11.0, "Ateşleme Yükselişi"),
        ("sfx_dc_impact", "impact-soft.opus", 14.40, -7.0, "Fener Işığı Darbesi"),
        ("sfx_dc_whoosh", "whoosh-soft-pass.opus", 19.10, -14.0, "Işık Hüzmesi Geçişi"),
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

    // Audio DSP & Sidechain Ducking
    set_track_fx(
        &mut project,
        "A1",
        TrackFx {
            highpass_hz: 60.0,
            low_db: -1.5,
            ..Default::default()
        },
    )?;
    set_track_fx(
        &mut project,
        "A2",
        TrackFx {
            highpass_hz: 32.0,
            low_db: 1.5,
            high_db: 1.2,
            compress: true,
            ..Default::default()
        },
    )?;
    set_ducking(
        &mut project,
        DuckingConfig {
            enabled: true,
            trigger_track: "A2".into(),
            target_track: "A1".into(),
            threshold_db: -26.0,
            ratio: 3.5,
            attack_ms: 25.0,
            release_ms: 340.0,
        },
    )?;

    // Add AI Beat Markers (blue) alongside orange scene markers
    for (idx, b) in beats.iter().take(12).enumerate() {
        add_marker(
            &mut project,
            b.time_s,
            Some(format!("♪ Beat {}", idx + 1)),
            Some("#4da3ff".into()),
        );
    }

    let (_pieces, proj_dur) = compute_pieces_and_duration(&project);
    opn.sequences[0].project = project;
    opn.sequences[0].name = "Ana Kurgu (16:9 60fps)".into();

    // Add second 9:16 Reels sequence reusing shots for multi-sequence editing
    let reels_clips: Vec<Clip> = opn.sequences[0]
        .project
        .clips
        .iter()
        .filter(|c| c.track == "V1" || c.track == "A2")
        .cloned()
        .collect();
    let reels_sources = opn.sequences[0].project.sources.clone();
    let reels_media = opn.sequences[0].project.media.clone();

    let reels = new_sequence(&mut opn, "Reels 9:16 Dikey");
    if let Some(seq2) = opn.sequences.iter_mut().find(|s| s.id == reels.id) {
        set_shape(&mut seq2.project, 1080, 1920, Some(60.0))?;
        seq2.project.clips = reels_clips;
        seq2.project.sources = reels_sources;
        seq2.project.media = reels_media;
    }
    open_sequence(&mut opn, "main")?;

    let opn_path = out_dir.join("Son_Isik_DirectorsCut.opn");
    save_opn(&opn_path, &opn, None)?;
    let reloaded = load_opn(&opn_path, None)?;
    assert!(find_missing_media(&reloaded.sequences[0].project).is_empty());

    let export_mp4 = out_dir.join("son_isik_directors_cut.mp4");
    let j_exp = jobs.enqueue("export", "Son Işık Yönetmen Kurgusu 60fps Export");
    println!("Exporting Director's Cut -> {}...", export_mp4.display());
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
    jobs.complete(&j_exp.id, Some(exported_file.to_string_lossy().into_owned()));

    let final_probe = probe_media(&tools, &exported_file).await?;
    println!("\n=== OPENFRAME 'SON IŞIK — DIRECTOR'S CUT' COMPLETE ===");
    println!(
        "Project  : {} (sequences={}, clips={}, durationS={:.2}s, proxy={})",
        opn_path.display(),
        reloaded.sequences.len(),
        reloaded.sequences[0].project.clips.len(),
        proj_dur,
        proxy_path.display()
    );
    println!("SRT      : {}", srt_path.display());
    println!("LUTs     : {} & {}", kodak_lut_path.display(), golden_lut_path.display());
    println!(
        "Export   : {} ({} bytes, hardware={})",
        exported_file.display(),
        fs::metadata(&exported_file)?.len(),
        used_hw_export
    );
    println!(
        "Probed   : {:.2}s, {}x{} @ {:?}fps, video={:?}, audio={:?}",
        final_probe.duration_s,
        final_probe.width.unwrap_or(0),
        final_probe.height.unwrap_or(0),
        final_probe.fps,
        final_probe.video_codec,
        final_probe.audio_codec
    );

    let _ = json!(true);
    Ok(())
}
