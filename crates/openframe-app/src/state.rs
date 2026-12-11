use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize};
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use openframe_ai::{
    detect_audio_beats, detect_fillers, detect_retakes, find_short_highlights, suggest_broll_slots,
    synthesize_speech, transcribe_audio, translate_segments, ChatMessage, KeyStore, OsKeyStore,
    TranscriptWord,
};
use openframe_core::{
    list_recipes, search_builtin_sounds, BundledTools, JobQueue, MediaAccess, RecorderManager,
    ViewSender,
};
use openframe_cut::{
    add_adjustment_layer, add_blur_region, add_media, ai_auto_grade_clip, close_all_gaps,
    compose_captions, compute_pieces_and_duration, crossfade, detect_faces_in_video,
    estimate_audio_delay_s, export_cover_frame, export_gif, export_srt, export_vtt, freeze_frame,
    generate_cinema_lut_cube, import_srt, link_clips, make_compound, move_clip, nest_sequence,
    new_sequence, open_gap, open_sequence, put_title_clip, razor, remove_clip, remove_media,
    reverse_clips, ripple_delete, roll_clip, run_project_export, set_camera_layout,
    set_clip_fades, set_clip_gain, set_clip_grade, set_clip_speed, set_clip_stabilize,
    set_clip_transform, set_clips_muted, set_ducking, set_multicam_enabled, set_project_lut,
    set_screen_zoom, set_track_fx, set_transition, slip_clip, stretch_clip, trim_clip,
    unlink_clip, BlurRegion, ColorGrade, DuckingConfig, ExportRequest, ScreenZoomEvent,
    StabilizeConfig, TrackFx,
};
use openframe_project::{
    load_opn, new_opn_file, project_base, record_recent, save_opn, BrandKit, History, OpnFile,
    Project, Transform, UserLibrary,
};

pub struct ProjectSession {
    pub file: PathBuf,
    pub opn: OpnFile,
    pub histories: HashMap<String, History>,
    pub save_state: String,
    pub cache_dir: PathBuf,
}

impl ProjectSession {
    pub fn open_sequence(&self) -> Option<&openframe_project::SequenceEntry> {
        self.opn.sequences.iter().find(|s| s.id == self.opn.open)
    }

    pub fn active_history_mut(&mut self) -> Option<&mut History> {
        let open_id = self.opn.open.clone();
        self.histories.get_mut(&open_id)
    }

    pub fn active_history(&self) -> Option<&History> {
        self.histories.get(&self.opn.open)
    }

    pub fn apply_edit<F, R>(&mut self, label: &str, f: F) -> Result<R, String>
    where
        F: FnOnce(&mut Project) -> Result<R, String>,
    {
        let open_id = self.opn.open.clone();
        let seq = self
            .opn
            .sequences
            .iter_mut()
            .find(|s| s.id == open_id)
            .ok_or_else(|| "No active sequence".to_string())?;
        let mut next = seq.project.clone();
        let res = f(&mut next)?;
        seq.project = next.clone();
        if let Some(h) = self.histories.get_mut(&open_id) {
            h.push(next, label);
        }
        self.save_state = "dirty".to_string();
        Ok(res)
    }

    pub fn sync_present_from_history(&mut self) {
        let open_id = self.opn.open.clone();
        if let (Some(h), Some(seq)) = (
            self.histories.get(&open_id),
            self.opn.sequences.iter_mut().find(|s| s.id == open_id),
        ) {
            seq.project = h.present.project.clone();
            self.save_state = "dirty".to_string();
        }
    }
}

pub struct AppState {
    pub app_data_dir: PathBuf,
    pub renderer_dir: PathBuf,
    pub tools: BundledTools,
    pub media_access: MediaAccess,
    pub key_store: Arc<dyn KeyStore>,
    pub session: Mutex<Option<ProjectSession>>,
    pub view_sender: Mutex<ViewSender>,
    pub jobs: JobQueue,
    pub recorder: RecorderManager,
    pub mcp_running: Arc<AtomicBool>,
    pub mcp_port: Arc<AtomicU16>,
    pub assistant_history: Mutex<Vec<ChatMessage>>,
    pub export_options: Mutex<Map<String, Value>>,
    pub transcript: Mutex<Vec<TranscriptWord>>,
    pub translations: Mutex<HashMap<String, Vec<Value>>>,
    pub broll_suggestions: Mutex<Vec<Value>>,
    pub anim_draft: Mutex<Option<Value>>,
    pub visual_index: Mutex<Value>,
    pub heavy_answers: Mutex<HashMap<String, Value>>,
    pub pending_assistant_actions: Mutex<Vec<Value>>,
    pub nest_stack: Mutex<Vec<String>>,
    pub user_styles: Mutex<Vec<Value>>,
    pub caption_settings: Mutex<Map<String, Value>>,
    pub report_count: Arc<AtomicUsize>,
}

impl AppState {
    pub fn new(app_data_dir: PathBuf, resources_dir: Option<PathBuf>, renderer_dir: PathBuf) -> Self {
        let tools = BundledTools::discover(resources_dir.clone());
        let media_access = MediaAccess::new();
        media_access.allow_dir(&app_data_dir);
        if let Some(res) = &resources_dir {
            media_access.allow_dir(res);
        }

        Self {
            app_data_dir,
            renderer_dir,
            tools,
            media_access,
            key_store: Arc::new(OsKeyStore::default()),
            session: Mutex::new(None),
            view_sender: Mutex::new(ViewSender::new(vec!["transcribed"])),
            jobs: JobQueue::new(),
            recorder: RecorderManager::default(),
            mcp_running: Arc::new(AtomicBool::new(false)),
            mcp_port: Arc::new(AtomicU16::new(47361)),
            assistant_history: Mutex::new(Vec::new()),
            export_options: Mutex::new(Map::new()),
            transcript: Mutex::new(Vec::new()),
            translations: Mutex::new(HashMap::new()),
            broll_suggestions: Mutex::new(Vec::new()),
            anim_draft: Mutex::new(None),
            visual_index: Mutex::new(json!({ "count": 0, "items": [] })),
            heavy_answers: Mutex::new(HashMap::new()),
            pending_assistant_actions: Mutex::new(Vec::new()),
            nest_stack: Mutex::new(Vec::new()),
            user_styles: Mutex::new(Vec::new()),
            caption_settings: Mutex::new(Map::new()),
            report_count: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn run_async<F: std::future::Future>(&self, fut: F) -> F::Output {
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread {
                return tokio::task::block_in_place(|| h.block_on(fut));
            }
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio fallback runtime")
            .block_on(fut)
    }

    pub fn place_clip_on_track(
        proj: &mut Project,
        path: &str,
        info: openframe_project::MediaInfo,
        track: Option<&str>,
        at_s: Option<f64>,
    ) -> String {
        add_media(proj, path, info.clone(), false);
        let trk = track.unwrap_or(if info.has_video { "V1" } else { "A1" }).to_string();
        let dur = info.duration_s.max(0.2);
        let start = at_s.unwrap_or_else(|| {
            proj.clips
                .iter()
                .filter(|c| c.track == trk)
                .map(|c| c.at_s + (c.out_s - c.in_s) / c.speed.unwrap_or(1.0).max(0.05))
                .fold(0.0f64, f64::max)
        });
        let cid = format!("clip_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let label = Path::new(path).file_name().and_then(|s| s.to_str()).map(str::to_string);
        proj.clips.push(openframe_project::Clip {
            id: cid.clone(),
            track: trk,
            asset: path.to_string(),
            at_s: start,
            in_s: 0.0,
            out_s: dur,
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
            extra: Map::new(),
        });
        cid
    }

    /// Executes an MCP tool call against live in-memory project state (76 tools).
    pub fn dispatch_mcp_tool(&self, name: &str, args: Value) -> Result<Value, String> {
        match name {
            "list_jobs" => Ok(self.jobs.snapshot_json()),
            "list_recipes" => serde_json::to_value(list_recipes(&self.tools)).map_err(|e| e.to_string()),
            "search_sounds" => {
                let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let cat = args.get("category").and_then(|v| v.as_str());
                serde_json::to_value(search_builtin_sounds(&self.tools, q, cat, "tr"))
                    .map_err(|e| e.to_string())
            }
            "get_project_info" => {
                let guard = self.session.lock().unwrap();
                let Some(sess) = guard.as_ref() else {
                    return Ok(json!({ "open": false }));
                };
                let Some(seq) = sess.open_sequence() else {
                    return Ok(json!({ "open": false }));
                };
                let (_, dur) = compute_pieces_and_duration(&seq.project);
                Ok(json!({
                    "open": true,
                    "file": sess.file.to_string_lossy(),
                    "name": seq.project.name,
                    "durationS": dur,
                    "clips": seq.project.clips.len(),
                    "sequences": sess.opn.sequences.len(),
                }))
            }
            "list_clips" => {
                let guard = self.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                serde_json::to_value(&seq.project.clips).map_err(|e| e.to_string())
            }
            "list_tracks" => {
                let guard = self.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                Ok(json!(openframe_project::tracks_of(&seq.project)))
            }
            "list_sequences" => {
                let guard = self.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let list: Vec<Value> = sess
                    .opn
                    .sequences
                    .iter()
                    .map(|s| json!({ "id": s.id, "name": s.name, "color": s.color, "open": s.id == sess.opn.open }))
                    .collect();
                Ok(Value::Array(list))
            }
            "list_markers" => {
                let guard = self.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                Ok(json!(seq.project.markers.clone().unwrap_or_default()))
            }
            "list_media" => {
                let guard = self.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                Ok(json!({ "sources": seq.project.sources, "media": seq.project.media }))
            }
            "add_media" => {
                let path = args.get("path").and_then(|v| v.as_str()).ok_or_else(|| "Missing path".to_string())?;
                self.media_access.allow_file(path);
                let probed = self.run_async(openframe_core::probe_media(&self.tools, Path::new(path))).ok();
                let info = probed
                    .map(|pr| openframe_project::MediaInfo {
                        duration_s: pr.duration_s,
                        has_video: pr.has_video,
                        has_audio: pr.has_audio,
                        width: pr.width,
                        height: pr.height,
                        fps: pr.fps,
                        extra: Map::new(),
                    })
                    .unwrap_or_else(|| openframe_project::MediaInfo {
                        duration_s: 5.0,
                        has_video: true,
                        has_audio: false,
                        width: Some(1920),
                        height: Some(1080),
                        fps: Some(30.0),
                        extra: Map::new(),
                    });
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let id = sess.apply_edit("MCP Add Media", |proj| {
                    Ok(Self::place_clip_on_track(proj, path, info, args.get("track").and_then(|v| v.as_str()), args.get("atS").and_then(|v| v.as_f64())))
                })?;
                Ok(json!({ "id": id }))
            }
            "remove_media" => {
                let id = args.get("id").and_then(|v| v.as_str()).ok_or_else(|| "Missing id".to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let ok = sess.apply_edit("MCP Remove Media", |proj| Ok(remove_media(proj, id)))?;
                Ok(json!(ok))
            }
            "add_marker" => {
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let label = args.get("label").and_then(|v| v.as_str()).map(str::to_string);
                let color = args.get("color").and_then(|v| v.as_str()).map(str::to_string);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let id = sess.apply_edit("MCP Marker", |proj| {
                    Ok(openframe_cut::add_marker(proj, at_s, label, color))
                })?;
                Ok(json!({ "id": id }))
            }
            "set_marker" => {
                let id = args.get("id").and_then(|v| v.as_str()).ok_or_else(|| "Missing id".to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Edit Marker", |proj| {
                    openframe_cut::set_marker(
                        proj,
                        id,
                        args.get("atS").and_then(|v| v.as_f64()),
                        args.get("label").and_then(|v| v.as_str()).map(str::to_string),
                        args.get("color").and_then(|v| v.as_str()).map(str::to_string),
                    )
                    .map_err(|e| e.to_string())
                })?;
                Ok(json!(true))
            }
            "clear_markers" => {
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Clear Markers", |proj| {
                    openframe_cut::clear_markers(proj, None);
                    Ok(())
                })?;
                Ok(json!(true))
            }
            "razor" => {
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let clip_id = args.get("clipId").and_then(|v| v.as_str()).map(str::to_string);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let ids = sess.apply_edit("MCP Razor", |proj| {
                    razor(proj, clip_id.as_deref(), at_s).map_err(|e| e.to_string())
                })?;
                Ok(json!({ "clips": ids }))
            }
            "move_clip" => {
                let clip_id = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Move Clip", |proj| {
                    move_clip(proj, clip_id, at_s, args.get("track").and_then(|v| v.as_str())).map_err(|e| e.to_string())
                })?;
                Ok(json!(true))
            }
            "trim_clip" => {
                let clip_id = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let in_s = args.get("inS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let out_s = args.get("outS").and_then(|v| v.as_f64()).unwrap_or(1.0);
                let at_s = args.get("atS").and_then(|v| v.as_f64());
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Trim Clip", |proj| {
                    trim_clip(proj, clip_id, in_s, out_s, at_s).map_err(|e| e.to_string())
                })?;
                Ok(json!(true))
            }
            "remove_clip" => {
                let clip_id = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let ok = sess.apply_edit("MCP Remove Clip", |proj| Ok(remove_clip(proj, clip_id)))?;
                Ok(json!(ok))
            }
            "ripple_delete" => {
                let clip_id = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let shifted = sess.apply_edit("MCP Ripple Delete", |proj| ripple_delete(proj, clip_id).map_err(|e| e.to_string()))?;
                Ok(json!({ "shifted": shifted }))
            }
            "open_gap" => {
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let delta_s = args.get("deltaS").and_then(|v| v.as_f64()).unwrap_or(1.0);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let shifted = sess.apply_edit("MCP Open Gap", |proj| {
                    open_gap(proj, args.get("track").and_then(|v| v.as_str()), at_s, delta_s).map_err(|e| e.to_string())
                })?;
                Ok(json!({ "shifted": shifted }))
            }
            "close_all_gaps" => {
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let moved = sess.apply_edit("MCP Close Gaps", |proj| {
                    Ok(close_all_gaps(proj, args.get("track").and_then(|v| v.as_str())))
                })?;
                Ok(json!({ "moved": moved }))
            }
            "roll_clip" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let d = args.get("deltaS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Roll", |proj| roll_clip(proj, cid, d).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "slip_clip" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let d = args.get("deltaS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Slip", |proj| slip_clip(proj, cid, d).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "stretch_clip" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let td = args.get("targetDurS").and_then(|v| v.as_f64()).unwrap_or(3.0);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let spd = sess.apply_edit("MCP Stretch", |proj| stretch_clip(proj, cid, td).map_err(|e| e.to_string()))?;
                Ok(json!({ "speed": spd }))
            }
            "reverse_clips" => {
                let ids: Vec<String> = serde_json::from_value(args.get("ids").cloned().unwrap_or(json!([]))).unwrap_or_default();
                let rev = args.get("reversed").and_then(|v| v.as_bool()).unwrap_or(true);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let n = sess.apply_edit("MCP Reverse", |proj| Ok(reverse_clips(proj, &ids, rev)))?;
                Ok(json!({ "reversed": n }))
            }
            "freeze_frame" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(1.0);
                let hold_s = args.get("holdS").and_then(|v| v.as_f64()).unwrap_or(1.5);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let id = sess.apply_edit("MCP Freeze Frame", |proj| freeze_frame(proj, cid, at_s, hold_s).map_err(|e| e.to_string()))?;
                Ok(json!({ "id": id }))
            }
            "set_clip_speed" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let spd = args.get("speed").and_then(|v| v.as_f64()).unwrap_or(1.0);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Speed", |proj| set_clip_speed(proj, cid, spd).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "set_clip_gain" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let db = args.get("db").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Gain", |proj| set_clip_gain(proj, cid, db).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "set_clips_muted" => {
                let ids: Vec<String> = serde_json::from_value(args.get("ids").cloned().unwrap_or(json!([]))).unwrap_or_default();
                let muted = args.get("muted").and_then(|v| v.as_bool()).unwrap_or(true);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let n = sess.apply_edit("MCP Mute", |proj| Ok(set_clips_muted(proj, &ids, muted)))?;
                Ok(json!({ "updated": n }))
            }
            "set_clip_transform" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let tr: Transform = serde_json::from_value(args.get("transform").cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Transform", |proj| set_clip_transform(proj, cid, tr).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "set_clip_fades" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Fades", |proj| {
                    set_clip_fades(
                        proj,
                        cid,
                        args.get("fadeInS").and_then(|v| v.as_f64()),
                        args.get("fadeOutS").and_then(|v| v.as_f64()),
                        args.get("anim").and_then(|v| v.as_str()),
                    )
                    .map_err(|e| e.to_string())
                })?;
                Ok(json!(true))
            }
            "set_transition" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("fade");
                let dur = args.get("durationS").and_then(|v| v.as_f64()).unwrap_or(0.45);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Transition", |proj| set_transition(proj, cid, kind, dur).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "crossfade" => {
                let a = args.get("firstId").and_then(|v| v.as_str()).ok_or_else(|| "Missing firstId".to_string())?;
                let b = args.get("secondId").and_then(|v| v.as_str()).ok_or_else(|| "Missing secondId".to_string())?;
                let ov = args.get("overlapS").and_then(|v| v.as_f64()).unwrap_or(0.45);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Crossfade", |proj| crossfade(proj, a, b, ov).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "link_clips" => {
                let ids: Vec<String> = serde_json::from_value(args.get("ids").cloned().unwrap_or(json!([]))).unwrap_or_default();
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let gid = sess.apply_edit("MCP Link", |proj| link_clips(proj, &ids).map_err(|e| e.to_string()))?;
                Ok(json!({ "groupId": gid }))
            }
            "unlink_clip" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Unlink", |proj| unlink_clip(proj, cid).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "nest_sequence" | "make_compound" => {
                let n = args.get("name").and_then(|v| v.as_str()).unwrap_or("Nested");
                let ids: Vec<String> = serde_json::from_value(args.get("ids").cloned().unwrap_or(json!([]))).unwrap_or_default();
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let (seq, cid) = if name == "make_compound" {
                    make_compound(&mut sess.opn, n, &ids).map_err(|e| e.to_string())?
                } else {
                    nest_sequence(&mut sess.opn, n, &ids).map_err(|e| e.to_string())?
                };
                sess.histories.insert(seq.id.clone(), History::new(seq.project.clone(), "Nest"));
                sess.save_state = "dirty".into();
                Ok(json!({ "sequenceId": seq.id, "clipId": cid }))
            }
            "add_adjustment" => {
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let dur_s = args.get("durationS").and_then(|v| v.as_f64()).unwrap_or(4.0);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let clip = sess.apply_edit("MCP Adjustment", |proj| Ok(add_adjustment_layer(proj, at_s, dur_s)))?;
                Ok(json!(clip))
            }
            "put_title" => {
                let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("Openframe");
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.5);
                let dur_s = args.get("durationS").and_then(|v| v.as_f64()).unwrap_or(3.0);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let clip = sess.apply_edit("MCP Title", |proj| Ok(put_title_clip(proj, at_s, dur_s, text, None)))?;
                Ok(json!(clip))
            }
            "find_missing_media" => {
                let guard = self.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                Ok(json!(openframe_cut::find_missing_media(&seq.project)))
            }
            "generate_lut" => {
                let preset = args.get("preset").and_then(|v| v.as_str()).unwrap_or("kodak-2383");
                let out = self.app_data_dir.join("luts").join(format!("{preset}.cube"));
                generate_cinema_lut_cube(&out, preset).map_err(|e| e.to_string())?;
                Ok(json!({ "preset": preset, "path": out.to_string_lossy() }))
            }
            "set_project_lut" => {
                let lut = args.get("lutPath").and_then(|v| v.as_str()).map(str::to_string);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Project LUT", |proj| {
                    set_project_lut(proj, lut.as_deref());
                    Ok(())
                })?;
                Ok(json!(true))
            }
            "set_clip_grade" => {
                let clip_id = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let grade: ColorGrade = serde_json::from_value(args.get("grade").cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Grade", |proj| set_clip_grade(proj, clip_id, Some(grade)).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "ai_auto_grade" => {
                let clip_id = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let asset = {
                    let guard = self.session.lock().unwrap();
                    let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                    let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                    seq.project.clips.iter().find(|c| c.id == clip_id).map(|c| c.asset.clone()).ok_or_else(|| "Clip not found".to_string())?
                };
                let grade = self.run_async(ai_auto_grade_clip(&self.tools.ffmpeg_cmd(), Path::new(&asset), 0.5)).map_err(|e| e.to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("AI Auto Grade", |proj| set_clip_grade(proj, clip_id, Some(grade.clone())).map_err(|e| e.to_string()))?;
                serde_json::to_value(grade).map_err(|e| e.to_string())
            }
            "set_track_fx" => {
                let track = args.get("track").and_then(|v| v.as_str()).unwrap_or("A1");
                let fx: TrackFx = serde_json::from_value(args.get("fx").cloned().unwrap_or(json!({}))).map_err(|e| e.to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Track FX", |proj| set_track_fx(proj, track, fx).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "set_ducking" => {
                let cfg: DuckingConfig = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Ducking", |proj| set_ducking(proj, cfg).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "estimate_audio_sync" => {
                let a = args.get("firstPath").and_then(|v| v.as_str()).ok_or_else(|| "Missing firstPath".to_string())?;
                let b = args.get("secondPath").and_then(|v| v.as_str()).ok_or_else(|| "Missing secondPath".to_string())?;
                let delay_s = self
                    .run_async(estimate_audio_delay_s(&self.tools, Path::new(a), Path::new(b)))
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "delayS": delay_s }))
            }
            "set_clip_stabilize" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let cfg = StabilizeConfig {
                    enabled: args.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
                    rx: args.get("rx").and_then(|v| v.as_u64()).unwrap_or(24) as u32,
                    ry: args.get("ry").and_then(|v| v.as_u64()).unwrap_or(24) as u32,
                    edge: "mirror".into(),
                };
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Stabilize", |proj| set_clip_stabilize(proj, cid, cfg).map_err(|e| e.to_string()))?;
                Ok(json!(true))
            }
            "detect_faces" => {
                let path = args.get("path").and_then(|v| v.as_str()).ok_or_else(|| "Missing path".to_string())?;
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.5);
                let boxes = self.run_async(detect_faces_in_video(&self.tools.ffmpeg_cmd(), Path::new(path), at_s)).map_err(|e| e.to_string())?;
                serde_json::to_value(boxes).map_err(|e| e.to_string())
            }
            "add_blur" => {
                let cid = args.get("clipId").and_then(|v| v.as_str()).ok_or_else(|| "Missing clipId".to_string())?;
                let reg = BlurRegion {
                    id: String::new(),
                    x: args.get("x").and_then(|v| v.as_f64()).unwrap_or(0.35),
                    y: args.get("y").and_then(|v| v.as_f64()).unwrap_or(0.25),
                    w: args.get("w").and_then(|v| v.as_f64()).unwrap_or(0.3),
                    h: args.get("h").and_then(|v| v.as_f64()).unwrap_or(0.3),
                    radius: args.get("radius").and_then(|v| v.as_f64()).unwrap_or(18.0),
                    start_s: args.get("startS").and_then(|v| v.as_f64()).unwrap_or(0.0),
                    end_s: args.get("endS").and_then(|v| v.as_f64()).unwrap_or(10.0),
                    cover: false,
                };
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let added = sess.apply_edit("MCP Add Blur", |proj| add_blur_region(proj, cid, reg).map_err(|e| e.to_string()))?;
                serde_json::to_value(added).map_err(|e| e.to_string())
            }
            "set_multicam" => {
                let enabled = args.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Multicam", |proj| {
                    set_multicam_enabled(proj, enabled);
                    Ok(())
                })?;
                Ok(json!(true))
            }
            "follow_speakers" => {
                let mics: Vec<String> = serde_json::from_value(args.get("micPaths").cloned().unwrap_or(json!([]))).unwrap_or_default();
                let switches = self.run_async(openframe_cut::follow_speakers_from_mics(&self.tools.ffmpeg_cmd(), &mics, 2.0)).map_err(|e| e.to_string())?;
                serde_json::to_value(switches).map_err(|e| e.to_string())
            }
            "set_camera_layout" => {
                let layout = args.get("layout").and_then(|v| v.as_str()).unwrap_or("pip-bottom-right");
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Camera Layout", |proj| {
                    set_camera_layout(proj, layout);
                    Ok(())
                })?;
                Ok(json!(true))
            }
            "set_screen_zoom" => {
                let zoom = ScreenZoomEvent {
                    id: format!("zoom_{}", uuid::Uuid::new_v4().simple()),
                    start_s: args.get("startS").and_then(|v| v.as_f64()).unwrap_or(1.0),
                    end_s: args.get("endS").and_then(|v| v.as_f64()).unwrap_or(3.0),
                    x: args.get("x").and_then(|v| v.as_f64()).unwrap_or(0.5),
                    y: args.get("y").and_then(|v| v.as_f64()).unwrap_or(0.5),
                    scale: args.get("scale").and_then(|v| v.as_f64()).unwrap_or(1.5),
                };
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Screen Zoom", |proj| {
                    set_screen_zoom(proj, args.get("clipId").and_then(|v| v.as_str()), zoom);
                    Ok(())
                })?;
                Ok(json!(true))
            }
            "compose_captions" => {
                let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("Openframe Stüdyo");
                let start_s = args.get("startS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let dur_s = args.get("durationS").and_then(|v| v.as_f64()).unwrap_or(4.0);
                let cues = compose_captions(
                    &[openframe_cut::CaptionWord {
                        text: text.to_string(),
                        start_s,
                        end_s: start_s + dur_s,
                        emphasis: false,
                        emoji: None,
                    }],
                    8,
                );
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Compose Captions", |proj| {
                    proj.extra.insert("captions".into(), json!(cues));
                    Ok(())
                })?;
                Ok(json!({ "cues": cues.len() }))
            }
            "import_srt" => {
                let raw = args.get("srt").and_then(|v| v.as_str()).unwrap_or("");
                let cues = import_srt(raw);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                sess.apply_edit("MCP Import SRT", |proj| {
                    proj.extra.insert("captions".into(), json!(cues));
                    Ok(())
                })?;
                Ok(json!({ "imported": cues.len() }))
            }
            "export_srt" | "export_vtt" => {
                let guard = self.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                let cues: Vec<openframe_cut::CaptionCue> = seq
                    .project
                    .extra
                    .get("captions")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let text = if name == "export_srt" { export_srt(&cues) } else { export_vtt(&cues) };
                Ok(json!({ "content": text }))
            }
            "animate_hyperframe" => {
                let recipe = args.get("recipe").and_then(|v| v.as_str()).unwrap_or("callout-list");
                let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("Openframe Motion");
                let subtitle = args.get("subtitle").and_then(|v| v.as_str()).unwrap_or("HyperFrames 60fps");
                let out_png = self.app_data_dir.join("hyperframes").join(format!("hf_{}.png", uuid::Uuid::new_v4().simple()));
                self.run_async(openframe_core::render_hyperframe_card(title, subtitle, recipe, "#e69156", &out_png))?;
                self.media_access.allow_file(&out_png);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let clip = sess.apply_edit("MCP HyperFrame", |proj| {
                    Ok(put_title_clip(proj, args.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.5), 3.0, title, Some(out_png.to_string_lossy().into_owned())))
                })?;
                Ok(json!(clip))
            }
            "transcribe_audio" => {
                let path = args.get("path").and_then(|v| v.as_str()).ok_or_else(|| "Missing path".to_string())?;
                let lang = args.get("lang").and_then(|v| v.as_str()).unwrap_or("tr");
                let words = self.run_async(transcribe_audio(&self.tools.ffmpeg_cmd(), Path::new(path), lang, self.key_store.as_ref()))?;
                *self.transcript.lock().unwrap() = words.clone();
                serde_json::to_value(words).map_err(|e| e.to_string())
            }
            "detect_fillers" => {
                let words = self.transcript.lock().unwrap().clone();
                let lang = args.get("lang").and_then(|v| v.as_str()).unwrap_or("tr");
                serde_json::to_value(detect_fillers(&words, lang)).map_err(|e| e.to_string())
            }
            "detect_retakes" => {
                let words = self.transcript.lock().unwrap().clone();
                serde_json::to_value(detect_retakes(&words)).map_err(|e| e.to_string())
            }
            "detect_beats" => {
                let path = args.get("path").and_then(|v| v.as_str()).ok_or_else(|| "Missing path".to_string())?;
                let beats = self.run_async(detect_audio_beats(&self.tools.ffmpeg_cmd(), Path::new(path), 1.0))?;
                serde_json::to_value(beats).map_err(|e| e.to_string())
            }
            "translate_captions" => {
                let target = args.get("lang").and_then(|v| v.as_str()).unwrap_or("en");
                let lines: Vec<Value> = {
                    let t = self.transcript.lock().unwrap();
                    t.iter().map(|w| json!({ "text": w.text, "startS": w.start_s, "endS": w.end_s })).collect()
                };
                let translated = self.run_async(translate_segments(&lines, target, "openai", "gpt-4o-mini", self.key_store.as_ref()));
                self.translations.lock().unwrap().insert(target.to_string(), translated.clone());
                Ok(Value::Array(translated))
            }
            "synthesize_voiceover" => {
                let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("Openframe stüdyo anlatımı.");
                let lang = args.get("lang").and_then(|v| v.as_str()).unwrap_or("tr");
                let out_wav = self.app_data_dir.join("tts").join(format!("vo_{}.wav", uuid::Uuid::new_v4().simple()));
                let (p, dur) = self.run_async(synthesize_speech(&self.tools.ffmpeg_cmd(), text, args.get("voice").and_then(|v| v.as_str()), lang, &out_wav, self.key_store.as_ref()))?;
                self.media_access.allow_file(&p);
                let mut guard = self.session.lock().unwrap();
                if let Some(sess) = guard.as_mut() {
                    let _ = sess.apply_edit("MCP TTS Voiceover", |proj| {
                        Ok(Self::place_clip_on_track(proj, &p.to_string_lossy(), openframe_project::MediaInfo { duration_s: dur, has_video: false, has_audio: true, width: None, height: None, fps: None, extra: Map::new() }, Some("A1"), args.get("atS").and_then(|v| v.as_f64())))
                    });
                }
                Ok(json!({ "path": p.to_string_lossy(), "durationS": dur }))
            }
            "place_sound" => {
                let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("whoosh");
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let hits = search_builtin_sounds(&self.tools, q, None, "tr");
                let snd = hits.first().ok_or_else(|| format!("Sound not found: {q}"))?.clone();
                self.media_access.allow_file(&snd.path);
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let id = sess.apply_edit("MCP Place Sound", |proj| {
                    Ok(Self::place_clip_on_track(proj, &snd.path, openframe_project::MediaInfo { duration_s: snd.duration_s, has_video: false, has_audio: true, width: None, height: None, fps: None, extra: Map::new() }, Some("A3"), Some(at_s)))
                })?;
                Ok(json!({ "clipId": id, "sound": snd }))
            }
            "find_shorts" => {
                let guard = self.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                let (_, dur) = compute_pieces_and_duration(&seq.project);
                let markers: Vec<Value> = seq.project.markers.clone().unwrap_or_default().into_iter().map(|m| json!(m)).collect();
                Ok(Value::Array(find_short_highlights(dur, &markers, &[], 20.0)))
            }
            "suggest_broll" => {
                let guard = self.session.lock().unwrap();
                let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                let seq = sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?;
                let (_, dur) = compute_pieces_and_duration(&seq.project);
                let markers: Vec<Value> = seq.project.markers.clone().unwrap_or_default().into_iter().map(|m| json!(m)).collect();
                let words = self.transcript.lock().unwrap().clone();
                let list = suggest_broll_slots(dur, &markers, &words);
                *self.broll_suggestions.lock().unwrap() = list.clone();
                Ok(Value::Array(list))
            }
            "new_sequence" => {
                let n = args.get("name").and_then(|v| v.as_str()).unwrap_or("Sekans");
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let seq = new_sequence(&mut sess.opn, n);
                sess.histories.insert(seq.id.clone(), History::new(seq.project.clone(), "New Sequence"));
                Ok(json!({ "id": seq.id, "name": seq.name }))
            }
            "open_sequence" => {
                let id = args.get("id").and_then(|v| v.as_str()).ok_or_else(|| "Missing id".to_string())?;
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                open_sequence(&mut sess.opn, id).map_err(|e| e.to_string())?;
                Ok(json!(true))
            }
            "save_project" => {
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                save_opn(&sess.file, &sess.opn, Some(&sess.cache_dir)).map_err(|e| e.to_string())?;
                sess.save_state = "saved".into();
                Ok(json!({ "saved": true, "file": sess.file.to_string_lossy() }))
            }
            "export_video" => {
                let out_path = PathBuf::from(args.get("outputPath").and_then(|v| v.as_str()).ok_or_else(|| "Missing outputPath".to_string())?);
                let project = {
                    let guard = self.session.lock().unwrap();
                    let sess = guard.as_ref().ok_or_else(|| "No project open".to_string())?;
                    sess.open_sequence().ok_or_else(|| "No active sequence".to_string())?.project.clone()
                };
                let (p, hw) = self.run_async(run_project_export(
                    &self.tools,
                    &project,
                    &ExportRequest {
                        output_path: out_path,
                        codec: None,
                        use_hardware: true,
                        crf: Some(18),
                        audio_bitrate: Some("192k".into()),
                        crossfade_s: 0.4,
                    },
                ))?;
                Ok(json!({ "outputPath": p.to_string_lossy(), "usedHardware": hw }))
            }
            "export_gif" => {
                let in_p = PathBuf::from(args.get("inputPath").and_then(|v| v.as_str()).ok_or_else(|| "Missing inputPath".to_string())?);
                let out_p = PathBuf::from(args.get("outputPath").and_then(|v| v.as_str()).ok_or_else(|| "Missing outputPath".to_string())?);
                let p = self.run_async(export_gif(&self.tools, &in_p, &out_p, 15, 640))?;
                Ok(json!({ "outputPath": p.to_string_lossy() }))
            }
            "export_cover" => {
                let in_p = PathBuf::from(args.get("inputPath").and_then(|v| v.as_str()).ok_or_else(|| "Missing inputPath".to_string())?);
                let out_p = PathBuf::from(args.get("outputPath").and_then(|v| v.as_str()).ok_or_else(|| "Missing outputPath".to_string())?);
                let at_s = args.get("atS").and_then(|v| v.as_f64()).unwrap_or(1.0);
                let p = self.run_async(export_cover_frame(&self.tools, &in_p, at_s, &out_p))?;
                Ok(json!({ "outputPath": p.to_string_lossy() }))
            }
            "undo" => {
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let ok = sess.active_history_mut().map(|h| h.undo()).unwrap_or(false);
                if ok {
                    sess.sync_present_from_history();
                }
                Ok(json!({ "undone": ok }))
            }
            "redo" => {
                let mut guard = self.session.lock().unwrap();
                let sess = guard.as_mut().ok_or_else(|| "No project open".to_string())?;
                let ok = sess.active_history_mut().map(|h| h.redo()).unwrap_or(false);
                if ok {
                    sess.sync_present_from_history();
                }
                Ok(json!({ "redone": ok }))
            }
            other => Err(format!("Unknown MCP tool: {other}")),
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.app_data_dir.join("settings.json")
    }

    pub fn recent_file(&self) -> PathBuf {
        self.app_data_dir.join("recent.json")
    }

    pub fn mcp_file(&self) -> PathBuf {
        self.app_data_dir.join("mcp.json")
    }

    pub fn fonts_dir(&self) -> PathBuf {
        self.app_data_dir.join("fonts")
    }

    pub fn library_dir(&self) -> PathBuf {
        self.app_data_dir.join("library")
    }

    pub fn thumbs_dir(&self) -> PathBuf {
        self.app_data_dir.join("thumbs")
    }

    pub fn title_presets(&self) -> UserLibrary<Value> {
        UserLibrary::new(self.library_dir().join("title-presets.json"))
    }

    pub fn effect_presets(&self) -> UserLibrary<Value> {
        UserLibrary::new(self.library_dir().join("effect-presets.json"))
    }

    pub fn brand_kits(&self) -> UserLibrary<BrandKit> {
        UserLibrary::new(self.library_dir().join("brand-kits.json"))
    }

    pub fn allow_project_media(&self, opn: &OpnFile, cache_dir: &Path) {
        self.media_access.allow_dir(cache_dir);
        for seq in &opn.sequences {
            for s in &seq.project.sources {
                self.media_access.allow_file(&s.path);
                if let Some(ext) = &s.external_audio {
                    self.media_access.allow_file(&ext.path);
                }
                if let Some(cam) = &s.camera {
                    self.media_access.allow_file(&cam.path);
                }
            }
            for c in &seq.project.clips {
                self.media_access.allow_file(&c.asset);
            }
            if let Some(m) = &seq.project.media {
                for item in m {
                    self.media_access.allow_file(&item.path);
                }
            }
        }
        if let Some(bin) = &opn.bin {
            for item in bin {
                self.media_access.allow_file(&item.path);
            }
        }
    }

    pub fn create_session(&self, file: PathBuf, lang: &str) -> Result<Value, String> {
        let name = project_base(&file);
        let opn = new_opn_file(&name, lang);
        let cache_dir = self
            .app_data_dir
            .join("projects")
            .join(&opn.id)
            .join("cache");
        std::fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;
        save_opn(&file, &opn, Some(&cache_dir)).map_err(|e| e.to_string())?;
        let _ = record_recent(&self.recent_file(), &file);

        let mut histories = HashMap::new();
        for seq in &opn.sequences {
            histories.insert(seq.id.clone(), History::new(seq.project.clone(), "New"));
        }
        self.allow_project_media(&opn, &cache_dir);

        let mut guard = self.session.lock().unwrap();
        *guard = Some(ProjectSession {
            file,
            opn,
            histories,
            save_state: "saved".to_string(),
            cache_dir,
        });
        drop(guard);
        Ok(self.build_view_json())
    }

    pub fn open_session(&self, file: PathBuf) -> Result<Value, String> {
        let pre = load_opn(&file, None).map_err(|e| e.to_string())?;
        let cache_dir = self
            .app_data_dir
            .join("projects")
            .join(&pre.id)
            .join("cache");
        let opn = load_opn(&file, Some(&cache_dir)).map_err(|e| e.to_string())?;
        let _ = record_recent(&self.recent_file(), &file);

        let mut histories = HashMap::new();
        for seq in &opn.sequences {
            histories.insert(seq.id.clone(), History::new(seq.project.clone(), "Opened"));
        }
        self.allow_project_media(&opn, &cache_dir);

        let mut guard = self.session.lock().unwrap();
        *guard = Some(ProjectSession {
            file,
            opn,
            histories,
            save_state: "saved".to_string(),
            cache_dir,
        });
        drop(guard);
        Ok(self.build_view_json())
    }

    pub fn build_view_json(&self) -> Value {
        let guard = self.session.lock().unwrap();
        let Some(sess) = guard.as_ref() else {
            return Value::Null;
        };
        let Some(seq) = sess.open_sequence() else {
            return Value::Null;
        };
        let p = &seq.project;
        let (pieces, duration_s) = compute_pieces_and_duration(p);
        let history = sess.active_history();
        let (steps, step_now, step_ids) = history
            .map(|h| h.step_info())
            .unwrap_or_else(|| (vec!["New".into()], 0, vec!["0".into()]));

        let seq_views: Vec<Value> = sess
            .opn
            .sequences
            .iter()
            .map(|q| {
                let (_, q_dur) = compute_pieces_and_duration(&q.project);
                json!({
                    "id": q.id,
                    "name": q.name,
                    "color": q.color,
                    "open": q.id == sess.opn.open,
                    "durationS": q_dur,
                })
            })
            .collect();

        let piece_views: Vec<Value> = pieces
            .iter()
            .map(|pc| {
                json!({
                    "id": pc.id,
                    "sourceId": pc.source_id,
                    "startS": pc.start_s,
                    "endS": pc.end_s,
                    "timelineStartS": pc.timeline_start_s,
                    "timelineEndS": pc.timeline_end_s,
                })
            })
            .collect();

        let missing = openframe_cut::find_missing_media(p);
        let compounds: Vec<Value> = sess
            .opn
            .sequences
            .iter()
            .filter(|q| q.id.starts_with("nest_"))
            .map(|q| json!({ "id": q.id, "name": q.name }))
            .collect();
        let transcript = self.transcript.lock().unwrap().clone();
        let brolls = self.broll_suggestions.lock().unwrap().clone();
        let anim_draft = self.anim_draft.lock().unwrap().clone().unwrap_or(Value::Null);
        let nest_path = self.nest_stack.lock().unwrap().clone();

        json!({
            "project": p,
            "projectName": project_base(&sess.file),
            "file": sess.file.to_string_lossy(),
            "saveState": sess.save_state,
            "sequences": seq_views,
            "pieces": piece_views,
            "segments": [],
            "placed": [],
            "durationS": duration_s,
            "groups": p.groups.clone().unwrap_or_default(),
            "analyses": {},
            "canUndo": history.map(|h| h.can_undo()).unwrap_or(false),
            "canRedo": history.map(|h| h.can_redo()).unwrap_or(false),
            "undoLabel": history.and_then(|h| h.undo_label().map(str::to_string)),
            "steps": steps,
            "stepNow": step_now,
            "stepIds": step_ids,
            "markers": p.markers.clone().unwrap_or_default(),
            "proxies": {},
            "angleProxies": {},
            "personMasks": p.extra.get("personMasks").cloned().unwrap_or_else(|| json!({})),
            "missing": missing,
            "brokenPictures": [],
            "captionsStale": false,
            "captionPage": p.extra.get("captions").cloned().unwrap_or(Value::Null),
            "captionBand": Value::Null,
            "captionLines": p.extra.get("captions").cloned().unwrap_or(Value::Null),
            "musicStale": false,
            "brollSuggestions": brolls,
            "animDraft": anim_draft,
            "shotDescriptions": {},
            "staleNests": [],
            "compounds": compounds,
            "nestPath": nest_path,
            "transcript": transcript,
            "exportOptions": self.export_options.lock().unwrap().clone(),
        })
    }
}
