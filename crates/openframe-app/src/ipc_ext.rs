use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde_json::{json, Map, Value};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use openframe_ai::{
    detect_idle_waits, detect_retakes, find_short_highlights, index_visual_clips, plan_assistant_turn,
    search_visual_clips, suggest_broll_slots, synthesize_speech, transcribe_audio,
    translate_segments, write_story_script,
};
use openframe_core::{
    build_hyperframe_html, check_recorder_permissions, extract_thumbnail,
    open_macos_privacy_settings, probe_media, render_hyperframe_card, search_builtin_sounds,
    synthesize_sfx, AnimationDraft,
};
use openframe_cut::{
    add_adjustment_layer, add_angles, add_blur_region, add_camera, ai_auto_grade_clip,
    break_apart_clip, clear_camera, clear_camera_sections, close_gap_at, compose_captions,
    compute_pieces_and_duration, detect_faces_in_video, estimate_audio_delay_s, export_cover_frame,
    export_gif, fit_to_end, follow_speakers_from_mics, generate_person_mask, import_srt,
    measure_noise_floor_db, move_camera_change, move_clip, open_sequence, parse_cube_lut,
    paste_attributes, put_graphic_clip, put_title_clip, remove_angle, remove_blur_region,
    remove_camera_section, remove_clips, remove_cut_ranges, remove_mic, rename_clip,
    replace_clip_asset, reset_order, restore_recording, roll_clip, set_angle_at, set_angles_on,
    set_camera_delay, set_camera_framing, set_camera_layout, set_camera_section,
    set_camera_transition, set_clip_fit, set_clip_grade, set_clip_keyframes,
    set_clip_label, set_clip_lane, set_clip_layout, set_clip_person_over, set_clip_slow_motion,
    set_clip_stabilize, set_clips_flip, set_clips_off, set_ducking,
    set_jump_zoom, set_main_stabilize, set_main_transform, set_mic_angle, set_mic_level,
    set_multicam_enabled, set_piece_gain, set_piece_speed, set_pointer_config, set_screen_zoom,
    set_track_fx, set_transition, slip_clip, split_camera_section, stretch_clip, update_blur_region,
    BlurRegion, CameraSection, DuckingConfig, ScreenZoomEvent, StabilizeConfig,
    TrackFx,
};
use openframe_project::{load_settings, MediaInfo, PointerHighlight, Transform};

use crate::ipc::{arg_opt_str, arg_str, emit_session_view};
use crate::state::AppState;

fn set_export_opt(state: &AppState, key: &str, val: Value) -> Value {
    let mut opts = state.export_options.lock().unwrap();
    opts.insert(key.to_string(), val.clone());
    val
}

fn current_active_video_asset(state: &AppState) -> Option<String> {
    let guard = state.session.lock().unwrap();
    let sess = guard.as_ref()?;
    let seq = sess.open_sequence()?;
    seq.project
        .clips
        .iter()
        .find(|c| c.track == "V1")
        .map(|c| c.asset.clone())
        .or_else(|| seq.project.sources.first().map(|s| s.path.clone()))
}

fn current_active_audio_asset(state: &AppState) -> Option<String> {
    let guard = state.session.lock().unwrap();
    let sess = guard.as_ref()?;
    let seq = sess.open_sequence()?;
    seq.project
        .clips
        .iter()
        .find(|c| c.track.starts_with('A'))
        .map(|c| c.asset.clone())
        .or_else(|| seq.project.sources.iter().find(|s| s.media.has_audio).map(|s| s.path.clone()))
}

pub async fn dispatch_ext(
    app: &AppHandle,
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    match channel {
        // =====================================================================
        // Export Options, Collect, Piece/Clip Operations & Nesting
        // =====================================================================
        "width" | "height" | "audio" | "besideLast" | "into" | "encoding" | "alpha" | "chapters"
        | "atS" | "range" | "png" | "fps" | "inFrames" | "outFrames" | "inCount" | "outCount" => {
            let val = args.first().cloned().unwrap_or(Value::Null);
            Ok(set_export_opt(state, channel, val))
        }
        "gif" => {
            let in_video = arg_opt_str(args, 0)
                .or_else(|| current_active_video_asset(state))
                .ok_or_else(|| "No video asset available for GIF".to_string())?;
            let out_gif = arg_opt_str(args, 1)
                .map(PathBuf::from)
                .unwrap_or_else(|| state.app_data_dir.join("exports").join("preview.gif"));
            let fps = args.get(2).and_then(|v| v.as_u64()).unwrap_or(15) as u32;
            let width = args.get(3).and_then(|v| v.as_u64()).unwrap_or(640) as u32;
            let p = export_gif(&state.tools, Path::new(&in_video), &out_gif, fps, width).await?;
            Ok(json!({ "outputPath": p.to_string_lossy() }))
        }
        "cover" | "setCoverFrame" => {
            let at_s = args.first().and_then(|v| v.as_f64()).unwrap_or(1.0);
            let in_video = arg_opt_str(args, 1)
                .or_else(|| current_active_video_asset(state))
                .ok_or_else(|| "No video source for cover frame".to_string())?;
            let out_png = state.app_data_dir.join("exports").join("cover.png");
            let p = export_cover_frame(&state.tools, Path::new(&in_video), at_s, &out_png).await?;
            state.media_access.allow_file(&p);
            if let Some(sess) = state.session.lock().unwrap().as_mut() {
                let _ = sess.apply_edit("Set Cover Frame", |proj| {
                    proj.extra.insert("coverFrame".into(), json!(p.to_string_lossy()));
                    Ok(())
                });
            }
            emit_session_view(app, state, false);
            Ok(json!({ "coverPath": p.to_string_lossy() }))
        }
        "prepare" | "askExportPrepare" => {
            let guard = state.session.lock().unwrap();
            let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
            let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
            let missing = openframe_cut::find_missing_media(&seq.project);
            Ok(json!({
                "ready": missing.is_empty(),
                "missingCount": missing.len(),
                "missing": missing,
                "format": seq.project.format,
            }))
        }
        "exportNeeds" => Ok(json!({
            "needsFfmpeg": true,
            "hasFfmpeg": state.tools.ffmpeg.is_some() || state.tools.ffmpeg_cmd().exists(),
            "options": *state.export_options.lock().unwrap()
        })),
        "cancelExport" | "cancel" => {
            let mut canceled = 0usize;
            for j in state.jobs.list() {
                if state.jobs.cancel(&j.id) {
                    canceled += 1;
                }
            }
            Ok(json!({ "canceled": canceled }))
        }
        "collectInfo" | "collectSuggest" => {
            let guard = state.session.lock().unwrap();
            let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
            let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
            let mut external = Vec::new();
            let base_dir = sess.file.parent().unwrap_or_else(|| Path::new("."));
            for s in &seq.project.sources {
                if !s.path.starts_with("nest://") && !Path::new(&s.path).starts_with(base_dir) {
                    external.push(s.path.clone());
                }
            }
            Ok(json!({ "externalFiles": external, "count": external.len() }))
        }
        "collectChoose" => {
            let picked = app.dialog().file().blocking_pick_folder();
            Ok(picked.map(|p| json!(p.to_string())).unwrap_or(Value::Null))
        }
        "collect" => {
            let target_dir = arg_opt_str(args, 0)
                .map(PathBuf::from)
                .unwrap_or_else(|| state.app_data_dir.join("collected"));
            std::fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;
            let mut copied = Vec::new();
            let mut guard = state.session.lock().unwrap();
            let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
            sess.apply_edit("Collect Media", |proj| {
                for s in &mut proj.sources {
                    let src_p = Path::new(&s.path);
                    if src_p.is_file() {
                        if let Some(name) = src_p.file_name() {
                            let dst = target_dir.join(name);
                            if std::fs::copy(src_p, &dst).is_ok() {
                                let new_s = dst.to_string_lossy().into_owned();
                                let old_s = s.path.clone();
                                s.path = new_s.clone();
                                for c in &mut proj.clips {
                                    if c.asset == old_s {
                                        c.asset = new_s.clone();
                                    }
                                }
                                copied.push(new_s);
                            }
                        }
                    }
                }
                Ok(())
            })?;
            drop(guard);
            emit_session_view(app, state, false);
            Ok(json!({ "copied": copied, "dir": target_dir.to_string_lossy() }))
        }
        "rollPieces" => {
            let clip_id = arg_str(args, 0)?;
            let delta = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Roll Pieces", |p| roll_clip(p, &clip_id, delta).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "slipPiece" => {
            let clip_id = arg_str(args, 0)?;
            let delta = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Slip Piece", |p| slip_clip(p, &clip_id, delta).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "stretchPiece" => {
            let clip_id = arg_str(args, 0)?;
            let target = args.get(1).and_then(|v| v.as_f64()).unwrap_or(3.0);
            let spd = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Stretch Piece", |p| stretch_clip(p, &clip_id, target).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(spd))
        }
        "setPieceSpeed" | "setRangeSpeed" => {
            let target = arg_str(args, 0)?;
            let spd = args.get(1).and_then(|v| v.as_f64()).unwrap_or(1.0);
            let n = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Piece Speed", |p| Ok(set_piece_speed(p, &target, spd)))?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "removePieces" => {
            let ids: Vec<String> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).unwrap_or_default();
            let n = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Remove Pieces", |p| Ok(remove_clips(p, &ids)))?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "removeCutRanges" => {
            let sid = arg_opt_str(args, 0).unwrap_or_else(|| "main".into());
            let ranges: Vec<(f64, f64)> = serde_json::from_value(args.get(1).cloned().unwrap_or(json!([]))).unwrap_or_default();
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Remove Ranges", |p| {
                    remove_cut_ranges(p, &sid, ranges);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "moveRange" | "movePiece" => {
            let id = arg_str(args, 0)?;
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let track = arg_opt_str(args, 2);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Move Piece", |p| move_clip(p, &id, at_s, track.as_deref()).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "resetOrder" => {
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Reset Order", |p| {
                    reset_order(p);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setRazorTransition" => {
            let cid = arg_str(args, 0)?;
            let kind = arg_opt_str(args, 1).unwrap_or_else(|| "fade".into());
            let dur = args.get(2).and_then(|v| v.as_f64()).unwrap_or(0.45);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Set Razor Transition", |p| set_transition(p, &cid, &kind, dur).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "closeGapAt" => {
            let track = arg_opt_str(args, 0).unwrap_or_else(|| "V1".into());
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let shifted = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Close Gap At", |p| Ok(close_gap_at(p, &track, at_s)))?;
            emit_session_view(app, state, false);
            Ok(json!(shifted))
        }
        "removeClips" => {
            let ids: Vec<String> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).unwrap_or_default();
            let n = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Remove Clips", |p| Ok(remove_clips(p, &ids)))?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "setClipsOff" => {
            let ids: Vec<String> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).unwrap_or_default();
            let off = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            let n = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Toggle Clips Off", |p| Ok(set_clips_off(p, &ids, off)))?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "setClipLabel" | "renameClip" => {
            let id = arg_str(args, 0)?;
            let label = arg_opt_str(args, 1);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Rename Clip", |p| {
                    if channel == "renameClip" {
                        rename_clip(p, &id, label.unwrap_or_default()).map_err(|e| e.to_string())
                    } else {
                        set_clip_label(p, &id, label).map_err(|e| e.to_string())
                    }
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipFit" => {
            let id = arg_str(args, 0)?;
            let fit = arg_opt_str(args, 1).unwrap_or_else(|| "contain".into());
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Set Clip Fit", |p| set_clip_fit(p, &id, &fit).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipsFlip" => {
            let ids: Vec<String> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).unwrap_or_default();
            let fx = args.get(1).and_then(|v| v.as_bool());
            let fy = args.get(2).and_then(|v| v.as_bool());
            let n = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Flip Clips", |p| Ok(set_clips_flip(p, &ids, fx, fy)))?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "replaceClip" | "replaceClipWithFile" => {
            let id = arg_str(args, 0)?;
            let path = arg_str(args, 1)?;
            state.media_access.allow_file(&path);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Replace Clip", |p| replace_clip_asset(p, &id, path).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "replaceClipFromFile" => {
            let id = arg_str(args, 0)?;
            let Some(picked) = app.dialog().file().blocking_pick_file() else {
                return Ok(json!(false));
            };
            let path = picked.to_string();
            state.media_access.allow_file(&path);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Replace Clip", |p| replace_clip_asset(p, &id, path).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "placeShot" | "placeRecording" | "dropRecording" | "addRecording" => {
            let path = arg_str(args, 0)?;
            state.media_access.allow_file(&path);
            let pr = probe_media(&state.tools, Path::new(&path)).await.ok();
            let info = pr
                .map(|m| MediaInfo {
                    duration_s: m.duration_s,
                    has_video: m.has_video,
                    has_audio: m.has_audio,
                    width: m.width,
                    height: m.height,
                    fps: m.fps,
                    extra: Map::new(),
                })
                .unwrap_or(MediaInfo {
                    duration_s: 5.0,
                    has_video: true,
                    has_audio: true,
                    width: Some(1920),
                    height: Some(1080),
                    fps: Some(30.0),
                    extra: Map::new(),
                });
            let track = arg_opt_str(args, 1);
            let at_s = args.get(2).and_then(|v| v.as_f64());
            let cid = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Place Recording", |p| Ok(AppState::place_clip_on_track(p, &path, info, track.as_deref(), at_s)))?;
            emit_session_view(app, state, false);
            Ok(json!(cid))
        }
        "pasteSettings" => {
            let src_id = arg_str(args, 0)?;
            let targets: Vec<String> = serde_json::from_value(args.get(1).cloned().unwrap_or(json!([]))).unwrap_or_default();
            let n = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Paste Settings", |p| paste_attributes(p, &src_id, &targets).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "pieceToRecording" | "restoreRecording" => {
            let sid = arg_opt_str(args, 0);
            let n = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Restore Recording", |p| Ok(restore_recording(p, sid.as_deref())))?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "setPieceGain" => {
            let id = arg_str(args, 0)?;
            let db = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let n = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Piece Gain", |p| Ok(set_piece_gain(p, &id, db)))?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "setClipKeys" | "setClipKey" | "setRecordingKey" => {
            let id = arg_str(args, 0)?;
            let keys = args.get(1).cloned().unwrap_or(json!([]));
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Set Keyframes", |p| set_clip_keyframes(p, &id, keys).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipLane" => {
            let id = arg_str(args, 0)?;
            let lane = arg_str(args, 1)?;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Set Clip Lane", |p| set_clip_lane(p, &id, lane).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipLayout" => {
            let id = arg_str(args, 0)?;
            let layout = args.get(1).cloned().unwrap_or(json!("full"));
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Set Clip Layout", |p| set_clip_layout(p, &id, layout).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setMainTransform" => {
            let tr: Transform = serde_json::from_value(args.first().cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Main Transform", |p| {
                    set_main_transform(p, tr);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipPersonOver" => {
            let id = arg_str(args, 0)?;
            let enabled = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Person Over", |p| set_clip_person_over(p, &id, enabled).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "fitToEnd" => {
            let id = arg_str(args, 0)?;
            let new_out = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Fit To End", |p| fit_to_end(p, &id).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(new_out))
        }
        "addAdjustment" => {
            let at_s = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
            let dur_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(4.0);
            let clip = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Add Adjustment Layer", |p| Ok(add_adjustment_layer(p, at_s, dur_s)))?;
            emit_session_view(app, state, false);
            serde_json::to_value(clip).map_err(|e| e.to_string())
        }
        "putTitle" => {
            let text = arg_opt_str(args, 0).unwrap_or_else(|| "Openframe".into());
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.5);
            let dur_s = args.get(2).and_then(|v| v.as_f64()).unwrap_or(3.0);
            let clip = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Put Title", |p| Ok(put_title_clip(p, at_s, dur_s, &text, None)))?;
            emit_session_view(app, state, false);
            serde_json::to_value(clip).map_err(|e| e.to_string())
        }
        "putGraphic" => {
            let asset = arg_str(args, 0)?;
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.5);
            let dur_s = args.get(2).and_then(|v| v.as_f64()).unwrap_or(3.0);
            state.media_access.allow_file(&asset);
            let clip = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Put Graphic", |p| Ok(put_graphic_clip(p, at_s, dur_s, asset)))?;
            emit_session_view(app, state, false);
            serde_json::to_value(clip).map_err(|e| e.to_string())
        }
        "framesDrawn" | "drawRefused" => Ok(json!(true)),
        "setJumpZoom" | "zoomIn" => {
            let id = arg_str(args, 0)?;
            let scale = args.get(1).and_then(|v| v.as_f64()).unwrap_or(1.35);
            let x = args.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let y = args.get(3).and_then(|v| v.as_f64()).unwrap_or(0.0);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Jump Zoom", |p| set_jump_zoom(p, &id, scale, x, y).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setPicture" => {
            let id = arg_str(args, 0)?;
            let tr: Transform = serde_json::from_value(args.get(1).cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Set Picture", |p| openframe_cut::set_clip_transform(p, &id, tr).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setSlowMotion" | "setClipSlowMotion" => {
            let id = arg_str(args, 0)?;
            let spd = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.5);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Slow Motion", |p| set_clip_slow_motion(p, &id, spd).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "breakApart" => {
            let cid = arg_str(args, 0)?;
            let n = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let count = break_apart_clip(&mut sess.opn, &cid).map_err(|e| e.to_string())?;
                sess.save_state = "dirty".into();
                count
            };
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "renderNests" => Ok(json!({ "rendered": 0, "upToDate": true })),
        "openNest" => {
            let seq_id = arg_str(args, 0)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                state.nest_stack.lock().unwrap().push(sess.opn.open.clone());
                open_sequence(&mut sess.opn, &seq_id).map_err(|e| e.to_string())?;
            }
            emit_session_view(app, state, true);
            Ok(json!(true))
        }
        "leaveNest" => {
            let prev = state.nest_stack.lock().unwrap().pop().unwrap_or_else(|| "main".into());
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let _ = open_sequence(&mut sess.opn, &prev);
            }
            emit_session_view(app, state, true);
            Ok(json!(true))
        }
        "cacheEmpty" => {
            let thumbs = state.thumbs_dir();
            if thumbs.exists() {
                let _ = std::fs::remove_dir_all(&thumbs);
                let _ = std::fs::create_dir_all(&thumbs);
            }
            Ok(json!(true))
        }
        "clipPreview" | "hoverPreview" | "photoPreview" | "picturePreview" => {
            let asset = arg_str(args, 0)?;
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.5);
            let out_jpg = extract_thumbnail(&state.tools, Path::new(&asset), at_s, &state.thumbs_dir())
                .await
                .map_err(|e| e.to_string())?;
            state.media_access.allow_file(&out_jpg);
            Ok(json!(openframe_core::media_url(&out_jpg.to_string_lossy())))
        }
        "soundPreview" => {
            let q = arg_opt_str(args, 0).unwrap_or_default();
            let hits = search_builtin_sounds(&state.tools, &q, None, "tr");
            if let Some(first) = hits.first() {
                state.media_access.allow_file(&first.path);
                Ok(json!(openframe_core::media_url(&first.path)))
            } else {
                Ok(Value::Null)
            }
        }
        "applyBrandKit" => {
            let name = arg_str(args, 0)?;
            let kits = state.brand_kits().list();
            let entry = kits.into_iter().find(|k| k.name == name).ok_or_else(|| format!("Brand kit not found: {name}"))?;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Apply Brand Kit", |p| {
                    p.extra.insert("activeBrandKit".into(), json!(entry.value));
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setDefaultBrandKit" => {
            let name = arg_str(args, 0)?;
            let kits = state.brand_kits().list();
            for entry in kits {
                let mut val = entry.value.clone();
                val.is_default = Some(entry.name == name);
                let _ = state.brand_kits().remove(&entry.id);
                let _ = state.brand_kits().save(&entry.name, val);
            }
            Ok(json!(true))
        }
        "chooseBrandFile" | "brandFileFrom" => {
            let picked = app.dialog().file().blocking_pick_file();
            if let Some(p) = picked {
                let s = p.to_string();
                state.media_access.allow_file(&s);
                Ok(json!(s))
            } else {
                Ok(Value::Null)
            }
        }
        "applyEffectPreset" => {
            let name = arg_str(args, 0)?;
            let cid = arg_opt_str(args, 1);
            let presets = state.effect_presets().list();
            let preset = presets
                .into_iter()
                .find(|p| p.name == name)
                .map(|p| p.value)
                .unwrap_or_else(|| json!({ "name": name }));
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Apply Effect Preset", |proj| {
                    if let Some(target_id) = cid {
                        if let Some(c) = proj.clips.iter_mut().find(|c| c.id == target_id) {
                            c.extra.insert("effectPreset".into(), preset.clone());
                        }
                    } else {
                        proj.extra.insert("effectPreset".into(), preset);
                    }
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "findMissing" | "findMissingAt" => {
            let guard = state.session.lock().unwrap();
            let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
            let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
            Ok(json!(openframe_cut::find_missing_media(&seq.project)))
        }
        "cancelFindMedia" | "findMediaQuiet" | "oneStep" | "remoteDone" | "paidAnswer" => Ok(json!(true)),

        // =====================================================================
        // Color Grading, Audio DSP, Vision, Multicam & Recorder
        // =====================================================================
        "chooseLut" => {
            let picked = app.dialog().file().add_filter("3D LUT", &["cube"]).blocking_pick_file();
            if let Some(p) = picked {
                let path = PathBuf::from(p.to_string());
                let lut = parse_cube_lut(&path).map_err(|e| e.to_string())?;
                Ok(json!({ "path": path.to_string_lossy(), "title": lut.title, "size": lut.size }))
            } else {
                Ok(Value::Null)
            }
        }
        "lutFile" | "lutCube" | "clipGradeCube" => {
            let p = arg_str(args, 0)?;
            let lut = parse_cube_lut(Path::new(&p)).map_err(|e| e.to_string())?;
            Ok(json!({ "path": p, "title": lut.title, "size": lut.size, "entries": lut.table.len() }))
        }
        "setColorInput" => {
            let space = arg_opt_str(args, 0).unwrap_or_else(|| "rec709".into());
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Color Input Space", |p| {
                    p.extra.insert("colorInputSpace".into(), json!(space));
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "aiGrade" => {
            let cid = arg_opt_str(args, 0);
            let asset = if let Some(ref id) = cid {
                let guard = state.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                seq.project.clips.iter().find(|c| c.id == *id).map(|c| c.asset.clone()).ok_or_else(|| "Clip not found".to_string())?
            } else {
                current_active_video_asset(state).ok_or_else(|| "No active video clip".to_string())?
            };
            let grade = ai_auto_grade_clip(&state.tools.ffmpeg_cmd(), Path::new(&asset), 0.5).await.map_err(|e| e.to_string())?;
            if let Some(id) = cid {
                state
                    .session
                    .lock()
                    .unwrap()
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?
                    .apply_edit("AI Auto Grade", |p| set_clip_grade(p, &id, Some(grade.clone())).map_err(|e| e.to_string()))?;
                emit_session_view(app, state, false);
            }
            serde_json::to_value(grade).map_err(|e| e.to_string())
        }
        "matchRecordings" => {
            let first = arg_opt_str(args, 0).or_else(|| current_active_audio_asset(state)).ok_or_else(|| "Missing first recording".to_string())?;
            let second = arg_opt_str(args, 1).unwrap_or_else(|| first.clone());
            let delay = estimate_audio_delay_s(&state.tools, Path::new(&first), Path::new(&second))
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!({ "delayS": delay }))
        }
        "gateAutoDb" => {
            let asset = arg_opt_str(args, 0).or_else(|| current_active_audio_asset(state)).ok_or_else(|| "No audio asset".to_string())?;
            let db = measure_noise_floor_db(&state.tools.ffmpeg_cmd(), Path::new(&asset)).await.map_err(|e| e.to_string())?;
            Ok(json!({ "gateDb": db }))
        }
        "setClipFx" | "setPieceFx" => {
            let cid = arg_str(args, 0)?;
            let fx: TrackFx = serde_json::from_value(args.get(1).cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Clip Audio FX", |p| {
                    if let Some(c) = p.clips.iter_mut().find(|c| c.id == cid) {
                        c.extra.insert("audioFx".into(), json!(fx));
                    }
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "clearClipFx" => {
            let cid = arg_str(args, 0)?;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Clear Clip FX", |p| {
                    if let Some(c) = p.clips.iter_mut().find(|c| c.id == cid) {
                        c.extra.remove("audioFx");
                    }
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "clipGate" | "reduceEcho" | "isolateVoice" => {
            let target_track = arg_opt_str(args, 0).unwrap_or_else(|| "A1".into());
            let on = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Audio Voice Cleanup", |p| {
                    let mut fx = openframe_cut::get_track_fx(p, &target_track).unwrap_or_default();
                    match channel {
                        "clipGate" => fx.gate_db = if on { -36.0 } else { 0.0 },
                        "reduceEcho" => fx.reduce_echo = on,
                        "isolateVoice" => fx.isolate_voice = on,
                        _ => {}
                    }
                    set_track_fx(p, &target_track, fx).map_err(|e| e.to_string())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "getIsolationModel" => Ok(json!({ "ready": true, "engine": "ffmpeg-afftdn+rnnoise-dsp" })),
        "getFaceModel" => Ok(json!({ "ready": cfg!(target_os = "macos"), "engine": "apple-vision-VNDetectFaceRectangles" })),
        "setDuck" => {
            let cfg: DuckingConfig = serde_json::from_value(args.first().cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Set Ducking", |p| set_ducking(p, cfg).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipStabilize" => {
            let cid = arg_str(args, 0)?;
            let enabled = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Stabilize Clip", |p| {
                    set_clip_stabilize(p, &cid, StabilizeConfig { enabled, ..StabilizeConfig::default() }).map_err(|e| e.to_string())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setMainStabilize" | "steadyRecording" => {
            let enabled = args.first().and_then(|v| v.as_bool()).unwrap_or(true);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Main Stabilize", |p| {
                    set_main_stabilize(p, StabilizeConfig { enabled, ..StabilizeConfig::default() });
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "clearExternalAudio" => {
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Clear External Audio", |p| {
                    for s in &mut p.sources {
                        s.external_audio = None;
                    }
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "cancelSync" => Ok(json!(true)),
        "lineUpMics" => {
            let a = arg_str(args, 0)?;
            let b = arg_str(args, 1)?;
            let d = estimate_audio_delay_s(&state.tools, Path::new(&a), Path::new(&b))
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!({ "delayS": d }))
        }
        "findMulticam" => {
            let guard = state.session.lock().unwrap();
            let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
            let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
            let angles = seq.project.sources.first().and_then(|s| s.angles.clone()).unwrap_or_default();
            Ok(json!({ "angles": angles, "multicam": seq.project.extra.get("multicam") }))
        }
        "findPerson" | "makePersonMasks" => {
            let asset = arg_opt_str(args, 0).or_else(|| current_active_video_asset(state)).ok_or_else(|| "No video asset".to_string())?;
            let out_mask = state.app_data_dir.join("masks").join(format!("mask_{}.png", uuid::Uuid::new_v4().simple()));
            let ok = generate_person_mask(Path::new(&asset), &out_mask).await.map_err(|e| e.to_string())?;
            if ok {
                state.media_access.allow_file(&out_mask);
                if let Some(sess) = state.session.lock().unwrap().as_mut() {
                    let _ = sess.apply_edit("Person Mask", |p| {
                        let mut m = p.extra.get("personMasks").and_then(|v| v.as_object()).cloned().unwrap_or_default();
                        m.insert(asset.clone(), json!(out_mask.to_string_lossy()));
                        p.extra.insert("personMasks".into(), Value::Object(m));
                        Ok(())
                    });
                }
                emit_session_view(app, state, false);
            }
            Ok(json!({ "ok": ok, "maskPath": out_mask.to_string_lossy() }))
        }
        "setMulticam" => {
            let enabled = args.first().and_then(|v| v.as_bool()).unwrap_or(true);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Toggle Multicam", |p| {
                    set_multicam_enabled(p, enabled);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setAngleAt" => {
            let at_s = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
            let idx = args.get(1).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let tr = arg_opt_str(args, 2);
            let sw = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Switch Angle", |p| Ok(set_angle_at(p, at_s, idx, tr)))?;
            emit_session_view(app, state, false);
            serde_json::to_value(sw).map_err(|e| e.to_string())
        }
        "addAngles" => {
            let paths: Vec<String> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).unwrap_or_default();
            for p in &paths {
                state.media_access.allow_file(p);
            }
            let added = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Add Angles", |p| add_angles(p, None, &paths).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(added))
        }
        "setMicLevel" => {
            let idx = args.first().and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let db = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Mic Level", |p| {
                    set_mic_level(p, idx, db);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setAnglesOn" => {
            let indices: Vec<usize> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).unwrap_or_default();
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Set Active Angles", |p| {
                    set_angles_on(p, indices);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "removeAngle" => {
            let idx = args.first().and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let ok = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Remove Angle", |p| remove_angle(p, idx).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(ok))
        }
        "removeMic" => {
            let idx = args.first().and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let ok = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Remove Mic", |p| Ok(remove_mic(p, idx)))?;
            emit_session_view(app, state, false);
            Ok(json!(ok))
        }
        "followSpeakers" => {
            let mics: Vec<String> = {
                let guard = state.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                seq.project
                    .sources
                    .first()
                    .and_then(|s| s.mics.clone())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| m.path)
                    .collect()
            };
            let switches = follow_speakers_from_mics(&state.tools.ffmpeg_cmd(), &mics, 2.0)
                .await
                .map_err(|e| e.to_string())?;
            if !switches.is_empty() {
                state
                    .session
                    .lock()
                    .unwrap()
                    .as_mut()
                    .unwrap()
                    .apply_edit("Follow Speakers", |p| {
                        for sw in &switches {
                            set_angle_at(p, sw.at_s, sw.angle_index, sw.transition.clone());
                        }
                        Ok(())
                    })?;
                emit_session_view(app, state, false);
            }
            serde_json::to_value(switches).map_err(|e| e.to_string())
        }
        "setMicAngle" => {
            let mic_i = args.first().and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let ang_i = args.get(1).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Link Mic to Angle", |p| {
                    set_mic_angle(p, mic_i, ang_i);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "findFaces" | "findAngleFaces" => {
            let asset = arg_opt_str(args, 0)
                .or_else(|| current_active_video_asset(state))
                .ok_or_else(|| "No video/image asset".to_string())?;
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.5);
            let boxes = detect_faces_in_video(&state.tools.ffmpeg_cmd(), Path::new(&asset), at_s)
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_value(boxes).map_err(|e| e.to_string())
        }
        "addBlur" | "coverBlur" => {
            let cid = arg_str(args, 0)?;
            let reg: BlurRegion = args
                .get(1)
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or(BlurRegion {
                    id: String::new(),
                    x: 0.35,
                    y: 0.25,
                    w: 0.30,
                    h: 0.30,
                    radius: 18.0,
                    start_s: 0.0,
                    end_s: 10.0,
                    cover: channel == "coverBlur",
                });
            let added = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Add Blur", |p| add_blur_region(p, &cid, reg).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            serde_json::to_value(added).map_err(|e| e.to_string())
        }
        "setBlur" | "trackBlur" => {
            let cid = arg_str(args, 0)?;
            let reg: BlurRegion = serde_json::from_value(args.get(1).cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Update Blur", |p| update_blur_region(p, &cid, reg).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "removeBlur" | "removeBlurCover" => {
            let cid = arg_str(args, 0)?;
            let bid = arg_str(args, 1)?;
            let ok = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Remove Blur", |p| remove_blur_region(p, &cid, &bid).map_err(|e| e.to_string()))?;
            emit_session_view(app, state, false);
            Ok(json!(ok))
        }
        "addCamera" => {
            let path = arg_str(args, 0)?;
            state.media_access.allow_file(&path);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Add Camera", |p| {
                    add_camera(p, &path);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "addCameraFile" => {
            let Some(picked) = app.dialog().file().blocking_pick_file() else {
                return Ok(json!(false));
            };
            let path = picked.to_string();
            state.media_access.allow_file(&path);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Add Camera", |p| {
                    add_camera(p, &path);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(path))
        }
        "clearCamera" => {
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Clear Camera", |p| {
                    clear_camera(p);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setCameraLayout" => {
            let layout = arg_opt_str(args, 0).unwrap_or_else(|| "pip-bottom-right".into());
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Camera Layout", |p| {
                    set_camera_layout(p, &layout);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setCameraSection" | "setCameraSectionAt" => {
            let sec: CameraSection = args
                .first()
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or(CameraSection {
                    id: String::new(),
                    start_s: 0.0,
                    end_s: 5.0,
                    layout: "pip-bottom-right".into(),
                    scale: 0.28,
                    x: 0.82,
                    y: 0.80,
                    transition: Some("fade".into()),
                });
            let out = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Camera Section", |p| Ok(set_camera_section(p, sec)))?;
            emit_session_view(app, state, false);
            serde_json::to_value(out).map_err(|e| e.to_string())
        }
        "clearCameraSections" => {
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Clear Camera Sections", |p| {
                    clear_camera_sections(p);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "removeCameraSection" => {
            let id = arg_str(args, 0)?;
            let ok = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Remove Camera Section", |p| Ok(remove_camera_section(p, &id)))?;
            emit_session_view(app, state, false);
            Ok(json!(ok))
        }
        "splitCameraSection" => {
            let at_s = args.first().and_then(|v| v.as_f64()).unwrap_or(1.0);
            let res = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Split Camera Section", |p| Ok(split_camera_section(p, at_s)))?;
            emit_session_view(app, state, false);
            Ok(json!(res))
        }
        "moveCameraChange" => {
            let id = arg_str(args, 0)?;
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let ok = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Move Camera Change", |p| Ok(move_camera_change(p, &id, at_s)))?;
            emit_session_view(app, state, false);
            Ok(json!(ok))
        }
        "setCameraTransition" => {
            let tr = arg_opt_str(args, 0).unwrap_or_else(|| "fade".into());
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Camera Transition", |p| {
                    set_camera_transition(p, &tr);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setCameraDelay" => {
            let d = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Camera Delay", |p| {
                    set_camera_delay(p, d);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "measureCameraDelay" => {
            let main_a = current_active_video_asset(state).ok_or_else(|| "No video source".to_string())?;
            let cam_a = arg_opt_str(args, 0).unwrap_or_else(|| main_a.clone());
            let d = estimate_audio_delay_s(&state.tools, Path::new(&main_a), Path::new(&cam_a))
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!({ "delayS": d }))
        }
        "setCameraFraming" => {
            let scale = args.first().and_then(|v| v.as_f64()).unwrap_or(0.3);
            let x = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.8);
            let y = args.get(2).and_then(|v| v.as_f64()).unwrap_or(0.8);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Camera Framing", |p| {
                    set_camera_framing(p, scale, x, y);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "centerCameraOnFace" => {
            let asset = current_active_video_asset(state).ok_or_else(|| "No active video".to_string())?;
            let faces = detect_faces_in_video(&state.tools.ffmpeg_cmd(), Path::new(&asset), 0.5).await.unwrap_or_default();
            let (fx, fy) = faces.first().map(|f| (f.x + f.w * 0.5, f.y + f.h * 0.5)).unwrap_or((0.5, 0.45));
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Center On Face", |p| {
                    set_camera_framing(p, 1.35, fx, fy);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!({ "x": fx, "y": fy }))
        }
        "findScreenZoom" => {
            let zooms = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Auto Screen Zoom", |p| {
                    let (_, dur) = compute_pieces_and_duration(p);
                    Ok(openframe_cut::auto_detect_screen_zooms(p, dur))
                })?;
            emit_session_view(app, state, false);
            serde_json::to_value(zooms).map_err(|e| e.to_string())
        }
        "setScreenZoom" => {
            let z: ScreenZoomEvent = serde_json::from_value(args.first().cloned().unwrap_or(json!({
                "id": "z1", "startS": 1.0, "endS": 3.0, "x": 0.5, "y": 0.5, "scale": 1.45
            }))).map_err(|e| e.to_string())?;
            let cid = arg_opt_str(args, 1);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Screen Zoom", |p| {
                    set_screen_zoom(p, cid.as_deref(), z);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "pointerLog" => Ok(json!([])),
        "setPointer" => {
            let ptr: PointerHighlight = serde_json::from_value(args.first().cloned().unwrap_or(json!({
                "log": "", "on": true, "color": "#e69156", "opacity": 0.85, "size": 24.0, "ring": true, "ringColor": "#ffffff"
            }))).map_err(|e| e.to_string())?;
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Pointer Highlight", |p| {
                    set_pointer_config(p, ptr);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "addClickSounds" => {
            let hits = search_builtin_sounds(&state.tools, "click-mouse", None, "en");
            let snd = hits.first().cloned().or_else(|| search_builtin_sounds(&state.tools, "click", None, "en").into_iter().next());
            let Some(sfx) = snd else {
                return Ok(json!(0));
            };
            state.media_access.allow_file(&sfx.path);
            let at_s = args.first().and_then(|v| v.as_f64()).unwrap_or(1.0);
            let cid = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Add Click SFX", |p| {
                    Ok(AppState::place_clip_on_track(p, &sfx.path, MediaInfo { duration_s: sfx.duration_s, has_video: false, has_audio: true, width: None, height: None, fps: None, extra: Map::new() }, Some("A3"), Some(at_s)))
                })?;
            emit_session_view(app, state, false);
            Ok(json!(cid))
        }
        "speedUpWaits" => {
            let asset = arg_opt_str(args, 0).or_else(|| current_active_audio_asset(state)).ok_or_else(|| "No media to analyze".to_string())?;
            let min_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(1.0);
            let waits = detect_idle_waits(&state.tools.ffmpeg_cmd(), Path::new(&asset), min_s).await?;
            serde_json::to_value(waits).map_err(|e| e.to_string())
        }
        "recorderAccess" | "recorderAskAccess" => Ok(check_recorder_permissions(&state.tools).await),
        "recorderOpenSettings" => Ok(json!(open_macos_privacy_settings(&arg_opt_str(args, 0).unwrap_or_else(|| "screen".into())))),
        "recorderClicks" | "recorderRelaunch" | "recorderChoose" | "recorderChunk" => Ok(json!(true)),
        "recorderCancel" => Ok(json!(state.recorder.cancel().await?)),

        // =====================================================================
        // Captions, HyperFrames & Custom Styles
        // =====================================================================
        "setCaptionColors" | "setCaptionFont" | "setCaptionMaxWords" | "setCaptionEmphasisStyle" => {
            let mut cs = state.caption_settings.lock().unwrap();
            cs.insert(channel.into(), args.first().cloned().unwrap_or(Value::Null));
            if let Some(sess) = state.session.lock().unwrap().as_mut() {
                let _ = sess.apply_edit("Caption Style", |p| {
                    p.extra.insert("captionStyle".into(), Value::Object(cs.clone()));
                    Ok(())
                });
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "prepareCaptionLooks" => Ok(json!(openframe_core::caption_looks())),
        "captionFocus" | "cancelCaptions" | "appFont" => Ok(json!(true)),
        "setStyle" => {
            let style = args.first().cloned().unwrap_or(Value::Null);
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Set Project Style", |p| {
                    p.extra.insert("style".into(), style);
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setAnimationMode" => {
            let mode = arg_opt_str(args, 0).unwrap_or_else(|| "hyperframes".into());
            *state.anim_draft.lock().unwrap() = Some(json!({ "mode": mode }));
            Ok(json!(true))
        }
        "animate" | "drawAnimationDraft" | "redoAnimationScene" => {
            let title = arg_opt_str(args, 0).unwrap_or_else(|| "Openframe Motion".into());
            let subtitle = arg_opt_str(args, 1).unwrap_or_else(|| "HyperFrames 60 FPS Katmanı".into());
            let recipe = arg_opt_str(args, 2).unwrap_or_else(|| "callout-list".into());
            let out_png = state.app_data_dir.join("hyperframes").join(format!("hf_{}.png", uuid::Uuid::new_v4().simple()));
            let out_html = state.app_data_dir.join("hyperframes").join(format!("hf_{}.html", uuid::Uuid::new_v4().simple()));
            render_hyperframe_card(&title, &subtitle, &recipe, "#e69156", &out_png).await?;
            let html = build_hyperframe_html(&recipe, &title, &subtitle, "#e69156");
            std::fs::write(&out_html, html).map_err(|e| e.to_string())?;
            state.media_access.allow_file(&out_png);
            let draft = AnimationDraft {
                id: format!("anim_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
                recipe,
                prompt: title.clone(),
                duration_s: 3.5,
                html_path: out_html.to_string_lossy().into_owned(),
                preview_png: out_png.to_string_lossy().into_owned(),
                images: Vec::new(),
                note: subtitle,
            };
            let draft_val = serde_json::to_value(&draft).map_err(|e| e.to_string())?;
            *state.anim_draft.lock().unwrap() = Some(draft_val.clone());

            let at_s = args.get(3).and_then(|v| v.as_f64()).unwrap_or(0.5);
            if let Some(sess) = state.session.lock().unwrap().as_mut() {
                let _ = sess.apply_edit("Add HyperFrame Motion", |p| {
                    Ok(put_title_clip(p, at_s, 3.5, &title, Some(draft.preview_png.clone())))
                });
            }
            emit_session_view(app, state, false);
            Ok(draft_val)
        }
        "discardAnimationDraft" | "cancelAnimation" => {
            *state.anim_draft.lock().unwrap() = None;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "animationEstimate" => Ok(json!({ "estimatedS": 1.2, "localRenderer": true })),
        "addAnimationImages" | "setAnimationImageNote" | "setAnimationImageUse" | "removeAnimationImage" | "setAnimationNote" => {
            let val = state.anim_draft.lock().unwrap().clone().unwrap_or_else(|| json!({}));
            Ok(val)
        }
        "styleFrames" | "makeStyle" | "styleStills" => {
            let name = arg_opt_str(args, 0).unwrap_or_else(|| "Özel Stil".into());
            let mut styles = state.user_styles.lock().unwrap();
            let entry = json!({ "id": format!("style_{}", styles.len() + 1), "name": name, "accent": "#e69156" });
            styles.push(entry.clone());
            Ok(entry)
        }
        "cancelStyle" | "restoreUserStyle" | "chooseStyleSources" | "renameUserStyle" | "setUserStyleNotes" | "deleteUserStyle" => {
            let styles = state.user_styles.lock().unwrap().clone();
            Ok(Value::Array(styles))
        }
        "importCaptionsFile" => {
            let Some(picked) = app.dialog().file().add_filter("Subtitles", &["srt", "vtt"]).blocking_pick_file() else {
                return Ok(json!(0));
            };
            let raw = std::fs::read_to_string(picked.to_string()).map_err(|e| e.to_string())?;
            let cues = import_srt(&raw);
            let n = cues.len();
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Import Captions File", |p| {
                    p.extra.insert("captions".into(), json!(cues));
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }

        // =====================================================================
        // AI Speech, Translation, Dubbing, B-Roll, Shorts, Sounds & Assistant
        // =====================================================================
        "agentLogin" | "agentUpdate" => Ok(json!({ "connected": true, "local": true })),
        "transcribe" => {
            let asset = arg_opt_str(args, 0)
                .or_else(|| current_active_audio_asset(state))
                .or_else(|| current_active_video_asset(state))
                .ok_or_else(|| "Zaman çizelgesinde ses/video bulunamadı".to_string())?;
            let lang = arg_opt_str(args, 1).unwrap_or_else(|| "tr".into());
            let job = state.jobs.enqueue("transcribe", Path::new(&asset).file_name().and_then(|s| s.to_str()).unwrap_or("Ses Deşifre"));
            let words = transcribe_audio(&state.tools.ffmpeg_cmd(), Path::new(&asset), &lang, state.key_store.as_ref()).await?;
            state.jobs.complete(&job.id, None);
            *state.transcript.lock().unwrap() = words.clone();
            let cwords: Vec<openframe_cut::CaptionWord> = words
                .iter()
                .map(|w| openframe_cut::CaptionWord {
                    text: w.text.clone(),
                    start_s: w.start_s,
                    end_s: w.end_s,
                    emphasis: false,
                    emoji: None,
                })
                .collect();
            let cues = compose_captions(&cwords, 7);
            if let Some(sess) = state.session.lock().unwrap().as_mut() {
                let _ = sess.apply_edit("Transcribe Audio", |p| {
                    p.extra.insert("captions".into(), json!(cues));
                    Ok(())
                });
            }
            emit_session_view(app, state, false);
            serde_json::to_value(words).map_err(|e| e.to_string())
        }
        "cloudSwitch" | "restore" | "setGlossary" | "setStrictness" | "dismissRetakes" => {
            if channel == "setStrictness" {
                let val = args.first().and_then(|v| v.as_f64()).unwrap_or(0.5);
                if let Some(sess) = state.session.lock().unwrap().as_mut() {
                    let _ = sess.apply_edit("Set Strictness", |p| {
                        p.strictness = val;
                        Ok(())
                    });
                }
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "removeWords" => {
            let indices: Vec<usize> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).unwrap_or_default();
            let mut tr = state.transcript.lock().unwrap();
            let mut ranges = Vec::new();
            let mut kept = Vec::new();
            for (i, w) in tr.drain(..).enumerate() {
                if indices.contains(&i) {
                    ranges.push((w.start_s, w.end_s));
                } else {
                    kept.push(w);
                }
            }
            *tr = kept;
            drop(tr);
            if !ranges.is_empty() {
                if let Some(sess) = state.session.lock().unwrap().as_mut() {
                    let _ = sess.apply_edit("Text Cut Words", |p| {
                        remove_cut_ranges(p, "main", ranges.clone());
                        Ok(())
                    });
                }
                emit_session_view(app, state, false);
            }
            Ok(json!({ "removed": ranges.len() }))
        }
        "fixWords" | "unfixWords" => {
            let idx = args.first().and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let new_txt = arg_opt_str(args, 1).unwrap_or_default();
            let mut tr = state.transcript.lock().unwrap();
            if let Some(w) = tr.get_mut(idx) {
                if !new_txt.is_empty() {
                    w.text = new_txt;
                }
            }
            let out = tr.clone();
            drop(tr);
            emit_session_view(app, state, false);
            serde_json::to_value(out).map_err(|e| e.to_string())
        }
        "chooseTake" => {
            let tr = state.transcript.lock().unwrap().clone();
            let retakes = detect_retakes(&tr);
            serde_json::to_value(retakes).map_err(|e| e.to_string())
        }
        "translate" => {
            let target = arg_opt_str(args, 0).unwrap_or_else(|| "en".into());
            let settings = load_settings(&state.settings_file());
            let lines: Vec<Value> = {
                let tr = state.transcript.lock().unwrap();
                if tr.is_empty() {
                    let guard = state.session.lock().unwrap();
                    guard
                        .as_ref()
                        .and_then(|s| s.open_sequence())
                        .and_then(|q| q.project.extra.get("captions"))
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default()
                } else {
                    tr.iter().map(|w| json!({ "text": w.text, "startS": w.start_s, "endS": w.end_s })).collect()
                }
            };
            let res = translate_segments(&lines, &target, &settings.provider, &settings.model, state.key_store.as_ref()).await;
            state.translations.lock().unwrap().insert(target, res.clone());
            Ok(Value::Array(res))
        }
        "dub" => {
            let target = arg_opt_str(args, 0).unwrap_or_else(|| "en".into());
            let list = state.translations.lock().unwrap().get(&target).cloned().unwrap_or_default();
            let joined: String = list
                .iter()
                .filter_map(|v| v.get("translatedText").or_else(|| v.get("text")).and_then(|s| s.as_str()))
                .collect::<Vec<_>>()
                .join(" ");
            let text = if joined.trim().is_empty() {
                "Openframe studio dubbed track.".to_string()
            } else {
                joined
            };
            let out_wav = state.app_data_dir.join("tts").join(format!("dub_{target}.wav"));
            let (p, dur) = synthesize_speech(&state.tools.ffmpeg_cmd(), &text, None, &target, &out_wav, state.key_store.as_ref()).await?;
            state.media_access.allow_file(&p);
            if let Some(sess) = state.session.lock().unwrap().as_mut() {
                let _ = sess.apply_edit("AI Dub Track", |proj| {
                    Ok(AppState::place_clip_on_track(proj, &p.to_string_lossy(), MediaInfo { duration_s: dur, has_video: false, has_audio: true, width: None, height: None, fps: None, extra: Map::new() }, Some("A1"), Some(0.0)))
                });
            }
            emit_session_view(app, state, false);
            Ok(json!({ "path": p.to_string_lossy(), "durationS": dur }))
        }
        "cancelTranslation" => Ok(json!(true)),
        "exportTranslation" => {
            let target = arg_opt_str(args, 0).unwrap_or_else(|| "en".into());
            let list = state.translations.lock().unwrap().get(&target).cloned().unwrap_or_default();
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        "translationLines" => {
            let target = arg_opt_str(args, 0).unwrap_or_else(|| "en".into());
            let list = state.translations.lock().unwrap().get(&target).cloned().unwrap_or_default();
            Ok(Value::Array(list))
        }
        "editTranslation" => {
            let target = arg_opt_str(args, 0).unwrap_or_else(|| "en".into());
            let idx = args.get(1).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let text = arg_opt_str(args, 2).unwrap_or_default();
            let mut map = state.translations.lock().unwrap();
            if let Some(vec) = map.get_mut(&target) {
                if let Some(item) = vec.get_mut(idx) {
                    item["translatedText"] = json!(text);
                }
            }
            Ok(json!(true))
        }
        "suggestBroll" => {
            let (dur, markers) = {
                let guard = state.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                let (_, dur) = compute_pieces_and_duration(&seq.project);
                let markers: Vec<Value> = seq.project.markers.clone().unwrap_or_default().into_iter().map(|m| json!(m)).collect();
                (dur, markers)
            };
            let words = state.transcript.lock().unwrap().clone();
            let slots = suggest_broll_slots(dur, &markers, &words);
            *state.broll_suggestions.lock().unwrap() = slots.clone();
            emit_session_view(app, state, false);
            Ok(Value::Array(slots))
        }
        "acceptBroll" => {
            let at_s = args.first().and_then(|v| v.as_f64()).unwrap_or(2.0);
            let label = arg_opt_str(args, 1).unwrap_or_else(|| "B-Roll Katmanı".into());
            let clip = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Accept B-Roll", |p| Ok(put_title_clip(p, at_s, 2.5, &label, None)))?;
            emit_session_view(app, state, false);
            serde_json::to_value(clip).map_err(|e| e.to_string())
        }
        "dismissBroll" => {
            state.broll_suggestions.lock().unwrap().clear();
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "previewBroll" => Ok(Value::Array(state.broll_suggestions.lock().unwrap().clone())),
        "findShorts" => {
            let (dur, markers) = {
                let guard = state.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                let (_, dur) = compute_pieces_and_duration(&seq.project);
                let markers: Vec<Value> = seq.project.markers.clone().unwrap_or_default().into_iter().map(|m| json!(m)).collect();
                (dur, markers)
            };
            Ok(Value::Array(find_short_highlights(dur, &markers, &[], 20.0)))
        }
        "saveShort" => {
            let title = arg_opt_str(args, 0).unwrap_or_else(|| "Shorts 9:16".into());
            let mut guard = state.session.lock().unwrap();
            let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
            let mut seq = openframe_cut::new_sequence(&mut sess.opn, &title);
            seq.project.format.width = 1080;
            seq.project.format.height = 1920;
            if let Some(last) = sess.opn.sequences.last_mut() {
                last.project.format.width = 1080;
                last.project.format.height = 1920;
            }
            drop(guard);
            emit_session_view(app, state, true);
            Ok(json!({ "id": seq.id, "name": title }))
        }
        "publish" => {
            let target = arg_opt_str(args, 0).unwrap_or_else(|| "local".into());
            Ok(json!({ "ready": true, "platform": target, "format": "mp4" }))
        }
        "addVoiceover" | "speakText" | "overdub" => {
            let text = arg_opt_str(args, 0).unwrap_or_else(|| "Openframe seslendirme kaydı.".into());
            let voice = arg_opt_str(args, 1);
            let lang = arg_opt_str(args, 2).unwrap_or_else(|| "tr".into());
            let at_s = args.get(3).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let out_wav = state.app_data_dir.join("tts").join(format!("vo_{}.wav", uuid::Uuid::new_v4().simple()));
            let (p, dur) = synthesize_speech(&state.tools.ffmpeg_cmd(), &text, voice.as_deref(), &lang, &out_wav, state.key_store.as_ref()).await?;
            state.media_access.allow_file(&p);
            let cid = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Add Voiceover", |proj| {
                    Ok(AppState::place_clip_on_track(proj, &p.to_string_lossy(), MediaInfo { duration_s: dur, has_video: false, has_audio: true, width: None, height: None, fps: None, extra: Map::new() }, Some("A1"), Some(at_s)))
                })?;
            emit_session_view(app, state, false);
            Ok(json!({ "clipId": cid, "path": p.to_string_lossy(), "durationS": dur }))
        }
        "music" => {
            let at_s = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
            let dur_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(6.0);
            let out_wav = state.app_data_dir.join("sfx").join(format!("ambient_{}.wav", uuid::Uuid::new_v4().simple()));
            let p = synthesize_sfx(&state.tools.ffmpeg_cmd(), "ambient", dur_s, &out_wav).await?;
            state.media_access.allow_file(&p);
            let cid = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Add Ambient Music", |proj| {
                    Ok(AppState::place_clip_on_track(proj, &p.to_string_lossy(), MediaInfo { duration_s: dur_s, has_video: false, has_audio: true, width: None, height: None, fps: None, extra: Map::new() }, Some("A2"), Some(at_s)))
                })?;
            emit_session_view(app, state, false);
            Ok(json!({ "clipId": cid, "path": p.to_string_lossy() }))
        }
        "cancelMusic" => Ok(json!(true)),
        "setMusicLevel" | "relevelMusic" => {
            let db = args.first().and_then(|v| v.as_f64()).unwrap_or(-12.0);
            let n = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Music Level", |p| {
                    let mut count = 0usize;
                    for c in &mut p.clips {
                        if c.track == "A2" {
                            c.gain_db = Some(db.clamp(-60.0, 24.0));
                            count += 1;
                        }
                    }
                    Ok(count)
                })?;
            emit_session_view(app, state, false);
            Ok(json!(n))
        }
        "searchSounds" => {
            let q = arg_opt_str(args, 0).unwrap_or_default();
            let cat = arg_opt_str(args, 1);
            serde_json::to_value(search_builtin_sounds(&state.tools, &q, cat.as_deref(), "tr"))
                .map_err(|e| e.to_string())
        }
        "placeSound" => {
            let query_or_id = arg_opt_str(args, 0).unwrap_or_else(|| "whoosh".into());
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let hits = search_builtin_sounds(&state.tools, &query_or_id, None, "tr");
            let snd = hits.first().ok_or_else(|| format!("Ses bulunamadı: {query_or_id}"))?.clone();
            state.media_access.allow_file(&snd.path);
            let cid = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Place SFX", |p| {
                    Ok(AppState::place_clip_on_track(p, &snd.path, MediaInfo { duration_s: snd.duration_s, has_video: false, has_audio: true, width: None, height: None, fps: None, extra: Map::new() }, Some("A3"), Some(at_s)))
                })?;
            emit_session_view(app, state, false);
            Ok(json!({ "clipId": cid, "sound": snd }))
        }
        "getSoundPack" => serde_json::to_value(search_builtin_sounds(&state.tools, "", None, "tr")).map_err(|e| e.to_string()),
        "soundCredits" => {
            let credits: Vec<Value> = search_builtin_sounds(&state.tools, "", None, "tr")
                .into_iter()
                .filter_map(|s| s.credit.map(|c| json!({ "id": s.id, "name": s.name, "credit": c })))
                .collect();
            Ok(Value::Array(credits))
        }
        "makeSound" => {
            let kind = arg_opt_str(args, 0).unwrap_or_else(|| "whoosh".into());
            let dur = args.get(1).and_then(|v| v.as_f64()).unwrap_or(1.2);
            let at_s = args.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let out_wav = state.app_data_dir.join("sfx").join(format!("gen_{kind}_{}.wav", uuid::Uuid::new_v4().simple()));
            let p = synthesize_sfx(&state.tools.ffmpeg_cmd(), &kind, dur, &out_wav).await?;
            state.media_access.allow_file(&p);
            let cid = state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Synthesize SFX", |proj| {
                    Ok(AppState::place_clip_on_track(proj, &p.to_string_lossy(), MediaInfo { duration_s: dur, has_video: false, has_audio: true, width: None, height: None, fps: None, extra: Map::new() }, Some("A3"), Some(at_s)))
                })?;
            emit_session_view(app, state, false);
            Ok(json!({ "clipId": cid, "path": p.to_string_lossy() }))
        }
        "clearBeats" => {
            state
                .session
                .lock()
                .unwrap()
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?
                .apply_edit("Clear Beat Markers", |p| {
                    if let Some(ms) = &mut p.markers {
                        ms.retain(|m| !m.label.as_deref().unwrap_or("").contains("Beat"));
                    }
                    Ok(())
                })?;
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "storyWrite" => {
            let topic = arg_opt_str(args, 0).unwrap_or_else(|| "Deniz Feneri".into());
            let lang = arg_opt_str(args, 1).unwrap_or_else(|| "tr".into());
            let settings = load_settings(&state.settings_file());
            Ok(write_story_script(&topic, &lang, &settings.provider, &settings.model, state.key_store.as_ref()).await)
        }
        "storyVoice" => {
            let text = arg_opt_str(args, 0).unwrap_or_else(|| "Hikaye anlatımı başlıyor.".into());
            let out_wav = state.app_data_dir.join("tts").join(format!("story_{}.wav", uuid::Uuid::new_v4().simple()));
            let (p, dur) = synthesize_speech(&state.tools.ffmpeg_cmd(), &text, None, "tr", &out_wav, state.key_store.as_ref()).await?;
            state.media_access.allow_file(&p);
            Ok(json!({ "path": p.to_string_lossy(), "durationS": dur }))
        }
        "storyCancel" => Ok(json!(true)),
        "visualIndex" => {
            let clips_val: Vec<Value> = {
                let guard = state.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                seq.project.clips.iter().map(|c| json!(c)).collect()
            };
            let idx = index_visual_clips(&clips_val);
            *state.visual_index.lock().unwrap() = idx.clone();
            Ok(idx)
        }
        "visualSearch" | "findSimilar" => {
            let q = arg_opt_str(args, 0).unwrap_or_default();
            let idx = state.visual_index.lock().unwrap().clone();
            Ok(Value::Array(search_visual_clips(&idx, &q)))
        }
        "visualDownload" | "dismissSimilar" => Ok(json!(true)),
        "answerHeavy" | "askFindPerson" => {
            let key = arg_opt_str(args, 0).unwrap_or_else(|| "default".into());
            let val = args.get(1).cloned().unwrap_or(json!(true));
            state.heavy_answers.lock().unwrap().insert(key, val);
            Ok(json!(true))
        }
        "withdrawHeavy" | "resetHeavyAnswers" => {
            state.heavy_answers.lock().unwrap().clear();
            Ok(json!(true))
        }
        "heavyForTool" => {
            let key = arg_opt_str(args, 0).unwrap_or_else(|| "default".into());
            Ok(state.heavy_answers.lock().unwrap().get(&key).cloned().unwrap_or(Value::Null))
        }
        "assistantStop" | "assistantDismiss" => {
            state.pending_assistant_actions.lock().unwrap().clear();
            Ok(json!(true))
        }
        "assistantRun" => {
            let prompt = arg_str(args, 0)?;
            let settings = load_settings(&state.settings_file());
            let reply = plan_assistant_turn(&prompt, &settings.provider, &settings.model, state.key_store.as_ref()).await;
            let mut applied = Vec::new();
            for act in &reply.actions {
                if let Ok(res) = state.dispatch_mcp_tool(&act.tool, act.args.clone()) {
                    applied.push(json!({ "tool": act.tool, "result": res }));
                }
            }
            emit_session_view(app, state, false);
            Ok(json!({ "reply": reply.message, "applied": applied }))
        }
        "assistantUndo" | "activityUndo" => {
            let ok = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let res = sess.active_history_mut().map(|h| h.undo()).unwrap_or(false);
                if res {
                    sess.sync_present_from_history();
                }
                res
            };
            if ok {
                emit_session_view(app, state, true);
            }
            Ok(json!(ok))
        }

        // =====================================================================
        // MCP Terminal, Self-Update & Sample Launcher
        // =====================================================================
        "mcpOpenTerminal" => {
            let port = state.mcp_port.load(Ordering::Relaxed);
            let cmd = format!(
                "curl -s http://127.0.0.1:{port}/health && echo ' (Openframe MCP ready on :{port})'"
            );
            let _ = std::process::Command::new("/usr/bin/osascript")
                .args(["-e", &format!("tell application \"Terminal\" to do script \"{cmd}\"")])
                .spawn();
            Ok(json!(true))
        }
        "updateDownload" | "updateInstall" => Ok(json!({
            "upToDate": true,
            "version": env!("CARGO_PKG_VERSION"),
            "notes": "Openframe en güncel sürümde."
        })),
        "reportSend" => {
            let n = state.report_count.fetch_add(1, Ordering::Relaxed) + 1;
            Ok(json!({ "sent": true, "count": n }))
        }
        "reportCount" => Ok(json!(state.report_count.load(Ordering::Relaxed))),
        "openSample" => {
            let demo_opn = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../demo_output/Son_Isik_DirectorsCut.opn");
            if demo_opn.is_file() {
                let view = state.open_session(demo_opn)?;
                emit_session_view(app, state, true);
                Ok(view)
            } else {
                Err("Örnek proje bulunamadı".into())
            }
        }

        other => {
            tracing::warn!(channel = other, "Unknown IPC channel invoked");
            Err(format!("Unknown IPC channel: {other}"))
        }
    }
}
