#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc;
mod ipc_ext;
mod menu;
mod state;
mod windows;

use std::path::PathBuf;

use tauri::http::{HeaderName, HeaderValue, Response as HttpResponse, StatusCode};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

use openframe_core::{
    handle_app_asset_request, handle_caption_request, handle_media_request, ProtocolResponse,
    APP_SCHEME, CAPTION_SCHEME, MEDIA_PATH,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use openframe_mcp::{load_mcp_config, run_stdio, start_mcp_server, wants_mcp_stdio, McpToolHandler};
use openframe_project::load_settings;

use crate::menu::{build_app_menu, handle_menu_event};
use crate::state::AppState;

const PRELOAD_JS: &str = include_str!("preload.js");

fn resolve_app_data_dir() -> PathBuf {
    let base = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("Openframe")
}

fn resolve_resources_and_renderer(app: &tauri::App) -> (Option<PathBuf>, PathBuf) {
    let res_dir = app
        .path()
        .resource_dir()
        .ok()
        .filter(|p| p.join("config").is_dir() || p.join("styles").is_dir())
        .or_else(|| {
            let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../resources");
            dev.is_dir().then_some(dev)
        });

    let renderer_dir = app
        .path()
        .resource_dir()
        .ok()
        .map(|p| p.join("ui"))
        .filter(|p| p.join("index.html").is_file())
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/ui")
        });

    (res_dir, renderer_dir)
}

fn to_http_response(resp: ProtocolResponse) -> HttpResponse<Vec<u8>> {
    let mut builder = HttpResponse::builder()
        .status(StatusCode::from_u16(resp.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR));
    for (k, v) in resp.headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            builder = builder.header(name, val);
        }
    }
    builder.body(resp.body).unwrap_or_else(|_| {
        HttpResponse::builder()
            .status(500)
            .body(Vec::new())
            .unwrap()
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if wants_mcp_stdio(&args) {
        if let Err(err) = run_stdio() {
            eprintln!("Openframe MCP stdio bridge failed: {err}");
            std::process::exit(1);
        }
        return;
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol(APP_SCHEME, |ctx, req, responder| {
            let state = ctx.app_handle().state::<AppState>();
            let media_access = state.media_access.clone();
            let renderer_dir = state.renderer_dir.clone();
            let uri = req.uri().to_string();
            let path = req.uri().path().to_string();
            let method = req.method().as_str().to_string();
            let range_hdr = req
                .headers()
                .get("range")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let if_none_match = req
                .headers()
                .get("if-none-match")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);

            tauri::async_runtime::spawn_blocking(move || {
                let resp = if path.starts_with(MEDIA_PATH) {
                    handle_media_request(
                        &uri,
                        &method,
                        range_hdr.as_deref(),
                        if_none_match.as_deref(),
                        &media_access,
                    )
                } else {
                    handle_app_asset_request(&path, &renderer_dir)
                };
                responder.respond(to_http_response(resp));
            });
        })
        .register_uri_scheme_protocol(CAPTION_SCHEME, |ctx, req| {
            let state = ctx.app_handle().state::<AppState>();
            let resp = handle_caption_request(&req.uri().to_string(), &state.app_data_dir);
            to_http_response(resp)
        })
        .invoke_handler(tauri::generate_handler![ipc::openframe_invoke])
        .setup(|app| {
            let app_data_dir = resolve_app_data_dir();
            let _ = std::fs::create_dir_all(&app_data_dir);
            let (resources_dir, renderer_dir) = resolve_resources_and_renderer(app);

            let state = AppState::new(app_data_dir, resources_dir, renderer_dir);
            let settings = load_settings(&state.settings_file());
            let lang = if settings.lang == "tr" { "tr" } else { "en" };
            let mcp_cfg = load_mcp_config(&state.mcp_file());
            let mcp_running = state.mcp_running.clone();
            let mcp_port = state.mcp_port.clone();

            app.manage(state);

            if mcp_cfg.enabled {
                let h_app = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let handler: McpToolHandler = Arc::new(move |name, args| {
                        let st = h_app.state::<AppState>();
                        st.dispatch_mcp_tool(name, args)
                    });
                    if let Ok((port, _abort)) = start_mcp_server(&mcp_cfg, handler).await {
                        mcp_port.store(port, Ordering::Relaxed);
                        mcp_running.store(true, Ordering::Relaxed);
                        tracing::info!(port, "Openframe MCP HTTP/SSE server listening");
                    }
                });
            }

            if let Ok(menu) = build_app_menu(app.handle(), lang) {
                let _ = app.set_menu(menu);
            }

            let handle = app.handle().clone();
            app.on_menu_event(move |app_handle, event| {
                let st = app_handle.state::<AppState>();
                let has_project = st.session.lock().unwrap().is_some();
                let s = load_settings(&st.settings_file());
                let l = if s.lang == "tr" { "tr" } else { "en" };
                handle_menu_event(app_handle, event.id().as_ref(), has_project, l);
            });

            WebviewWindowBuilder::new(&handle, "main", WebviewUrl::App("index.html".into()))
                .title("Openframe")
                .inner_size(1440.0, 900.0)
                .min_inner_size(960.0, 600.0)
                .resizable(true)
                .initialization_script(PRELOAD_JS)
                .build()?;

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Openframe");
}
