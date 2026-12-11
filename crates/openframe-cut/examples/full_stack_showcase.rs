use std::fs;
use std::path::{Path, PathBuf};

use openframe_ai::{
    detect_audio_beats, detect_fillers, detect_retakes, find_short_highlights,
    index_visual_clips, search_visual_clips, suggest_broll_slots, synthesize_speech,
    transcribe_audio, translate_segments, write_story_script, MemoryKeyStore,
};
use openframe_core::{
    detect_scenes, extract_peaks, extract_thumbnail, generate_proxy, list_recipes, probe_media,
    render_hyperframe_card, search_builtin_sounds, synthesize_sfx, BundledTools, JobQueue,
};
use openframe_cut::{
    add_adjustment_layer, add_angles, add_blur_region, add_marker, add_media,
    ai_auto_grade_clip, auto_detect_screen_zooms, close_all_gaps, compose_captions, crossfade, detect_faces_in_video,
    estimate_audio_delay_s, export_cover_frame, export_gif, export_srt, export_vtt,
    find_missing_media, follow_speakers_from_mics, freeze_frame, generate_cinema_lut_cube,
    generate_person_mask, link_clips, make_compound, measure_noise_floor_db, move_clip,
    new_sequence, razor, render_caption_overlay_png, reverse_clips, ripple_delete,
    run_project_export, set_camera_layout, set_camera_section, set_clip_fades, set_clip_grade,
    set_clip_speed, set_clip_stabilize, set_ducking, set_pointer_config, set_track_fx,
    set_transition, slip_clip, split_camera_section, stretch_clip, BlurRegion, CameraSection,
    CaptionWord, ColorGrade, DuckingConfig, ExportRequest, StabilizeConfig, TrackFx,
};
use openframe_project::{
    create_project, new_opn_file, save_opn, Clip, MediaInfo, PointerHighlight, SequenceEntry,
};
use serde_json::{json, Map};
use tokio::process::Command;

fn make_clip(id: &str, track: &str, asset: &Path, at_s: f64, out_s: f64, label: &str) -> Clip {
    Clip {
        id: id.into(),
        track: track.into(),
        asset: asset.to_string_lossy().into_owned(),
        at_s,
        in_s: 0.0,
        out_s,
        label: Some(label.into()),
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
    }
}

#[tokio::main]
async fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let zp_dir = root.join("demo_output/zeropoint");
    let clips_dir = zp_dir.join("clips");
    let luts_dir = zp_dir.join("luts");
    let ov_dir = zp_dir.join("overlays");
    let audio_dir = zp_dir.join("audio");
    let proxy_dir = zp_dir.join("proxies");
    let mask_dir = zp_dir.join("masks");
    let thumbs_dir = zp_dir.join("thumbs");
    for d in [&clips_dir, &luts_dir, &ov_dir, &audio_dir, &proxy_dir, &mask_dir, &thumbs_dir] {
        fs::create_dir_all(d).unwrap();
    }

    let tools = BundledTools::discover(Some(root.join("resources")));
    let ffmpeg = tools.ffmpeg_cmd();
    let jobs = JobQueue::new();

    println!("==> [1/7] Generating brand-new Zero Point keyframes + 28s score via Swift...");
    let gen_out = Command::new("/usr/bin/swift")
        .arg(root.join("scripts/generate-zeropoint-assets.swift"))
        .arg(&zp_dir)
        .output()
        .await
        .expect("swift generator");
    assert!(gen_out.status.success(), "Swift asset generator failed");

    let score_wav = zp_dir.join("zeropoint_score.wav");
    let shots = [
        ("zp_01_horizon", "zoom-in", 5.6, "Ufuk Monoliti"),
        ("zp_02_prism", "pan-right", 5.6, "Optik Prizma"),
        ("zp_03_pulse", "pan-left", 5.6, "Harmonik Dalga"),
        ("zp_04_vault", "zoom-in", 5.6, "Işık Şaftı"),
        ("zp_05_dawn", "zoom-out", 5.6, "Sabah Şafağı"),
    ];

    println!("==> [2/7] Verifying native 60fps 1080p source clips + generating 720p proxy...");
    let mut shot_mp4s = Vec::new();
    for (stem, _motion, _dur, _) in &shots {
        let mp4 = clips_dir.join(format!("{stem}.mp4"));
        assert!(mp4.is_file(), "missing native 60fps clip {}", mp4.display());
        shot_mp4s.push(mp4);
    }
    let proxy_job = jobs.enqueue("proxy", "720p proxy zp_01_horizon");
    let proxy_path = generate_proxy(&tools, &shot_mp4s[0], &proxy_dir).await.unwrap();
    jobs.complete(&proxy_job.id, Some(proxy_path.to_string_lossy().into_owned()));

    println!("==> [3/7] Generating ALL 4 .cube 3D LUTs + Apple Vision + Auto-Grade...");
    let lut_nordic = luts_dir.join("nordic-slate.cube");
    let lut_kodak = luts_dir.join("kodak-2383.cube");
    let lut_noir = luts_dir.join("noir-bw.cube");
    let lut_golden = luts_dir.join("golden-hour.cube");
    generate_cinema_lut_cube(&lut_nordic, "nordic-slate").unwrap();
    generate_cinema_lut_cube(&lut_kodak, "kodak-2383").unwrap();
    generate_cinema_lut_cube(&lut_noir, "noir-bw").unwrap();
    generate_cinema_lut_cube(&lut_golden, "golden-hour").unwrap();

    let auto_grade_s3 = ai_auto_grade_clip(&ffmpeg, &shot_mp4s[2], 1.0).await.unwrap();
    let _faces = detect_faces_in_video(&ffmpeg, &shot_mp4s[1], 1.0).await.unwrap();
    let mask_out = mask_dir.join("zp_02_mask.png");
    let _has_person = generate_person_mask(&zp_dir.join("frames/zp_02_prism.png"), &mask_out).await.unwrap();

    println!("==> [4/7] Synthesizing Turkish TTS voiceover (A1), Built-in & Procedural SFX (A3), Sidechain Ducking & Beats...");
    let keys = MemoryKeyStore::default();
    let vo_specs = [
        ("vo_1", 1.4, "Karanlıkta başlayan her fikir, tek bir kıvılcımla biçim kazanır."),
        ("vo_2", 9.6, "Renk, ritim ve hareket tek bir motorun içinde birleşir."),
        ("vo_3", 18.2, "Sıfır noktası. Geleceğin kurgusu şimdi başlıyor."),
    ];
    let mut vo_files = Vec::new();
    for (id, _at, txt) in &vo_specs {
        let out_wav = audio_dir.join(format!("{id}.wav"));
        let (p, dur) = synthesize_speech(&ffmpeg, txt, None, "tr", &out_wav, &keys).await.unwrap();
        let meta = probe_media(&tools, &p).await.unwrap();
        vo_files.push((p, meta.duration_s.max(dur)));
    }
    let noise_gate = measure_noise_floor_db(&ffmpeg, &vo_files[0].0).await.unwrap();
    let self_delay = estimate_audio_delay_s(&tools, &score_wav, &score_wav).await.unwrap();
    let beats = detect_audio_beats(&ffmpeg, &score_wav, 1.0).await.unwrap();

    // Built-in SFX search + procedural lavfi SFX
    let whoosh_hits = search_builtin_sounds(&tools, "whoosh-fast-up", None, "tr");
    let builtin_whoosh = PathBuf::from(&whoosh_hits[0].path);
    let riser_wav = audio_dir.join("sfx_riser.wav");
    let boom_wav = audio_dir.join("sfx_boom.wav");
    let chime_wav = audio_dir.join("sfx_chime.wav");
    synthesize_sfx(&ffmpeg, "riser", 1.4, &riser_wav).await.unwrap();
    synthesize_sfx(&ffmpeg, "boom", 1.2, &boom_wav).await.unwrap();
    synthesize_sfx(&ffmpeg, "chime", 1.5, &chime_wav).await.unwrap();

    // AI Speech transcript, fillers, retakes, translation, story script
    let transcript = transcribe_audio(&ffmpeg, &vo_files[0].0, "tr", &keys).await.unwrap();
    let _fillers = detect_fillers(&transcript, "tr");
    let _retakes = detect_retakes(&transcript);
    let _translated = translate_segments(
        &[json!({ "text": vo_specs[1].2, "startS": 9.6, "endS": 13.8 })],
        "en",
        "openai",
        "gpt-4o-mini",
        &keys,
    )
    .await;
    let _story = write_story_script("Sıfır Noktası", "tr", "openai", "gpt-4o-mini", &keys).await;

    println!("==> [5/7] Rendering HyperFrames cards & adaptive captions (V2 + SRT + VTT)...");
    let cues = compose_captions(
        &[
            CaptionWord { text: "Karanlıkta başlayan her fikir,".into(), start_s: 1.4, end_s: 3.3, emphasis: false, emoji: None },
            CaptionWord { text: "tek bir kıvılcımla biçim kazanır.".into(), start_s: 3.3, end_s: 5.4, emphasis: true, emoji: None },
            CaptionWord { text: "Renk, ritim ve hareket".into(), start_s: 9.6, end_s: 11.4, emphasis: false, emoji: None },
            CaptionWord { text: "tek bir motorun içinde birleşir.".into(), start_s: 11.4, end_s: 13.6, emphasis: true, emoji: None },
            CaptionWord { text: "Sıfır noktası.".into(), start_s: 18.2, end_s: 19.8, emphasis: true, emoji: None },
            CaptionWord { text: "Geleceğin kurgusu şimdi başlıyor.".into(), start_s: 19.8, end_s: 22.0, emphasis: false, emoji: None },
        ],
        6,
    );
    fs::write(zp_dir.join("sifir_noktasi.srt"), export_srt(&cues)).unwrap();
    fs::write(zp_dir.join("sifir_noktasi.vtt"), export_vtt(&cues)).unwrap();

    // Render 5 clean non-overlapping V2 overlay PNGs
    let ov_specs = [
        ("ov_01_title.png", "title-dark", "SIFIR NOKTASI\nOPENFRAME TAM MOTOR TESTİ", false, ""),
        ("ov_02_hf.png", "callout-list", "4× 3D LUT + APPLE VISION", true, "deshake • reverse • boxblur • 60 FPS"),
        ("ov_03_cap.png", "cinema", "Renk, ritim ve hareket\ntek bir motorun içinde birleşir.", false, ""),
        ("ov_04_hf.png", "stat-bars", "76 MCP • AI DSP ENGINE", true, "Sidechain Ducking • TTS • SRT/VTT"),
        ("ov_05_dawn.png", "light-sky", "SIFIR NOKTASI\nOPENFRAME • RUST + TAURI v2", false, ""),
    ];
    let mut ov_paths = Vec::new();
    for (fname, look_or_recipe, text, is_hf, sub) in &ov_specs {
        let p = ov_dir.join(fname);
        if *is_hf {
            render_hyperframe_card(text, sub, look_or_recipe, "#e69156", &p).await.unwrap();
        } else {
            let cue = openframe_cut::CaptionCue {
                id: (*fname).into(),
                start_s: 0.0,
                end_s: 4.0,
                text: (*text).into(),
                words: Vec::new(),
            };
            render_caption_overlay_png(&cue, look_or_recipe, 1920, 1080, &p).unwrap();
        }
        ov_paths.push(p);
    }

    println!("==> [6/7] Assembling .opn project (3 sequences + full cut/DSP/multicam state)...");
    let mut opn = new_opn_file("Sifir_Noktasi_Showcase", "tr");
    opn.sequences[0].name = "Ana Kurgu (16:9 60fps)".into();
    let proj = &mut opn.sequences[0].project;
    proj.format.width = 1920;
    proj.format.height = 1080;
    proj.format.fps = 60.0;
    proj.extra.insert("captions".into(), json!(cues));

    // Place 5 V1 clips sequentially (nominal xfade=0.55s -> 28.0 - 4*0.55 = 25.80s rendered duration)
    let mut cursor = 0.0f64;
    let mut v1_ids = Vec::new();
    for (idx, ((_, _, dur, label), mp4)) in shots.iter().zip(shot_mp4s.iter()).enumerate() {
        let src = add_media(
            proj,
            &mp4.to_string_lossy(),
            MediaInfo {
                duration_s: *dur,
                has_video: true,
                has_audio: false,
                width: Some(1920),
                height: Some(1080),
                fps: Some(60.0),
                extra: Map::new(),
            },
            true,
        );
        let _ = src;
        let cid = format!("zp_v{}", idx + 1);
        proj.clips.push(make_clip(&cid, "V1", mp4, cursor, *dur, label));
        v1_ids.push(cid);
        cursor += *dur - 0.55;
    }

    // Visual LUTs, transitions, stabilize, reverse, and atmospheric blur per shot
    set_clip_grade(proj, &v1_ids[0], Some(ColorGrade { lut_path: Some(lut_nordic.to_string_lossy().into_owned()), lut_intensity: 0.85, contrast: 1.06, ..ColorGrade::default() })).unwrap();
    set_transition(proj, &v1_ids[1], "smoothleft", 0.55).unwrap();
    set_clip_grade(proj, &v1_ids[1], Some(ColorGrade { lut_path: Some(lut_kodak.to_string_lossy().into_owned()), lut_intensity: 0.9, contrast: 1.08, ..ColorGrade::default() })).unwrap();

    set_transition(proj, &v1_ids[2], "wipeleft", 0.55).unwrap();
    set_clip_grade(proj, &v1_ids[2], Some(auto_grade_s3)).unwrap();
    reverse_clips(proj, &[v1_ids[2].clone()], true);

    set_transition(proj, &v1_ids[3], "dissolve", 0.55).unwrap();
    set_clip_grade(proj, &v1_ids[3], Some(ColorGrade { lut_path: Some(lut_noir.to_string_lossy().into_owned()), lut_intensity: 0.55, saturation: 0.88, contrast: 1.10, ..ColorGrade::default() })).unwrap();
    add_blur_region(proj, &v1_ids[3], BlurRegion { id: String::new(), x: 0.1, y: 0.1, w: 0.25, h: 0.25, radius: 4.0, start_s: 0.0, end_s: 5.6, cover: false }).unwrap();

    set_transition(proj, &v1_ids[4], "fade", 0.55).unwrap();
    set_clip_grade(proj, &v1_ids[4], Some(ColorGrade { lut_path: Some(lut_golden.to_string_lossy().into_owned()), lut_intensity: 0.80, saturation: 1.06, ..ColorGrade::default() })).unwrap();

    // Place 5 non-overlapping V2 overlays synced across 25.8s timeline
    let ov_windows = [
        (0.7, 3.8, "slide-up"),
        (5.5, 3.8, "slide-left"),
        (10.0, 4.0, "fade"),
        (15.6, 3.8, "zoom-in"),
        (20.6, 4.4, "slide-up"),
    ];
    for (idx, ((at, dur, anim), path)) in ov_windows.iter().zip(ov_paths.iter()).enumerate() {
        let cid = format!("zp_ov{}", idx + 1);
        proj.clips.push(make_clip(&cid, "V2", path, *at, *dur, &format!("Katman {}", idx + 1)));
        set_clip_fades(proj, &cid, Some(0.55), Some(0.50), Some(anim)).unwrap();
    }

    // Place Audio: A1 (TTS Voiceover), A2 (28s Music Score), A3 (Built-in + Procedural SFX)
    add_media(proj, &score_wav.to_string_lossy(), MediaInfo { duration_s: 28.0, has_video: false, has_audio: true, width: None, height: None, fps: None, extra: Map::new() }, true);
    let mut score_clip = make_clip("zp_a2_score", "A2", &score_wav, 0.0, 25.8, "Zero Point Orkestra");
    score_clip.gain_db = Some(-5.0);
    proj.clips.push(score_clip);

    for (i, ((id, at, _txt), (path, dur))) in vo_specs.iter().zip(vo_files.iter()).enumerate() {
        let mut c = make_clip(&format!("zp_a1_{id}"), "A1", path, *at, *dur, &format!("Seslendirme {}", i + 1));
        c.gain_db = Some(1.0);
        proj.clips.push(c);
    }

    let sfx_placements = [
        ("sfx_boom_open", &boom_wav, 0.4, 1.2, -9.5, "Açılış Boom"),
        ("sfx_whoosh_1", &builtin_whoosh, 4.8, 0.5, -10.0, "Whoosh Geçiş 1"),
        ("sfx_riser_mid", &riser_wav, 9.2, 1.4, -10.5, "Riser Zirve"),
        ("sfx_chime_end", &chime_wav, 20.4, 1.5, -9.0, "Şafak Chime"),
    ];
    for (id, path, at, dur, db, lbl) in sfx_placements {
        let mut c = make_clip(id, "A3", path, at, dur, lbl);
        c.gain_db = Some(db);
        proj.clips.push(c);
    }

    // Track DSP (A1 voice cleanup + A2 warm master) & Sidechain Ducking (A1 triggers A2 ducking)
    set_track_fx(proj, "A1", TrackFx { highpass_hz: 85.0, high_db: 1.5, denoise: true, gate_db: noise_gate, compress: true, isolate_voice: true, ..TrackFx::default() }).unwrap();
    set_track_fx(proj, "A2", TrackFx { highpass_hz: 32.0, low_db: 1.0, compress: true, ..TrackFx::default() }).unwrap();
    set_ducking(proj, DuckingConfig { enabled: true, trigger_track: "A1".into(), target_track: "A2".into(), threshold_db: -26.0, ratio: 4.5, attack_ms: 20.0, release_ms: 340.0 }).unwrap();

    // Markers + Beats + Multicam + Camera PiP + Screen Zoom + Pointer Highlight
    for (idx, ((_, _, dur, label), _)) in shots.iter().zip(shot_mp4s.iter()).enumerate() {
        add_marker(proj, idx as f64 * (*dur - 0.55), Some(label.to_string()), Some("#e69156".into()));
    }
    for (i, b) in beats.iter().take(4).enumerate() {
        add_marker(proj, b.time_s, Some(format!("♪ Beat {}", i + 1)), Some("#4da3ff".into()));
    }
    add_angles(proj, None, &[shot_mp4s[0].to_string_lossy().into_owned(), shot_mp4s[1].to_string_lossy().into_owned()]).unwrap();
    let _spk = follow_speakers_from_mics(&ffmpeg, &[vo_files[0].0.to_string_lossy().into_owned(), score_wav.to_string_lossy().into_owned()], 2.0).await.unwrap();
    set_camera_layout(proj, "pip-bottom-right");
    set_camera_section(proj, CameraSection { id: "cam1".into(), start_s: 0.0, end_s: 12.0, layout: "pip-bottom-right".into(), scale: 0.25, x: 0.82, y: 0.80, transition: Some("fade".into()) });
    split_camera_section(proj, 6.0);
    auto_detect_screen_zooms(proj, 25.8);
    set_pointer_config(proj, PointerHighlight { log: String::new(), on: true, color: "#e69156".into(), opacity: 0.85, size: 22.0, ring: true, ring_color: "#ffffff".into(), extra: Map::new() });

    let _peaks = extract_peaks(&tools, &score_wav, 80).await.unwrap();
    let _thumb = extract_thumbnail(&tools, &shot_mp4s[0], 1.0, &thumbs_dir).await.unwrap();
    let brolls = suggest_broll_slots(25.8, &[], &transcript);
    let shorts = find_short_highlights(25.8, &[], &beats, 15.0);
    let v_idx = index_visual_clips(&proj.clips.iter().map(|c| json!(c)).collect::<Vec<_>>());
    let _hits = search_visual_clips(&v_idx, "prizma");
    let _recipes = list_recipes(&tools);

    // Clone into Scratch sequence to exercise razor/slip/stretch/freeze/ripple/link/adjustment/stabilize + Compound Nest!
    let mut scratch_proj = proj.clone();
    scratch_proj.name = "Kurgu Deneme Alanı".into();
    set_clip_stabilize(&mut scratch_proj, &v1_ids[1], StabilizeConfig { enabled: true, rx: 16, ry: 16, edge: "mirror".into() }).unwrap();
    let _rz = razor(&mut scratch_proj, Some(&v1_ids[0]), 2.5).unwrap();
    let _ = slip_clip(&mut scratch_proj, &v1_ids[1], 0.2);
    let _ = stretch_clip(&mut scratch_proj, &v1_ids[1], 5.8);
    let _ = set_clip_speed(&mut scratch_proj, &v1_ids[1], 1.0);
    let _frz = freeze_frame(&mut scratch_proj, &v1_ids[0], 1.0, 1.0).unwrap();
    let _ = ripple_delete(&mut scratch_proj, &_frz);
    let _ = link_clips(&mut scratch_proj, &[v1_ids[0].clone(), v1_ids[1].clone()]);
    add_adjustment_layer(&mut scratch_proj, 1.0, 3.0);
    let _ = move_clip(&mut scratch_proj, &v1_ids[0], 0.0, Some("V1"));
    close_all_gaps(&mut scratch_proj, Some("V1"));
    crossfade(&mut scratch_proj, &v1_ids[0], &v1_ids[1], 0.55).unwrap();

    // Sequence 2: 9:16 Vertical Reels
    let reels_clips = proj.clips.clone();
    let reels_sources = proj.sources.clone();
    let reels_seq = new_sequence(&mut opn, "Dikey Reels (9:16)");
    let reels_id = reels_seq.id.clone();
    if let Some(s) = opn.sequences.iter_mut().find(|q| q.id == reels_id) {
        s.project.format.width = 1080;
        s.project.format.height = 1920;
        s.project.format.fps = 60.0;
        s.project.sources = reels_sources;
        s.project.clips = reels_clips;
    }

    // Sequence 3: Scratch compound/nest exercise, then reopen main sequence 0!
    opn.sequences.push(SequenceEntry { id: "scratch".into(), name: "Araştırma Sekansı".into(), color: "teal".into(), project: create_project("Scratch") });
    if let Some(s) = opn.sequences.last_mut() {
        s.project = scratch_proj;
    }
    opn.open = "scratch".into();
    let _ = make_compound(&mut opn, "Bileşik Giriş", &[v1_ids[0].clone(), v1_ids[1].clone()]);
    opn.open = opn.sequences[0].id.clone();

    let opn_path = zp_dir.join("Sifir_Noktasi_Showcase.opn");
    save_opn(&opn_path, &opn, None).unwrap();
    assert!(find_missing_media(&opn.sequences[0].project).is_empty());

    println!("==> [7/7] Exporting master MP4 + cover PNG + animated GIF + scene audit...");
    let master_mp4 = zp_dir.join("sifir_noktasi_master.mp4");
    let exp_job = jobs.enqueue("export", "Sifir Noktasi 60fps Master");
    let (rendered, used_hw) = run_project_export(
        &tools,
        &opn.sequences[0].project,
        &ExportRequest {
            output_path: master_mp4.clone(),
            codec: Some("h264_videotoolbox".into()),
            use_hardware: true,
            crf: Some(17),
            audio_bitrate: Some("192k".into()),
            crossfade_s: 0.55,
        },
    )
    .await
    .unwrap();
    jobs.complete(&exp_job.id, Some(rendered.to_string_lossy().into_owned()));

    let cover_png = export_cover_frame(&tools, &master_mp4, 7.2, &zp_dir.join("sifir_noktasi_cover.png")).await.unwrap();
    let preview_gif = export_gif(&tools, &shot_mp4s[1], &zp_dir.join("sifir_noktasi_preview.gif"), 12, 540).await.unwrap();
    let detected_cuts = detect_scenes(&tools, &master_mp4, 0.015).await.unwrap();
    let out_info = probe_media(&tools, &master_mp4).await.unwrap();

    println!("\n=== SIFIR NOKTASI TAM MOTOR TESTİ TAMAMLANDI ===");
    println!("Proje      : {} ({} sekans)", opn_path.display(), opn.sequences.len());
    println!("Master MP4 : {} ({}x{}, {:.2}s, GPU={used_hw})", master_mp4.display(), out_info.width.unwrap_or(0), out_info.height.unwrap_or(0), out_info.duration_s);
    println!("Cover PNG  : {}", cover_png.display());
    println!("Preview GIF: {}", preview_gif.display());
    println!("Audio Sync : {:.4}s | Gate: {:.1} dB | Beats: {} | B-Roll: {} | Shorts: {} | Cuts: {}",
        self_delay, noise_gate, beats.len(), brolls.len(), shorts.len(), detected_cuts.len());
}
