use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::config::McpConfig;

pub type McpToolHandler = Arc<dyn Fn(&str, Value) -> Result<Value, String> + Send + Sync>;

pub fn mcp_tool_definitions() -> Vec<Value> {
    let specs: &[(&str, &str)] = &[
        ("get_project_info", "Returns active project metadata, format, duration, tracks, and clip counts."),
        ("list_clips", "Lists all timeline clips on V1..V9 and A1..A9."),
        ("list_tracks", "Lists active video and audio tracks and track states."),
        ("list_sequences", "Lists all sequences in the .opn project."),
        ("list_markers", "Lists all scene and beat markers."),
        ("list_media", "Lists project sources and bin media items."),
        ("list_jobs", "Lists background export, proxy, and analysis jobs."),
        ("add_media", "Imports a media file and places it onto the timeline."),
        ("remove_media", "Removes a media asset from the project."),
        ("add_marker", "Adds a timeline marker at atS with optional label and hex color."),
        ("set_marker", "Updates a marker label, time, or color."),
        ("clear_markers", "Clears all markers on the active sequence."),
        ("razor", "Splits active timeline clips at atS."),
        ("move_clip", "Moves a clip to atS seconds."),
        ("trim_clip", "Trims clip inS/outS/atS."),
        ("remove_clip", "Removes a clip from the timeline."),
        ("ripple_delete", "Deletes a clip and closes the gap on that track."),
        ("open_gap", "Opens a gap starting at atS by deltaS seconds."),
        ("close_all_gaps", "Closes timeline gaps across tracks."),
        ("roll_clip", "Rolls clip edit point by deltaS."),
        ("slip_clip", "Slips source in/out window by deltaS."),
        ("stretch_clip", "Retime clip to targetDurS."),
        ("reverse_clips", "Reverses playback direction for selected clips."),
        ("freeze_frame", "Inserts held freeze frame at atS for holdS seconds."),
        ("set_clip_speed", "Sets playback speed multiplier on a clip."),
        ("set_clip_gain", "Sets audio gain in dB on a clip."),
        ("set_clips_muted", "Mutes or unmutes clips."),
        ("set_clip_transform", "Sets position, scale, rotation, opacity, or crop transform on a clip."),
        ("set_clip_fades", "Sets fadeInS, fadeOutS, and entrance animation preset."),
        ("set_transition", "Sets xfade transition kind and durationS on clip."),
        ("crossfade", "Overlaps two clips on timeline by overlapS."),
        ("link_clips", "Links clips together as a synchronized group."),
        ("unlink_clip", "Unlinks a clip from its group."),
        ("nest_sequence", "Nests selected clips into a reusable sub-sequence."),
        ("make_compound", "Creates a reusable compound clip."),
        ("add_adjustment", "Adds an adjustment grade layer at atS."),
        ("put_title", "Inserts a styled title overlay on V2."),
        ("set_clip_grade", "Sets ColorGrade and .cube LUT on clip."),
        ("ai_auto_grade", "Analyzes frame signalstats and applies automatic balanced color grade."),
        ("generate_lut", "Generates a 33x33x33 .cube cinema LUT (kodak-2383, golden-hour, nordic-slate, noir-bw)."),
        ("set_project_lut", "Sets a sequence-wide default .cube LUT."),
        ("set_track_fx", "Configures Audio DSP filters (EQ, denoise, gate, compress) on an audio track."),
        ("set_ducking", "Configures sidechain ducking from triggerTrack onto targetTrack."),
        ("estimate_audio_sync", "Estimates audio synchronization offset between two files via cross-correlation."),
        ("set_clip_stabilize", "Enables or configures video stabilization on a clip."),
        ("detect_faces", "Detects faces in a video frame or image via Apple Vision."),
        ("add_blur", "Adds a blurred region overlay onto a clip."),
        ("set_multicam", "Enables or configures multicam angle switching."),
        ("follow_speakers", "Automatically switches camera angles following the active speaker microphone."),
        ("set_camera_layout", "Configures Picture-in-Picture camera layout and framing."),
        ("set_screen_zoom", "Adds or auto-detects screen recording punch-in zooms."),
        ("compose_captions", "Generates timed word-level captions from text or transcript."),
        ("import_srt", "Imports an SRT subtitle file as caption cues."),
        ("export_srt", "Exports captions as SubRip (.srt)."),
        ("export_vtt", "Exports captions as WebVTT (.vtt)."),
        ("list_recipes", "Lists HyperFrames HTML/GSAP motion recipes."),
        ("animate_hyperframe", "Renders an HTML + transparent PNG HyperFrame graphic and inserts it onto V2."),
        ("transcribe_audio", "Transcribes timeline/media audio into timed words."),
        ("detect_fillers", "Detects Turkish and English filler words in transcript."),
        ("detect_retakes", "Detects repeated phrases / false starts in transcript."),
        ("detect_beats", "Detects musical beat transients and adds beat markers."),
        ("translate_captions", "Translates timed captions/lines into a target language."),
        ("synthesize_voiceover", "Synthesizes voiceover audio onto A1 using TTS / macOS voice."),
        ("search_sounds", "Searches the built-in 90+ SFX library."),
        ("place_sound", "Places a built-in sound effect onto track A3 at atS."),
        ("find_shorts", "Finds high-energy vertical Short clip highlight candidates."),
        ("suggest_broll", "Suggests B-roll insertion slots from markers and speech."),
        ("new_sequence", "Creates a new sequence (e.g. Reels 9:16)."),
        ("open_sequence", "Switches active sequence by id."),
        ("save_project", "Saves the active .opn project atomically."),
        ("export_video", "Exports active sequence to MP4 (H.264/HEVC VideoToolbox)."),
        ("export_gif", "Exports an animated GIF preview."),
        ("export_cover", "Extracts a high-res PNG cover frame."),
        ("find_missing_media", "Scans project for missing media assets."),
        ("undo", "Undoes the last timeline operation."),
        ("redo", "Redoes the last undone timeline operation."),
    ];
    specs
        .iter()
        .map(|(name, desc)| {
            json!({
                "name": name,
                "description": desc,
                "inputSchema": { "type": "object", "properties": {} }
            })
        })
        .collect()
}

fn handle_json_rpc_with_handler(req: Value, handler: &McpToolHandler) -> Option<Value> {
    let id = req.get("id").cloned()?;
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let resp = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "openframe-mcp", "version": env!("CARGO_PKG_VERSION") }
            }
        }),
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": mcp_tool_definitions() }
        }),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or(json!({}));
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match handler(tool_name, args) {
                Ok(val) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&val).unwrap_or_default() }],
                        "isError": false
                    }
                }),
                Err(err) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": err }],
                        "isError": true
                    }
                }),
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("Method not found: {method}") }
        }),
    };
    Some(resp)
}

async fn write_http_response(stream: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) {
    let hdr = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: Authorization, Content-Type\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(hdr.as_bytes()).await;
    let _ = stream.write_all(body).await;
}

async fn handle_connection(mut stream: TcpStream, token: String, handler: McpToolHandler) {
    let mut buf = vec![0u8; 65536];
    let n = match stream.read(&mut buf).await {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let raw = String::from_utf8_lossy(&buf[..n]);
    let Some((head, body_part)) = raw.split_once("\r\n\r\n") else {
        return;
    };
    let mut lines = head.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let path = parts.next().unwrap_or("/");

    if method == "OPTIONS" {
        write_http_response(&mut stream, "204 No Content", "text/plain", b"").await;
        return;
    }
    if path == "/health" {
        let b = br#"{"ok":true,"server":"openframe-mcp"}"#;
        write_http_response(&mut stream, "200 OK", "application/json", b).await;
        return;
    }

    let mut auth_ok = false;
    let mut content_len: usize = 0;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            if k.eq_ignore_ascii_case("authorization") {
                if v.trim() == format!("Bearer {token}") {
                    auth_ok = true;
                }
            } else if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
    }
    if !auth_ok {
        write_http_response(&mut stream, "401 Unauthorized", "application/json", br#"{"error":"Unauthorized"}"#).await;
        return;
    }

    if method == "GET" && path == "/sse" {
        let sse_hdr = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nAccess-Control-Allow-Origin: *\r\n\r\nevent: endpoint\ndata: /mcp\n\n";
        let _ = stream.write_all(sse_hdr.as_bytes()).await;
        return;
    }

    if method == "POST" && path.starts_with("/mcp") {
        let mut full_body = body_part.as_bytes().to_vec();
        while full_body.len() < content_len {
            let mut extra = vec![0u8; (content_len - full_body.len()).min(16384)];
            match stream.read(&mut extra).await {
                Ok(0) | Err(_) => break,
                Ok(m) => full_body.extend_from_slice(&extra[..m]),
            }
        }
        let body_str = String::from_utf8_lossy(&full_body);
        match serde_json::from_str::<Value>(body_str.trim()) {
            Ok(rpc) => {
                if let Some(resp) = handle_json_rpc_with_handler(rpc, &handler) {
                    let bytes = serde_json::to_vec(&resp).unwrap_or_default();
                    write_http_response(&mut stream, "200 OK", "application/json", &bytes).await;
                } else {
                    write_http_response(&mut stream, "204 No Content", "application/json", b"").await;
                }
            }
            Err(e) => {
                let err = json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":e.to_string()}});
                write_http_response(&mut stream, "400 Bad Request", "application/json", &serde_json::to_vec(&err).unwrap_or_default()).await;
            }
        }
        return;
    }

    write_http_response(&mut stream, "404 Not Found", "application/json", br#"{"error":"Not Found"}"#).await;
}

/// Starts the local HTTP + SSE MCP server on `127.0.0.1:{cfg.port}` (or ephemeral if `port == 0`)
/// and returns `(actual_port, abort_handle)`.
pub async fn start_mcp_server(
    cfg: &McpConfig,
    handler: McpToolHandler,
) -> std::io::Result<(u16, tokio::task::AbortHandle)> {
    let listener = match TcpListener::bind(("127.0.0.1", cfg.port)).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(("127.0.0.1", 0)).await?,
    };
    let port = listener.local_addr()?.port();
    let token = cfg.token.clone();
    let jh = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let tok = token.clone();
                    let h = handler.clone();
                    tokio::spawn(handle_connection(stream, tok, h));
                }
                Err(_) => break,
            }
        }
    });
    let abort = jh.abort_handle();
    Ok((port, abort))
}

/// Merges Openframe MCP server config safely into Claude Desktop's `claude_desktop_config.json`.
pub fn install_claude_desktop_config(cfg: &McpConfig, port: u16) -> Result<String, String> {
    let Some(base) = dirs::config_dir() else {
        return Err("Cannot resolve user config dir".into());
    };
    let path = base.join("Claude").join("claude_desktop_config.json");
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let mut root: Value = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));
    let servers = root
        .as_object_mut()
        .ok_or_else(|| "Invalid JSON object in claude_desktop_config.json".to_string())?
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "mcpServers must be an object".to_string())?;
    servers.insert(
        "openframe".into(),
        json!({
            "url": format!("http://127.0.0.1:{port}/mcp"),
            "headers": {
                "Authorization": format!("Bearer {}", cfg.token)
            }
        }),
    );
    let data = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    fs::write(&path, data).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

pub fn build_diagnostic_report(app_data_dir: &Path, version: &str) -> Value {
    json!({
        "app": "Openframe",
        "version": version,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "appDataDir": app_data_dir.to_string_lossy(),
        "mcpConfigured": app_data_dir.join("mcp.json").is_file(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mcp_http_server_enforces_bearer_auth_and_serves_tools() {
        let cfg = McpConfig {
            enabled: true,
            port: 0,
            token: "test_secret_token_123".into(),
            actual_port: None,
        };
        let handler: McpToolHandler = Arc::new(|name, args| {
            Ok(json!({ "called": name, "args": args }))
        });
        let (port, abort) = start_mcp_server(&cfg, handler).await.unwrap();

        // 1) /health responds 200 without auth
        let mut s1 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s1.write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").await.unwrap();
        let mut resp1 = String::new();
        s1.read_to_string(&mut resp1).await.unwrap();
        assert!(resp1.contains("200 OK"));
        assert!(resp1.contains("openframe-mcp"));

        // 2) /mcp rejects missing Bearer token with 401
        let mut s2 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s2.write_all(b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\n\r\n{}").await.unwrap();
        let mut resp2 = String::new();
        s2.read_to_string(&mut resp2).await.unwrap();
        assert!(resp2.contains("401 Unauthorized"));

        // 3) /mcp serves tools/call when authorized
        let rpc = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"get_project_info","arguments":{"ok":true}}}"#;
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer test_secret_token_123\r\nContent-Length: {}\r\n\r\n{rpc}",
            rpc.len()
        );
        let mut s3 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s3.write_all(req.as_bytes()).await.unwrap();
        let mut resp3 = String::new();
        s3.read_to_string(&mut resp3).await.unwrap();
        assert!(resp3.contains("200 OK"));
        assert!(resp3.contains("get_project_info"));

        assert!(mcp_tool_definitions().len() >= 64);
        abort.abort();
    }
}
