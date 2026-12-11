use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde_json::{json, Value};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use openframe_ai::{
    detect_audio_beats, detect_fillers, detect_retakes, is_valid_key_name, list_providers_view,
    models_for_provider, plan_assistant_turn, test_provider, TranscriptWord,
};
use openframe_core::{
    caption_looks, detect_hardware_encoder, detect_scenes, extract_peaks, extract_thumbnail,
    generate_proxy, list_avfoundation_devices, list_recipes, load_sounds_view, load_styles_catalog,
    probe_media,
};
use openframe_cut::{
    add_marker, add_media, add_track, clear_markers, close_all_gaps, color_sequence,
    compose_captions, crossfade, delete_sequence, edit_caption, estimate_audio_delay_s,
    export_srt, export_vtt, find_missing_media, freeze_frame, generate_cinema_lut_cube, import_srt,
    link_clips, make_compound, move_clip, nest_sequence, new_sequence, open_gap, open_sequence,
    paste_attributes, paste_clips, razor, remove_clip, remove_media, remove_piece, remove_track,
    rename_sequence, render_caption_overlay_png, reverse_clips, ripple_delete, roll_clip,
    run_project_export, set_clip_fades, set_clip_gain, set_clip_grade, set_clip_speed,
    set_clip_transform, set_clips_muted, set_ducking, set_guides, set_marker, set_project_lut,
    set_shape, set_track, set_track_fx, set_track_gain, set_transition, set_volume, slip_clip,
    stretch_clip, trim_clip, trim_piece, unlink_clip, CaptionCue, CaptionWord, ColorGrade,
    DuckingConfig, ExportRequest, TrackFx,
};
use openframe_mcp::{
    build_diagnostic_report, install_claude_desktop_config, load_mcp_config, mcp_state_view,
    new_token, save_mcp_config,
};
use openframe_project::{
    add_user_font, forget_recent, is_share_path, list_user_fonts, load_recent, load_settings,
    remove_user_font, save_opn, save_settings, BrandKit, Clip, Guides, MediaInfo, SettingsPatch,
    Transform,
};

use crate::state::AppState;
use crate::windows::{
    close_mirror_window, close_secondary_window, emit_app_event, emit_view_update,
    open_mirror_window, open_recbar_window, open_start_window,
};

pub(crate) fn arg_str(args: &[Value], idx: usize) -> Result<String, String> {
    args.get(idx)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("Missing string argument at index {idx}"))
}

pub(crate) fn arg_opt_str(args: &[Value], idx: usize) -> Option<String> {
    args.get(idx).and_then(|v| v.as_str()).map(str::to_string)
}

fn arg_f64(args: &[Value], idx: usize) -> Result<f64, String> {
    args.get(idx)
        .and_then(|v| v.as_f64())
        .ok_or_else(|| format!("Missing numeric argument at index {idx}"))
}

fn arg_u64(args: &[Value], idx: usize) -> Result<u64, String> {
    args.get(idx)
        .and_then(|v| v.as_u64())
        .ok_or_else(|| format!("Missing integer argument at index {idx}"))
}

pub(crate) fn emit_session_view(app: &AppHandle, state: &AppState, whole: bool) {
    let view = state.build_view_json();
    emit_view_update(app, &view, whole);
}

#[tauri::command]
pub async fn openframe_invoke(
    app: AppHandle,
    state: State<'_, AppState>,
    channel: String,
    args: Vec<Value>,
) -> Result<Value, String> {
    dispatch_ipc(&app, &state, &channel, &args).await
}

pub async fn dispatch_ipc(
    app: &AppHandle,
    state: &AppState,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    match channel {
        // ---------------------------------------------------------------------
        // Settings, Catalogs, Fonts, Libraries, Keyring, System Info
        // ---------------------------------------------------------------------
        "settingsGet" => {
            let s = load_settings(&state.settings_file());
            serde_json::to_value(s).map_err(|e| e.to_string())
        }
        "settingsSet" => {
            let patch_val = args.first().cloned().unwrap_or(json!({}));
            let patch: SettingsPatch =
                serde_json::from_value(patch_val).map_err(|e| e.to_string())?;
            let updated = save_settings(&state.settings_file(), patch).map_err(|e| e.to_string())?;
            serde_json::to_value(updated).map_err(|e| e.to_string())
        }
        "providers" => {
            let list = list_providers_view(state.tools.config_dir.as_deref());
            Ok(Value::Array(list))
        }
        "models" => {
            let id = arg_str(args, 0)?;
            let models = models_for_provider(state.tools.config_dir.as_deref(), &id);
            Ok(json!(models))
        }
        "hasKey" => {
            let name = arg_str(args, 0)?;
            if !is_valid_key_name(&name) {
                return Err(format!("Unknown key name: {name}"));
            }
            Ok(json!(state.key_store.get(&name).ok().flatten().is_some()))
        }
        "setKey" => {
            let name = arg_str(args, 0)?;
            let val = arg_str(args, 1)?;
            state
                .key_store
                .set(&name, &val)
                .map_err(|e| e.to_string())?;
            Ok(json!(true))
        }
        "deleteKey" => {
            let name = arg_str(args, 0)?;
            let deleted = state.key_store.delete(&name).map_err(|e| e.to_string())?;
            Ok(json!(deleted))
        }
        "styles" => {
            let list = load_styles_catalog(state.tools.styles_dir.as_deref());
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        "captionLooks" => Ok(Value::Array(caption_looks())),
        "sounds" => Ok(load_sounds_view(state.tools.sounds_dir.as_deref())),
        "fontsList" => {
            let list = list_user_fonts(&state.fonts_dir());
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        "fontsAddFile" => {
            let src = arg_str(args, 0)?;
            let info = add_user_font(&state.fonts_dir(), Path::new(&src))
                .map_err(|e| e.to_string())?;
            serde_json::to_value(info).map_err(|e| e.to_string())
        }
        "fontsAdd" => {
            let picked = app
                .dialog()
                .file()
                .add_filter("Fonts", &["ttf", "otf", "woff", "woff2"])
                .blocking_pick_file();
            if let Some(fp) = picked {
                let path = fp.into_path().map_err(|e| e.to_string())?;
                let info = add_user_font(&state.fonts_dir(), &path).map_err(|e| e.to_string())?;
                return serde_json::to_value(info).map_err(|e| e.to_string());
            }
            Ok(Value::Null)
        }
        "fontsRemove" => {
            let id = arg_str(args, 0)?;
            let removed = remove_user_font(&state.fonts_dir(), &id).map_err(|e| e.to_string())?;
            Ok(json!(removed))
        }
        "titlePresets" => serde_json::to_value(state.title_presets().list()).map_err(|e| e.to_string()),
        "saveTitlePreset" => {
            let name = arg_str(args, 0)?;
            let val = args.get(1).cloned().unwrap_or(json!({}));
            let entry = state.title_presets().save(&name, val).map_err(|e| e.to_string())?;
            serde_json::to_value(entry).map_err(|e| e.to_string())
        }
        "renameTitlePreset" => {
            let id = arg_str(args, 0)?;
            let name = arg_str(args, 1)?;
            let entry = state.title_presets().rename(&id, &name).map_err(|e| e.to_string())?;
            serde_json::to_value(entry).map_err(|e| e.to_string())
        }
        "removeTitlePreset" => {
            let id = arg_str(args, 0)?;
            Ok(json!(state.title_presets().remove(&id).map_err(|e| e.to_string())?))
        }
        "effectPresets" => serde_json::to_value(state.effect_presets().list()).map_err(|e| e.to_string()),
        "saveEffectPreset" => {
            let name = arg_str(args, 0)?;
            let val = args.get(1).cloned().unwrap_or(json!({}));
            let entry = state.effect_presets().save(&name, val).map_err(|e| e.to_string())?;
            serde_json::to_value(entry).map_err(|e| e.to_string())
        }
        "renameEffectPreset" => {
            let id = arg_str(args, 0)?;
            let name = arg_str(args, 1)?;
            let entry = state.effect_presets().rename(&id, &name).map_err(|e| e.to_string())?;
            serde_json::to_value(entry).map_err(|e| e.to_string())
        }
        "removeEffectPreset" => {
            let id = arg_str(args, 0)?;
            Ok(json!(state.effect_presets().remove(&id).map_err(|e| e.to_string())?))
        }
        "brandKits" => serde_json::to_value(state.brand_kits().list()).map_err(|e| e.to_string()),
        "saveBrandKit" => {
            let name = arg_str(args, 0)?;
            let val = args.get(1).cloned().unwrap_or(json!({}));
            let kit: BrandKit = serde_json::from_value(val).map_err(|e| e.to_string())?;
            let entry = state.brand_kits().save(&name, kit).map_err(|e| e.to_string())?;
            serde_json::to_value(entry).map_err(|e| e.to_string())
        }
        "removeBrandKit" => {
            let id = arg_str(args, 0)?;
            Ok(json!(state.brand_kits().remove(&id).map_err(|e| e.to_string())?))
        }
        "recentProjects" => {
            let list = load_recent(&state.recent_file());
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        "forgetRecent" => {
            let file = arg_str(args, 0)?;
            let list = forget_recent(&state.recent_file(), &file).map_err(|e| e.to_string())?;
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        "recent" => {
            let list = load_recent(&state.recent_file());
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        "hardwareEncoder" => {
            let info = detect_hardware_encoder(&state.tools).await;
            serde_json::to_value(info).map_err(|e| e.to_string())
        }
        "mcpState" => {
            let mut cfg = load_mcp_config(&state.mcp_file());
            if state.mcp_running.load(Ordering::Relaxed) {
                cfg.actual_port = Some(state.mcp_port.load(Ordering::Relaxed));
            }
            let mut view = mcp_state_view(&cfg);
            if let Some(obj) = view.as_object_mut() {
                obj.insert("running".into(), json!(state.mcp_running.load(Ordering::Relaxed)));
            }
            Ok(view)
        }
        "mcpSet" => {
            let enabled = args.first().and_then(|v| v.as_bool()).unwrap_or(true);
            let mut cfg = load_mcp_config(&state.mcp_file());
            cfg.enabled = enabled;
            save_mcp_config(&state.mcp_file(), &cfg).map_err(|e| e.to_string())?;
            Ok(mcp_state_view(&cfg))
        }
        "mcpRenewToken" => {
            let mut cfg = load_mcp_config(&state.mcp_file());
            cfg.token = new_token();
            save_mcp_config(&state.mcp_file(), &cfg).map_err(|e| e.to_string())?;
            Ok(mcp_state_view(&cfg))
        }
        "cacheState" => {
            let s = load_settings(&state.settings_file());
            Ok(json!({ "used": 0, "limitGB": s.cache_gb }))
        }
        "updateState" => Ok(json!({ "status": "idle", "version": env!("CARGO_PKG_VERSION") })),
        "sampleAvailable" => Ok(json!(false)),
        "transcribeUsage" => Ok(json!({ "sentS": 0, "usd": 0 })),
        "visualState" => Ok(json!({ "ready": false, "downloading": false, "indexed": 0 })),
        "displays" => {
            let monitors = app.available_monitors().unwrap_or_default();
            let list: Vec<Value> = monitors
                .into_iter()
                .enumerate()
                .map(|(i, m)| {
                    let size = m.size();
                    json!({
                        "id": i,
                        "label": m.name().cloned().unwrap_or_else(|| format!("Display {}", i + 1)),
                        "width": size.width,
                        "height": size.height,
                    })
                })
                .collect();
            Ok(Value::Array(list))
        }

        // ---------------------------------------------------------------------
        // Windows & Dialogs
        // ---------------------------------------------------------------------
        "showStart" => {
            let has_proj = state.session.lock().unwrap().is_some();
            let lang = load_settings(&state.settings_file()).lang;
            let lang_eff = if lang == "tr" { "tr" } else { "en" };
            open_start_window(app, has_proj, lang_eff)?;
            Ok(json!(true))
        }
        "closeStart" => {
            close_secondary_window(app, "start");
            emit_app_event(app, &json!({ "type": "startClosed" }));
            Ok(json!(true))
        }
        "startChoose" => {
            let choice = args.first().cloned().unwrap_or(Value::Null);
            close_secondary_window(app, "start");
            emit_app_event(app, &json!({ "type": "startChosen", "choice": choice }));
            Ok(json!(true))
        }
        "openMirror" => {
            open_mirror_window(app)?;
            Ok(json!(true))
        }
        "closeMirror" => {
            close_mirror_window(app);
            Ok(json!(true))
        }
        "mirrorClock" => {
            if let Some(clock) = args.first() {
                emit_app_event(app, &json!({ "type": "mirrorClock", "clock": clock }));
            }
            Ok(json!(true))
        }
        "recorderBar" | "openRecbar" => {
            let lang = load_settings(&state.settings_file()).lang;
            let lang_eff = if lang == "tr" { "tr" } else { "en" };
            open_recbar_window(app, lang_eff)?;
            Ok(json!(true))
        }
        "chooseFiles" => {
            let picked = app
                .dialog()
                .file()
                .add_filter(
                    "Media",
                    &["mp4", "mov", "mkv", "webm", "mp3", "wav", "m4a", "png", "jpg", "jpeg"],
                )
                .blocking_pick_files();
            let paths: Vec<String> = picked
                .unwrap_or_default()
                .into_iter()
                .filter_map(|f| f.into_path().ok())
                .map(|p| {
                    state.media_access.allow_file(&p);
                    p.to_string_lossy().into_owned()
                })
                .collect();
            Ok(json!(paths))
        }
        "chooseImages" => {
            let picked = app
                .dialog()
                .file()
                .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                .blocking_pick_files();
            let paths: Vec<String> = picked
                .unwrap_or_default()
                .into_iter()
                .filter_map(|f| f.into_path().ok())
                .map(|p| {
                    state.media_access.allow_file(&p);
                    p.to_string_lossy().into_owned()
                })
                .collect();
            Ok(json!(paths))
        }
        "chooseOpen" => {
            let picked = app
                .dialog()
                .file()
                .add_filter("Openframe Project", &["opn"])
                .blocking_pick_file();
            if let Some(fp) = picked {
                let p = fp.into_path().map_err(|e| e.to_string())?;
                return Ok(json!(p.to_string_lossy()));
            }
            Ok(Value::Null)
        }
        "revealProject" | "revealExport" | "revealCollected" | "revealClip" | "revealSource" => {
            let target = arg_opt_str(args, 0).or_else(|| {
                state
                    .session
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|s| s.file.to_string_lossy().into_owned())
            });
            if let Some(path) = target {
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("open")
                        .args(["-R", &path])
                        .spawn();
                }
            }
            Ok(json!(true))
        }

        // ---------------------------------------------------------------------
        // Project Lifecycle
        // ---------------------------------------------------------------------
        "create" => {
            let path_opt = arg_opt_str(args, 0);
            let target = if let Some(p) = path_opt {
                PathBuf::from(p)
            } else {
                let picked = app
                    .dialog()
                    .file()
                    .add_filter("Openframe Project", &["opn"])
                    .set_file_name("Untitled.opn")
                    .blocking_save_file();
                let Some(fp) = picked else {
                    return Ok(Value::Null);
                };
                fp.into_path().map_err(|e| e.to_string())?
            };
            let lang = load_settings(&state.settings_file()).lang;
            let lang_eff = if lang == "tr" { "tr" } else { "en" };
            let view = state.create_session(target, lang_eff)?;
            emit_view_update(app, &view, true);
            Ok(view)
        }
        "open" => {
            let path_opt = arg_opt_str(args, 0);
            let target = if let Some(p) = path_opt {
                PathBuf::from(p)
            } else {
                let picked = app
                    .dialog()
                    .file()
                    .add_filter("Openframe Project", &["opn"])
                    .blocking_pick_file();
                let Some(fp) = picked else {
                    return Ok(Value::Null);
                };
                fp.into_path().map_err(|e| e.to_string())?
            };
            let view = state.open_session(target)?;
            emit_view_update(app, &view, true);
            Ok(view)
        }
        "openDemo" => {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
            let zp = root.join("demo_output/zeropoint/Sifir_Noktasi_Showcase.opn");
            let dc = root.join("demo_output/Son_Isik_DirectorsCut.opn");
            let short_film = root.join("demo_output/Son_Isik_ShortFilm.opn");
            let cinema_opn = root.join("demo_output/Openframe_Cinema.opn");
            let showcase_opn = root.join("demo_output/Openframe_Showcase.opn");
            let target = if zp.is_file() {
                zp
            } else if dc.is_file() {
                dc
            } else if short_film.is_file() {
                short_film
            } else if cinema_opn.is_file() {
                cinema_opn
            } else if showcase_opn.is_file() {
                showcase_opn
            } else {
                return Err("Örnek proje henüz oluşturulmamış (demo_output/)".into());
            };
            let view = state.open_session(target)?;
            emit_view_update(app, &view, true);
            Ok(view)
        }
        "chooseExportPath" => {
            let default_name = arg_opt_str(args, 0).unwrap_or_else(|| "export.mp4".into());
            let picked = app
                .dialog()
                .file()
                .add_filter("MP4 Video", &["mp4"])
                .set_file_name(&default_name)
                .blocking_save_file();
            if let Some(fp) = picked {
                let p = fp.into_path().map_err(|e| e.to_string())?;
                return Ok(json!(p.to_string_lossy()));
            }
            Ok(Value::Null)
        }
        "export" => {
            let req_val = args.first().cloned().unwrap_or(json!({}));
            let req: ExportRequest =
                serde_json::from_value(req_val).map_err(|e| format!("Invalid export request: {e}"))?;
            let project = {
                let guard = state.session.lock().unwrap();
                let sess = guard
                    .as_ref()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.open_sequence()
                    .ok_or_else(|| "No active sequence".to_string())?
                    .project
                    .clone()
            };
            let (out_path, used_hw) = run_project_export(&state.tools, &project, &req).await?;
            state.media_access.allow_file(&out_path);
            let bytes = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
            Ok(json!({
                "path": out_path.to_string_lossy(),
                "bytes": bytes,
                "hardware": used_hw,
            }))
        }
        "openInPlayer" => {
            let target = arg_str(args, 0)?;
            if is_share_path(&target) {
                return Err("Network share paths are not permitted".into());
            }
            #[cfg(target_os = "macos")]
            {
                std::process::Command::new("open")
                    .arg(&target)
                    .spawn()
                    .map_err(|e| e.to_string())?;
            }
            Ok(json!(true))
        }
        "placeClip" => {
            let track = arg_str(args, 0)?;
            let asset = arg_str(args, 1)?;
            let at_s = arg_f64(args, 2)?;
            let in_s = arg_f64(args, 3)?;
            let out_s = arg_f64(args, 4)?;
            let label = arg_opt_str(args, 5);
            if is_share_path(&asset) {
                return Err("Network share paths are not permitted".into());
            }
            state.media_access.allow_file(&asset);
            let clip_id = format!("clip_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
            let clip = Clip {
                id: clip_id.clone(),
                track,
                asset,
                at_s: at_s.max(0.0),
                in_s: in_s.max(0.0),
                out_s: out_s.max(in_s + 0.05),
                label,
                off: None,
                muted: None,
                gain_db: None,
                speed: Some(1.0),
                transform: None,
                image: None,
                grade: None,
                title_out: None,
                reversed: None,
                extra: serde_json::Map::new(),
            };
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Place Clip", |proj| {
                    proj.clips.push(clip.clone());
                    Ok(())
                })?;
            }
            emit_session_view(app, state, false);
            serde_json::to_value(clip).map_err(|e| e.to_string())
        }
        "save" => {
            let mut guard = state.session.lock().unwrap();
            let sess = guard
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?;
            save_opn(&sess.file, &sess.opn, Some(&sess.cache_dir))
                .map_err(|e| e.to_string())?;
            sess.save_state = "saved".to_string();
            drop(guard);
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "saveAs" | "saveAsSuggest" => {
            let path_opt = arg_opt_str(args, 0);
            let target = if let Some(p) = path_opt {
                PathBuf::from(p)
            } else {
                let picked = app
                    .dialog()
                    .file()
                    .add_filter("Openframe Project", &["opn"])
                    .blocking_save_file();
                let Some(fp) = picked else {
                    return Ok(Value::Null);
                };
                fp.into_path().map_err(|e| e.to_string())?
            };
            let mut guard = state.session.lock().unwrap();
            let sess = guard
                .as_mut()
                .ok_or_else(|| "No project open".to_string())?;
            sess.file = target;
            save_opn(&sess.file, &sess.opn, Some(&sess.cache_dir))
                .map_err(|e| e.to_string())?;
            sess.save_state = "saved".to_string();
            drop(guard);
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "closeProject" => {
            *state.session.lock().unwrap() = None;
            state.view_sender.lock().unwrap().reset();
            emit_app_event(app, &json!({ "type": "home" }));
            Ok(json!(true))
        }
        "undo" => {
            let changed = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                let ok = sess.active_history_mut().map(|h| h.undo()).unwrap_or(false);
                if ok {
                    sess.sync_present_from_history();
                }
                ok
            };
            if changed {
                emit_session_view(app, state, false);
            }
            Ok(json!(changed))
        }
        "redo" => {
            let changed = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                let ok = sess.active_history_mut().map(|h| h.redo()).unwrap_or(false);
                if ok {
                    sess.sync_present_from_history();
                }
                ok
            };
            if changed {
                emit_session_view(app, state, false);
            }
            Ok(json!(changed))
        }
        "goToStep" => {
            let idx = arg_u64(args, 0)? as usize;
            let changed = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                let ok = sess
                    .active_history_mut()
                    .map(|h| h.go_to_step(idx))
                    .unwrap_or(false);
                if ok {
                    sess.sync_present_from_history();
                }
                ok
            };
            if changed {
                emit_session_view(app, state, false);
            }
            Ok(json!(changed))
        }
        "versions" => {
            let guard = state.session.lock().unwrap();
            let sess = guard
                .as_ref()
                .ok_or_else(|| "No project open".to_string())?;
            let list = sess
                .active_history()
                .map(|h| h.list_versions())
                .unwrap_or_default();
            serde_json::to_value(list).map_err(|e| e.to_string())
        }
        "restoreVersion" => {
            let id = arg_str(args, 0)?;
            let changed = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                let ok = sess
                    .active_history_mut()
                    .map(|h| h.restore_version(&id))
                    .unwrap_or(false);
                if ok {
                    sess.sync_present_from_history();
                }
                ok
            };
            if changed {
                emit_session_view(app, state, false);
            }
            Ok(json!(changed))
        }

        // ---------------------------------------------------------------------
        // Media Probing, Thumbnails & Peaks
        // ---------------------------------------------------------------------
        "probeBin" => {
            let path = arg_str(args, 0)?;
            if is_share_path(&path) {
                return Err("Network share paths are not permitted".into());
            }
            let res = probe_media(&state.tools, Path::new(&path))
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        "thumbnail" => {
            let path = arg_str(args, 0)?;
            if is_share_path(&path) {
                return Ok(Value::Null);
            }
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            match extract_thumbnail(&state.tools, Path::new(&path), at_s, &state.thumbs_dir()).await
            {
                Ok(out) => {
                    state.media_access.allow_file(&out);
                    Ok(json!(out.to_string_lossy()))
                }
                Err(_) => Ok(Value::Null),
            }
        }
        "peaks" => {
            let path = arg_str(args, 0)?;
            if is_share_path(&path) {
                return Ok(Value::Null);
            }
            let buckets = args.get(1).and_then(|v| v.as_u64()).unwrap_or(512) as usize;
            match extract_peaks(&state.tools, Path::new(&path), buckets).await {
                Ok(p) => Ok(json!(p)),
                Err(_) => Ok(Value::Null),
            }
        }

        // ---------------------------------------------------------------------
        // Core Timeline & Sequence Editing
        // ---------------------------------------------------------------------
        "addMedia" | "dropMedia" | "dropFiles" => {
            let path = arg_str(args, 0)?;
            if is_share_path(&path) {
                return Err("Network share paths are not permitted".into());
            }
            let place = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            state.media_access.allow_file(&path);
            let probed = probe_media(&state.tools, Path::new(&path)).await.ok();
            let info = probed
                .map(|p| MediaInfo {
                    duration_s: p.duration_s,
                    has_video: p.has_video,
                    has_audio: p.has_audio,
                    width: p.width,
                    height: p.height,
                    fps: p.fps,
                    extra: serde_json::Map::new(),
                })
                .unwrap_or_default();

            let src = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Add Media", |proj| Ok(add_media(proj, &path, info, place)))?
            };
            emit_session_view(app, state, false);
            serde_json::to_value(src).map_err(|e| e.to_string())
        }
        "removeMedia" => {
            let id_or_path = arg_str(args, 0)?;
            let removed = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Remove Media", |proj| Ok(remove_media(proj, &id_or_path)))?
            };
            emit_session_view(app, state, false);
            Ok(json!(removed))
        }
        "razor" => {
            let at_s = arg_f64(args, 0)?;
            let clip_id = arg_opt_str(args, 1);
            let ids = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Razor", |proj| {
                    razor(proj, clip_id.as_deref(), at_s).map_err(|e| e.to_string())
                })?
            };
            emit_session_view(app, state, false);
            Ok(json!(ids))
        }
        "trimClip" => {
            let clip_id = arg_str(args, 0)?;
            let in_s = arg_f64(args, 1)?;
            let out_s = arg_f64(args, 2)?;
            let at_s = args.get(3).and_then(|v| v.as_f64());
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Trim Clip", |proj| {
                    trim_clip(proj, &clip_id, in_s, out_s, at_s).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "trimPiece" => {
            let source_id = arg_str(args, 0)?;
            let start_s = arg_f64(args, 1)?;
            let end_s = arg_f64(args, 2)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Trim Piece", |proj| {
                    trim_piece(proj, &source_id, start_s, end_s).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "moveClip" => {
            let clip_id = arg_str(args, 0)?;
            let at_s = arg_f64(args, 1)?;
            let track = arg_opt_str(args, 2);
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Move Clip", |proj| {
                    move_clip(proj, &clip_id, at_s, track.as_deref()).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "removeClip" => {
            let clip_id = arg_str(args, 0)?;
            let ok = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Remove Clip", |proj| Ok(remove_clip(proj, &clip_id)))?
            };
            emit_session_view(app, state, false);
            Ok(json!(ok))
        }
        "removePiece" => {
            let source_id = arg_str(args, 0)?;
            let start_s = arg_f64(args, 1)?;
            let end_s = arg_f64(args, 2)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Remove Piece", |proj| {
                    remove_piece(proj, &source_id, start_s, end_s).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "closeAllGaps" => {
            let track = arg_opt_str(args, 0);
            let moved = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Close All Gaps", |proj| {
                    Ok(close_all_gaps(proj, track.as_deref()))
                })?
            };
            emit_session_view(app, state, false);
            Ok(json!(moved))
        }
        "addMarker" => {
            let at_s = arg_f64(args, 0)?;
            let label = arg_opt_str(args, 1);
            let color = arg_opt_str(args, 2);
            let marker = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Add Marker", |proj| Ok(add_marker(proj, at_s, label, color)))?
            };
            emit_session_view(app, state, false);
            serde_json::to_value(marker).map_err(|e| e.to_string())
        }
        "setMarker" => {
            let id = arg_str(args, 0)?;
            let at_s = args.get(1).and_then(|v| v.as_f64());
            let label = arg_opt_str(args, 2);
            let color = arg_opt_str(args, 3);
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Edit Marker", |proj| {
                    set_marker(proj, &id, at_s, label, color).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "clearMarkers" => {
            let id = arg_opt_str(args, 0);
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Clear Markers", |proj| {
                    clear_markers(proj, id.as_deref());
                    Ok(())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setTrack" => {
            let track = arg_str(args, 0)?;
            let patch = args.get(1).cloned().unwrap_or(json!({}));
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Track State", |proj| {
                    set_track(
                        proj,
                        &track,
                        patch.get("hidden").and_then(|v| v.as_bool()),
                        patch.get("muted").and_then(|v| v.as_bool()),
                        patch.get("solo").and_then(|v| v.as_bool()),
                        patch.get("locked").and_then(|v| v.as_bool()),
                    );
                    Ok(())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "addTrack" => {
            let kind = arg_str(args, 0)?;
            let track_id = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Add Track", |proj| {
                    add_track(proj, &kind).map_err(|e| e.to_string())
                })?
            };
            emit_session_view(app, state, false);
            Ok(json!(track_id))
        }
        "removeTrack" => {
            let track = arg_str(args, 0)?;
            let removed = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Remove Track", |proj| Ok(remove_track(proj, &track)))?
            };
            emit_session_view(app, state, false);
            Ok(json!(removed))
        }
        "setVolume" => {
            let track = arg_str(args, 0)?;
            let points = args.get(1).cloned().unwrap_or(json!([]));
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Volume", |proj| {
                    set_volume(proj, &track, points).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setTrackGain" => {
            let track = arg_str(args, 0)?;
            let db = arg_f64(args, 1)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Track Gain", |proj| {
                    set_track_gain(proj, &track, db).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipGain" => {
            let clip_id = arg_str(args, 0)?;
            let db = arg_f64(args, 1)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Clip Gain", |proj| {
                    set_clip_gain(proj, &clip_id, db).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipsMuted" => {
            let ids: Vec<String> = args
                .first()
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let muted = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Mute Clips", |proj| {
                    set_clips_muted(proj, &ids, muted);
                    Ok(())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipTransform" => {
            let clip_id = arg_str(args, 0)?;
            let tr: Transform = serde_json::from_value(args.get(1).cloned().unwrap_or(json!({})))
                .map_err(|e| e.to_string())?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Clip Transform", |proj| {
                    set_clip_transform(proj, &clip_id, tr).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipFades" => {
            let clip_id = arg_str(args, 0)?;
            let fade_in = args.get(1).and_then(|v| v.as_f64());
            let fade_out = args.get(2).and_then(|v| v.as_f64());
            let anim = args.get(3).and_then(|v| v.as_str()).map(str::to_string);
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Clip Animation", |proj| {
                    set_clip_fades(proj, &clip_id, fade_in, fade_out, anim.as_deref())
                        .map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setClipSpeed" => {
            let clip_id = arg_str(args, 0)?;
            let speed = arg_f64(args, 1)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Clip Speed", |proj| {
                    set_clip_speed(proj, &clip_id, speed).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setShape" => {
            let width = arg_u64(args, 0)? as u32;
            let height = arg_u64(args, 1)? as u32;
            let fps = args.get(2).and_then(|v| v.as_f64());
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Format", |proj| {
                    set_shape(proj, width, height, fps).map_err(|e| e.to_string())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setGuides" => {
            let guides: Guides = serde_json::from_value(args.first().cloned().unwrap_or(json!({})))
                .map_err(|e| e.to_string())?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Guides", |proj| {
                    set_guides(proj, guides);
                    Ok(())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "newSequence" => {
            let name = arg_opt_str(args, 0).unwrap_or_else(|| "Sequence".into());
            let seq = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                let seq = new_sequence(&mut sess.opn, &name);
                sess.histories.insert(
                    seq.id.clone(),
                    openframe_project::History::new(seq.project.clone(), "New Sequence"),
                );
                sess.save_state = "dirty".to_string();
                seq
            };
            emit_session_view(app, state, true);
            serde_json::to_value(seq).map_err(|e| e.to_string())
        }
        "openSequence" => {
            let id = arg_str(args, 0)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                open_sequence(&mut sess.opn, &id).map_err(|e| e.to_string())?;
            }
            emit_session_view(app, state, true);
            Ok(json!(true))
        }
        "renameSequence" => {
            let id = arg_str(args, 0)?;
            let name = arg_str(args, 1)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                rename_sequence(&mut sess.opn, &id, &name).map_err(|e| e.to_string())?;
                sess.save_state = "dirty".to_string();
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "colorSequence" => {
            let id = arg_str(args, 0)?;
            let color = arg_str(args, 1)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                color_sequence(&mut sess.opn, &id, &color).map_err(|e| e.to_string())?;
                sess.save_state = "dirty".to_string();
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "deleteSequence" => {
            let id = arg_str(args, 0)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard
                    .as_mut()
                    .ok_or_else(|| "No project open".to_string())?;
                delete_sequence(&mut sess.opn, &id).map_err(|e| e.to_string())?;
                sess.histories.remove(&id);
                sess.save_state = "dirty".to_string();
            }
            emit_session_view(app, state, true);
            Ok(json!(true))
        }

        // --- Extended Cut Ops, Proxy, Scene Split & Job Queue ---
        "rippleDelete" => {
            let clip_id = arg_str(args, 0)?;
            let shifted = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Ripple Delete", |proj| ripple_delete(proj, &clip_id).map_err(|e| e.to_string()))?
            };
            emit_session_view(app, state, false);
            Ok(json!({ "shifted": shifted }))
        }
        "openGap" => {
            let track = arg_opt_str(args, 0);
            let at_s = arg_f64(args, 1)?;
            let gap_s = arg_f64(args, 2)?;
            let shifted = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Open Gap", |proj| open_gap(proj, track.as_deref(), at_s, gap_s).map_err(|e| e.to_string()))?
            };
            emit_session_view(app, state, false);
            Ok(json!({ "shifted": shifted }))
        }
        "rollClips" => {
            let clip_id = arg_str(args, 0)?;
            let delta_s = arg_f64(args, 1)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Roll Edit", |proj| roll_clip(proj, &clip_id, delta_s).map_err(|e| e.to_string()))?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "slipClip" => {
            let clip_id = arg_str(args, 0)?;
            let delta_s = arg_f64(args, 1)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Slip Clip", |proj| slip_clip(proj, &clip_id, delta_s).map_err(|e| e.to_string()))?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "stretchClip" => {
            let clip_id = arg_str(args, 0)?;
            let dur_s = arg_f64(args, 1)?;
            let spd = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Stretch Clip", |proj| stretch_clip(proj, &clip_id, dur_s).map_err(|e| e.to_string()))?
            };
            emit_session_view(app, state, false);
            Ok(json!({ "speed": spd }))
        }
        "reverseClips" => {
            let ids: Vec<String> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).map_err(|e| e.to_string())?;
            let reversed = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            let n = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Reverse Clips", |proj| Ok(reverse_clips(proj, &ids, reversed)))?
            };
            emit_session_view(app, state, false);
            Ok(json!({ "updated": n }))
        }
        "freezeFrame" => {
            let clip_id = arg_str(args, 0)?;
            let at_s = arg_f64(args, 1)?;
            let hold_s = args.get(2).and_then(|v| v.as_f64()).unwrap_or(2.0);
            let new_id = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Freeze Frame", |proj| freeze_frame(proj, &clip_id, at_s, hold_s).map_err(|e| e.to_string()))?
            };
            emit_session_view(app, state, false);
            Ok(json!({ "id": new_id }))
        }
        "setTransition" => {
            let clip_id = arg_str(args, 0)?;
            let kind = arg_str(args, 1)?;
            let dur = args.get(2).and_then(|v| v.as_f64()).unwrap_or(0.6);
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Transition", |proj| set_transition(proj, &clip_id, &kind, dur).map_err(|e| e.to_string()))?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "crossfade" => {
            let a_id = arg_str(args, 0)?;
            let b_id = arg_str(args, 1)?;
            let overlap = args.get(2).and_then(|v| v.as_f64()).unwrap_or(0.6);
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Crossfade", |proj| crossfade(proj, &a_id, &b_id, overlap).map_err(|e| e.to_string()))?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "linkClips" => {
            let ids: Vec<String> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).map_err(|e| e.to_string())?;
            let gid = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Link Clips", |proj| link_clips(proj, &ids).map_err(|e| e.to_string()))?
            };
            emit_session_view(app, state, false);
            Ok(json!({ "groupId": gid }))
        }
        "unlinkClip" => {
            let clip_id = arg_str(args, 0)?;
            let ok = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Unlink Clip", |proj| unlink_clip(proj, &clip_id).map_err(|e| e.to_string()))?
            };
            emit_session_view(app, state, false);
            Ok(json!(ok))
        }
        "pasteClips" => {
            let ids: Vec<String> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).map_err(|e| e.to_string())?;
            let at_s = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let new_ids = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Paste Clips", |proj| paste_clips(proj, &ids, at_s).map_err(|e| e.to_string()))?
            };
            emit_session_view(app, state, false);
            Ok(json!({ "ids": new_ids }))
        }
        "pasteAttributes" => {
            let from_id = arg_str(args, 0)?;
            let to_ids: Vec<String> = serde_json::from_value(args.get(1).cloned().unwrap_or(json!([]))).map_err(|e| e.to_string())?;
            let n = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Paste Attributes", |proj| paste_attributes(proj, &from_id, &to_ids).map_err(|e| e.to_string()))?
            };
            emit_session_view(app, state, false);
            Ok(json!({ "updated": n }))
        }
        "nestSequence" | "makeCompound" => {
            let name = arg_opt_str(args, 0).unwrap_or_else(|| "Compound".into());
            let ids: Vec<String> = serde_json::from_value(args.get(1).cloned().unwrap_or(json!([]))).map_err(|e| e.to_string())?;
            let (seq, clip_id) = {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let res = if channel == "makeCompound" {
                    make_compound(&mut sess.opn, &name, &ids)
                } else {
                    nest_sequence(&mut sess.opn, &name, &ids)
                }
                .map_err(|e| e.to_string())?;
                sess.histories.insert(res.0.id.clone(), openframe_project::History::new(res.0.project.clone(), "Nest"));
                sess.save_state = "dirty".into();
                res
            };
            emit_session_view(app, state, true);
            Ok(json!({ "sequenceId": seq.id, "clipId": clip_id }))
        }
        "splitScenes" => {
            let path = arg_str(args, 0)?;
            let thresh = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.35);
            let job = state.jobs.enqueue("sceneDetect", "Sahne kesimleri taranıyor");
            let cuts = detect_scenes(&state.tools, Path::new(&path), thresh).await;
            match cuts {
                Ok(times) => {
                    state.jobs.complete(&job.id, None);
                    Ok(json!({ "cuts": times }))
                }
                Err(e) => {
                    state.jobs.fail(&job.id, e.to_string());
                    Err(e.to_string())
                }
            }
        }
        "prepareCopies" => {
            let path = arg_str(args, 0)?;
            let proxy_dir = {
                let guard = state.session.lock().unwrap();
                guard
                    .as_ref()
                    .map(|s| s.cache_dir.join("proxies"))
                    .unwrap_or_else(|| state.app_data_dir.join("proxies"))
            };
            let job = state.jobs.enqueue("proxy", format!("720p proxy: {path}"));
            match generate_proxy(&state.tools, Path::new(&path), &proxy_dir).await {
                Ok(out) => {
                    let s = out.to_string_lossy().into_owned();
                    state.media_access.allow_file(&s);
                    state.jobs.complete(&job.id, Some(s.clone()));
                    Ok(json!({ "proxyPath": s }))
                }
                Err(e) => {
                    state.jobs.fail(&job.id, e.to_string());
                    Err(e.to_string())
                }
            }
        }
        "missingMedia" => {
            let guard = state.session.lock().unwrap();
            let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
            let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
            Ok(json!(find_missing_media(&seq.project)))
        }
        "jobs" => Ok(state.jobs.snapshot_json()),
        "cancelJob" => {
            let id = arg_str(args, 0)?;
            Ok(json!(state.jobs.cancel(&id)))
        }

        // --- Color Grading (.cube LUT), Audio DSP, Ducking, Sync & Recorder ---
        "setGrade" => {
            let clip_id = arg_str(args, 0)?;
            let grade: ColorGrade = serde_json::from_value(args.get(1).cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Color Grade", |proj| set_clip_grade(proj, &clip_id, Some(grade)).map_err(|e| e.to_string()))?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "useLut" | "removeLut" => {
            let lut_opt = if channel == "removeLut" { None } else { arg_opt_str(args, 0) };
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Project LUT", |proj| {
                    set_project_lut(proj, lut_opt.as_deref());
                    Ok(())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "gradeCube" => {
            let preset = arg_opt_str(args, 0).unwrap_or_else(|| "kodak-2383".into());
            let lut_dir = state.app_data_dir.join("luts");
            let lut_path = lut_dir.join(format!("{preset}.cube"));
            let lut = generate_cinema_lut_cube(&lut_path, &preset).map_err(|e| e.to_string())?;
            let path_str = lut_path.to_string_lossy().into_owned();
            // Optionally apply to active clip or project
            if let Some(clip_id) = arg_opt_str(args, 1) {
                let mut guard = state.session.lock().unwrap();
                if let Some(sess) = guard.as_mut() {
                    let _ = sess.apply_edit("Apply .cube LUT", |proj| {
                        let existing: ColorGrade = proj
                            .clips
                            .iter()
                            .find(|c| c.id == clip_id)
                            .and_then(|c| c.grade.as_ref())
                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                            .unwrap_or_default();
                        let next = ColorGrade { lut_path: Some(path_str.clone()), ..existing };
                        set_clip_grade(proj, &clip_id, Some(next)).map_err(|e| e.to_string())
                    });
                }
                drop(guard);
                emit_session_view(app, state, false);
            }
            Ok(json!({ "title": lut.title, "size": lut.size, "path": path_str }))
        }
        "setTrackFx" => {
            let track = arg_str(args, 0)?;
            let fx: TrackFx = serde_json::from_value(args.get(1).cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Track DSP FX", |proj| set_track_fx(proj, &track, fx).map_err(|e| e.to_string()))?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setDucking" | "resetDucking" => {
            let cfg = if channel == "resetDucking" {
                DuckingConfig::default()
            } else {
                serde_json::from_value(args.first().cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?
            };
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Audio Ducking", |proj| set_ducking(proj, cfg).map_err(|e| e.to_string()))?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "synchronize" => {
            let a = arg_str(args, 0)?;
            let b = arg_str(args, 1)?;
            let delay = estimate_audio_delay_s(&state.tools, Path::new(&a), Path::new(&b))
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!({ "delayS": delay }))
        }
        "recorderSources" => {
            let devs = list_avfoundation_devices(&state.tools)
                .await
                .map_err(|e| e.to_string())?;
            serde_json::to_value(devs).map_err(|e| e.to_string())
        }
        "recorderStart" => {
            let video_idx = arg_opt_str(args, 0).unwrap_or_else(|| "0".into());
            let audio_idx = arg_opt_str(args, 1);
            let out_path = arg_opt_str(args, 2)
                .map(PathBuf::from)
                .unwrap_or_else(|| state.app_data_dir.join("recordings").join("capture.mp4"));
            if let Some(p) = out_path.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            let started = state
                .recorder
                .start(&state.tools, &video_idx, audio_idx.as_deref(), out_path)?;
            Ok(json!({ "recording": true, "path": started.to_string_lossy() }))
        }
        "recorderStop" => {
            let out = state.recorder.stop().await?;
            if let Some(p) = &out {
                state.media_access.allow_file(p);
            }
            Ok(json!({ "recording": false, "path": out.map(|p| p.to_string_lossy().into_owned()) }))
        }

        // --- Captions, SRT/VTT & HyperFrames ---
        "captions" => {
            let guard = state.session.lock().unwrap();
            let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
            let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
            Ok(seq.project.extra.get("captions").cloned().unwrap_or_else(|| json!([])))
        }
        "editCaption" => {
            let cue_id = arg_str(args, 0)?;
            let text = arg_opt_str(args, 1);
            let start_s = args.get(2).and_then(|v| v.as_f64());
            let end_s = args.get(3).and_then(|v| v.as_f64());
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Edit Caption", |proj| {
                    let mut cues: Vec<CaptionCue> = proj
                        .extra
                        .get("captions")
                        .and_then(|v| serde_json::from_value(v.clone()).ok())
                        .unwrap_or_default();
                    edit_caption(&mut cues, &cue_id, text.as_deref(), start_s, end_s)
                        .map_err(|e| e.to_string())?;
                    proj.extra.insert("captions".into(), serde_json::to_value(cues).map_err(|e| e.to_string())?);
                    Ok(())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "setCaptionLook" => {
            let look = arg_str(args, 0)?;
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Caption Look", |proj| {
                    proj.extra.insert("captionLook".into(), json!(look));
                    Ok(())
                })?;
            }
            emit_session_view(app, state, false);
            Ok(json!(true))
        }
        "importCaptions" => {
            let raw = arg_str(args, 0)?;
            let cues = if raw.contains("-->") {
                import_srt(&raw)
            } else {
                let words = vec![CaptionWord { text: raw, start_s: 0.0, end_s: 3.5, emphasis: false, emoji: None }];
                compose_captions(&words, 6)
            };
            {
                let mut guard = state.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("Import Captions", |proj| {
                    proj.extra.insert("captions".into(), serde_json::to_value(&cues).map_err(|e| e.to_string())?);
                    Ok(())
                })?;
            }
            emit_session_view(app, state, false);
            serde_json::to_value(cues).map_err(|e| e.to_string())
        }
        "exportSubtitles" => {
            let fmt = arg_opt_str(args, 0).unwrap_or_else(|| "srt".into());
            let out_opt = arg_opt_str(args, 1);
            let cues: Vec<CaptionCue> = {
                let guard = state.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                seq.project
                    .extra
                    .get("captions")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default()
            };
            let content = if fmt.eq_ignore_ascii_case("vtt") {
                export_vtt(&cues)
            } else {
                export_srt(&cues)
            };
            if let Some(p) = out_opt {
                std::fs::write(&p, &content).map_err(|e| e.to_string())?;
            }
            Ok(json!({ "format": fmt, "content": content, "count": cues.len() }))
        }
        "renderCaptionPng" => {
            let text = arg_str(args, 0)?;
            let look = arg_opt_str(args, 1).unwrap_or_else(|| "cinema".into());
            let out = state.app_data_dir.join("captions").join("rendered_cue.png");
            let cue = CaptionCue {
                id: "preview".into(),
                start_s: 0.0,
                end_s: 3.0,
                text,
                words: Vec::new(),
            };
            render_caption_overlay_png(&cue, &look, 1920, 1080, &out).map_err(|e| e.to_string())?;
            let p_str = out.to_string_lossy().into_owned();
            state.media_access.allow_file(&p_str);
            Ok(json!({ "path": p_str }))
        }
        "recipesList" => serde_json::to_value(list_recipes(&state.tools)).map_err(|e| e.to_string()),

        // --- AI Providers, Speech/Beats & Assistant ---
        "testProvider" => {
            let prov = arg_str(args, 0)?;
            test_provider(&prov, state.key_store.as_ref()).await
        }
        "cutFillers" => {
            let words: Vec<TranscriptWord> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).map_err(|e| e.to_string())?;
            let lang = arg_opt_str(args, 1).unwrap_or_else(|| "tr".into());
            let fillers = detect_fillers(&words, &lang);
            serde_json::to_value(fillers).map_err(|e| e.to_string())
        }
        "applyRetakes" => {
            let words: Vec<TranscriptWord> = serde_json::from_value(args.first().cloned().unwrap_or(json!([]))).map_err(|e| e.to_string())?;
            let retakes = detect_retakes(&words);
            serde_json::to_value(retakes).map_err(|e| e.to_string())
        }
        "findBeats" => {
            let audio_path = if let Some(p) = arg_opt_str(args, 0) {
                p
            } else {
                let guard = state.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                seq.project
                    .clips
                    .iter()
                    .find(|c| c.track == "A2" || c.track.starts_with('A'))
                    .map(|c| c.asset.clone())
                    .ok_or_else(|| "Zaman çizelgesinde ses klibi bulunamadı".to_string())?
            };
            let min_gap = args.get(1).and_then(|v| v.as_f64()).unwrap_or(1.1);
            let beats = detect_audio_beats(&state.tools.ffmpeg_cmd(), Path::new(&audio_path), min_gap).await?;
            let add_markers = args.get(2).and_then(|v| v.as_bool()).unwrap_or(true);
            if add_markers && !beats.is_empty() {
                {
                    let mut guard = state.session.lock().unwrap();
                    if let Some(sess) = guard.as_mut() {
                        let _ = sess.apply_edit("Beat Markers", |proj| {
                            for (i, b) in beats.iter().take(24).enumerate() {
                                add_marker(proj, b.time_s, Some(format!("♪ Beat {}", i + 1)), Some("#4da3ff".into()));
                            }
                            Ok(())
                        });
                    }
                }
                emit_session_view(app, state, false);
            }
            serde_json::to_value(beats).map_err(|e| e.to_string())
        }
        "assistantSend" => {
            let prompt = arg_str(args, 0)?;
            let settings = load_settings(&state.settings_file());
            let reply = plan_assistant_turn(&prompt, &settings.provider, &settings.model, state.key_store.as_ref()).await;
            serde_json::to_value(reply).map_err(|e| e.to_string())
        }
        "assistantReset" => {
            state.assistant_history.lock().unwrap().clear();
            Ok(json!(true))
        }

        // --- MCP Installer, Diagnostics & Updates ---
        "mcpAddClaudeDesktop" => {
            let cfg = load_mcp_config(&state.mcp_file());
            let port = if state.mcp_running.load(Ordering::Relaxed) {
                state.mcp_port.load(Ordering::Relaxed)
            } else {
                cfg.port
            };
            let path = install_claude_desktop_config(&cfg, port)?;
            Ok(json!({ "installed": true, "path": path }))
        }
        "reportPreview" => Ok(build_diagnostic_report(&state.app_data_dir, env!("CARGO_PKG_VERSION"))),
        "updateCheck" => Ok(json!({
            "current": env!("CARGO_PKG_VERSION"),
            "latest": env!("CARGO_PKG_VERSION"),
            "upToDate": true
        })),

        // Passive startup/UI queries that safely return defaults
        "captionStills" | "lookThumbs" | "lutsKept" | "stillStarts" | "keptShorts" | "extraVoices"
        | "storyVoices" | "elevenVoices" => Ok(json!([])),
        "analyses" | "notes" | "references" => Ok(json!({})),
        "menuState" | "setPlaying" | "stopPanelWork" | "reportRecord" => Ok(json!(true)),

        // All extended parity channels handled in ipc_ext
        other => crate::ipc_ext::dispatch_ext(app, state, other, args).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    #[test]
    fn mcp_dispatch_handles_tools_and_rejects_unknown() {
        let dir = std::env::temp_dir().join("of_mcp_test");
        let st = AppState::new(dir.clone(), None, dir);
        assert!(st.dispatch_mcp_tool("get_project_info", json!({})).is_ok());
        assert!(st.dispatch_mcp_tool("list_jobs", json!({})).is_ok());
        assert!(st.dispatch_mcp_tool("list_recipes", json!({})).is_ok());
        assert!(st.dispatch_mcp_tool("nonexistent_mcp_tool", json!({})).is_err());

        // Every single one of the 76 defined MCP tools must be handled (never Err("Unknown MCP tool..."))
        for def in openframe_mcp::mcp_tool_definitions() {
            let name = def["name"].as_str().unwrap();
            if let Err(e) = st.dispatch_mcp_tool(name, json!({})) {
                assert!(
                    !e.starts_with("Unknown MCP tool:"),
                    "MCP tool '{name}' has no dispatch arm in AppState::dispatch_mcp_tool!"
                );
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn live_mcp_tcp_server_executes_tools_against_directors_cut_project() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let opn = root.join("demo_output/Son_Isik_DirectorsCut.opn");
        let tmp_dir = std::env::temp_dir().join(format!("of_mcp_e2e_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let st = Arc::new(AppState::new(
            tmp_dir.clone(),
            Some(root.join("resources")),
            root.join("assets/ui"),
        ));
        let view = st.open_session(opn).unwrap();
        assert!(!view.is_null());

        let st_clone = Arc::clone(&st);
        let handler: openframe_mcp::McpToolHandler =
            Arc::new(move |name, args| st_clone.dispatch_mcp_tool(name, args));
        let cfg = openframe_mcp::McpConfig {
            enabled: true,
            port: 0,
            token: "e2e_mcp_secret".into(),
            actual_port: None,
        };
        let (port, abort) = openframe_mcp::start_mcp_server(&cfg, handler).await.unwrap();

        async fn call_mcp(port: u16, token: &str, body: &str) -> Value {
            let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).await.unwrap();
            let mut raw = String::new();
            s.read_to_string(&mut raw).await.unwrap();
            let (_, json_str) = raw.split_once("\r\n\r\n").unwrap();
            serde_json::from_str(json_str).unwrap()
        }

        let list_resp = call_mcp(
            port,
            "e2e_mcp_secret",
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
        )
        .await;
        let tools_arr = list_resp["result"]["tools"].as_array().unwrap();
        assert!(tools_arr.len() >= 76, "tools={}", tools_arr.len());

        for (i, payload) in [
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_project_info","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_clips","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"add_marker","arguments":{"atS":5.5,"label":"MCP E2E"}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"compose_captions","arguments":{"text":"Son Işık Test","startS":1.0,"durationS":2.5}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"export_srt","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"find_shorts","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"suggest_broll","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"search_sounds","arguments":{"query":"whoosh"}}}"#,
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"undo","arguments":{}}}"#,
        ]
        .iter()
        .enumerate()
        {
            let r = call_mcp(port, "e2e_mcp_secret", payload).await;
            assert_eq!(
                r["result"]["isError"],
                json!(false),
                "MCP call #{i} failed: {r}"
            );
        }

        abort.abort();
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
