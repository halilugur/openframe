use std::path::PathBuf;

use openframe_ai::{
    detect_audio_beats, detect_idle_waits, find_short_highlights, index_visual_clips,
    search_visual_clips, suggest_broll_slots, synthesize_speech, transcribe_audio,
    translate_segments, write_story_script, MemoryKeyStore,
};
use openframe_core::{
    detect_scenes, extract_peaks, extract_thumbnail, probe_media, render_hyperframe_card,
    search_builtin_sounds, synthesize_sfx, BundledTools,
};
use openframe_cut::{
    add_blur_region, ai_auto_grade_clip, build_multi_source_args, detect_faces_in_image,
    estimate_audio_delay_s, export_cover_frame, export_gif, find_missing_media,
    follow_speakers_from_mics, generate_cinema_lut_cube, generate_person_mask,
    measure_noise_floor_db, run_project_export, set_clip_grade, set_clip_stabilize, BlurRegion,
    ColorGrade, ExportRequest, StabilizeConfig,
};
use openframe_project::{load_opn, save_opn, MediaInfo};
use serde_json::{json, Map};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[tokio::test(flavor = "multi_thread")]
async fn full_real_media_parity_e2e_suite() {
    let root = workspace_root();
    let tools = BundledTools::discover(Some(root.join("resources")));
    let demo_dir = root.join("demo_output");
    let opn_path = demo_dir.join("Son_Isik_DirectorsCut.opn");
    let film_mp4 = demo_dir.join("son_isik_directors_cut.mp4");
    let proxy_mp4 = demo_dir.join("proxies/dc_01_cliff_proxy.mp4");
    let frame1_png = demo_dir.join("shortfilm_frames/shot_01_cliff.png");
    let frame2_png = demo_dir.join("shortfilm_frames/shot_02_stairs.png");
    let ocean_wav = demo_dir.join("directors_cut_ocean.wav");

    if !opn_path.is_file() || !film_mp4.is_file() || !proxy_mp4.is_file() {
        eprintln!("Skipping demo_output fixture E2E (not generated locally)");
        return;
    }

    let tmp = tempfile::tempdir().unwrap();
    let td = tmp.path();

    eprintln!("[E2E 1] opn roundtrip...");
    // 1. .opn roundtrip & missing media check
    let opn = load_opn(&opn_path, None).unwrap();
    assert_eq!(opn.sequences.len(), 2);
    assert!(find_missing_media(&opn.sequences[0].project).is_empty());
    let tmp_opn = td.join("Roundtrip.opn");
    save_opn(&tmp_opn, &opn, None).unwrap();
    let opn2 = load_opn(&tmp_opn, None).unwrap();
    assert_eq!(opn2.sequences[0].project.clips.len(), opn.sequences[0].project.clips.len());

    eprintln!("[E2E 2] probe/peaks/thumb/scenes...");
    // 2. FFprobe + Waveform Peaks + Thumbnail + Scene Detection
    let probed = probe_media(&tools, &film_mp4).await.unwrap();
    assert!((probed.duration_s - 36.0).abs() < 1.5, "dur={}", probed.duration_s);
    assert!(probed.has_video && probed.has_audio);

    let peaks = extract_peaks(&tools, &film_mp4, 60).await.unwrap();
    assert_eq!(peaks.len(), 60);

    let thumb_jpg = extract_thumbnail(&tools, &film_mp4, 2.5, td).await.unwrap();
    assert!(std::fs::metadata(&thumb_jpg).unwrap().len() > 3_000);

    let scenes = detect_scenes(&tools, &film_mp4, 0.015).await.unwrap();
    assert!(!scenes.is_empty(), "expected >= 1 scene change in film");

    eprintln!("[E2E 3] vision...");
    // 3. Vision: AI Auto-Grade, Noise Floor, Apple Vision Faces & Person Mask
    let auto_grade = ai_auto_grade_clip(&tools.ffmpeg_cmd(), &film_mp4, 1.0).await.unwrap();
    assert!(auto_grade.contrast >= 1.0 && auto_grade.exposure.is_finite());

    let gate_db = measure_noise_floor_db(&tools.ffmpeg_cmd(), &film_mp4).await.unwrap();
    assert!((-55.0..=-24.0).contains(&gate_db), "gate_db={gate_db}");

    let _faces = detect_faces_in_image(&frame1_png).await.unwrap();
    let mask_png = td.join("mask.png");
    let _masked = generate_person_mask(&frame2_png, &mask_png).await.unwrap();

    eprintln!("[E2E 4] audio sync & multicam...");
    // 4. Audio cross-correlation self-sync & Multicam follow_speakers
    let delay = estimate_audio_delay_s(&tools, &ocean_wav, &ocean_wav).await.unwrap();
    assert!(delay.abs() < 0.05, "self sync delay={delay}");

    let switches = follow_speakers_from_mics(
        &tools.ffmpeg_cmd(),
        &[ocean_wav.to_string_lossy().into_owned()],
        2.0,
    )
    .await
    .unwrap();
    assert!(!switches.is_empty());

    eprintln!("[E2E 5] sounds...");
    // 5. Built-in Sound Library & Procedural SFX Synthesis
    let sfx_hits = search_builtin_sounds(&tools, "whoosh", None, "tr");
    assert!(!sfx_hits.is_empty());
    assert!(PathBuf::from(&sfx_hits[0].path).is_file());

    let whoosh_wav = td.join("whoosh.wav");
    synthesize_sfx(&tools.ffmpeg_cmd(), "whoosh", 0.9, &whoosh_wav).await.unwrap();
    let whoosh_meta = probe_media(&tools, &whoosh_wav).await.unwrap();
    assert!(whoosh_meta.has_audio && whoosh_meta.duration_s > 0.5);

    let boom_wav = td.join("boom.wav");
    synthesize_sfx(&tools.ffmpeg_cmd(), "boom", 1.2, &boom_wav).await.unwrap();
    assert!(std::fs::metadata(&boom_wav).unwrap().len() > 10_000);

    eprintln!("[E2E 6] hyperframes...");
    // 6. HyperFrames CoreGraphics PNG Card
    let hf_png = td.join("hyperframe.png");
    render_hyperframe_card("SON IŞIK", "E2E Doğrulama", "callout-list", "#e69156", &hf_png)
        .await
        .unwrap();
    let hf_info = probe_media(&tools, &hf_png).await.unwrap();
    assert_eq!(hf_info.width, Some(1920));
    assert_eq!(hf_info.height, Some(1080));

    eprintln!("[E2E 7] ai pipeline...");
    // 7. AI Media Pipeline: Transcribe (offline), Idle Waits, Beats, macOS TTS, Translate, B-Roll, Shorts, Story, Visual Index
    let keys = MemoryKeyStore::default();
    let transcript = transcribe_audio(&tools.ffmpeg_cmd(), &film_mp4, "tr", &keys)
        .await
        .unwrap();
    assert!(!transcript.is_empty());

    let _waits = detect_idle_waits(&tools.ffmpeg_cmd(), &film_mp4, 0.5).await.unwrap();
    let beats = detect_audio_beats(&tools.ffmpeg_cmd(), &film_mp4, 1.0).await.unwrap();
    assert!(!beats.is_empty());

    let tts_wav = td.join("tts_tr.wav");
    let (tts_path, tts_dur) = synthesize_speech(
        &tools.ffmpeg_cmd(),
        "Openframe tam test doğrulaması.",
        None,
        "tr",
        &tts_wav,
        &keys,
    )
    .await
    .unwrap();
    assert!(tts_dur >= 1.2);
    let tts_info = probe_media(&tools, &tts_path).await.unwrap();
    assert!(tts_info.has_audio);

    let tr_lines = vec![json!({ "text": "Işık yanıyor", "startS": 0.0, "endS": 2.0 })];
    let translated = translate_segments(&tr_lines, "en", "openai", "gpt-4o-mini", &keys).await;
    assert_eq!(translated.len(), 1);

    let markers = vec![json!({ "atS": 15.0, "label": "Fener Yanıyor" })];
    let brolls = suggest_broll_slots(36.0, &markers, &transcript);
    assert!(!brolls.is_empty());
    let shorts = find_short_highlights(36.0, &markers, &beats, 15.0);
    assert!(!shorts.is_empty());
    let story = write_story_script("Fener", "tr", "openai", "gpt-4o-mini", &keys).await;
    assert!(!story["script"].as_str().unwrap_or("").is_empty());
    let v_idx = index_visual_clips(&[json!({"id":"c1","track":"V1","label":"Fener","asset":"fener.png","atS":0.0})]);
    assert_eq!(search_visual_clips(&v_idx, "fener").len(), 1);

    eprintln!("[E2E 8] export gif/cover/fx...");
    // 8. Export Extensions: Cover PNG, Animated GIF, Stabilize + Blur + .cube LUT Real Render
    let cover_png = td.join("cover.png");
    export_cover_frame(&tools, &film_mp4, 15.5, &cover_png).await.unwrap();
    assert!(std::fs::metadata(&cover_png).unwrap().len() > 50_000);

    let out_gif = td.join("preview.gif");
    export_gif(&tools, &proxy_mp4, &out_gif, 12, 480).await.unwrap();
    assert!(std::fs::metadata(&out_gif).unwrap().len() > 10_000);

    let lut_path = td.join("test_kodak.cube");
    generate_cinema_lut_cube(&lut_path, "kodak-2383").unwrap();

    let mut proj = openframe_project::create_project("E2E Fx");
    let _src = openframe_cut::add_media(
        &mut proj,
        &proxy_mp4.to_string_lossy(),
        MediaInfo {
            duration_s: 3.0,
            has_video: true,
            has_audio: false,
            width: Some(1280),
            height: Some(720),
            fps: Some(30.0),
            extra: Map::new(),
        },
        true,
    );
    let cid = "e2e_v1".to_string();
    proj.clips.push(openframe_project::Clip {
        id: cid.clone(),
        track: "V1".into(),
        asset: proxy_mp4.to_string_lossy().into_owned(),
        at_s: 0.0,
        in_s: 0.0,
        out_s: 2.0,
        label: Some("Proxy FX Test".into()),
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
    set_clip_stabilize(&mut proj, &cid, StabilizeConfig::default()).unwrap();
    add_blur_region(
        &mut proj,
        &cid,
        BlurRegion {
            id: String::new(),
            x: 0.3,
            y: 0.3,
            w: 0.2,
            h: 0.2,
            radius: 10.0,
            start_s: 0.0,
            end_s: 3.0,
            cover: false,
        },
    )
    .unwrap();
    set_clip_grade(
        &mut proj,
        &cid,
        Some(ColorGrade {
            lut_path: Some(lut_path.to_string_lossy().into_owned()),
            contrast: 1.08,
            ..ColorGrade::default()
        }),
    )
    .unwrap();
    let fx_args = build_multi_source_args(
        &proj,
        &ExportRequest {
            output_path: td.join("fx_render.mp4"),
            codec: Some("libx264".into()),
            use_hardware: false,
            crf: Some(23),
            audio_bitrate: Some("128k".into()),
            crossfade_s: 0.0,
        },
        false,
    )
    .unwrap();
    let joined = fx_args.join(" ");
    assert!(joined.contains("deshake="), "missing deshake in {joined}");
    assert!(joined.contains("boxblur="), "missing boxblur in {joined}");
    assert!(joined.contains("lut3d="), "missing lut3d in {joined}");

    let (rendered_mp4, _) = run_project_export(
        &tools,
        &proj,
        &ExportRequest {
            output_path: td.join("fx_render.mp4"),
            codec: Some("libx264".into()),
            use_hardware: false,
            crf: Some(23),
            audio_bitrate: Some("128k".into()),
            crossfade_s: 0.0,
        },
    )
    .await
    .unwrap();
    let out_info = probe_media(&tools, &rendered_mp4).await.unwrap();
    assert!(out_info.has_video && out_info.duration_s > 1.0);
}
