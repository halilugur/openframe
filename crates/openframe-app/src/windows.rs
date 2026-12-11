use serde_json::{json, Value};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

const PRELOAD_JS: &str = include_str!("preload.js");

/// Dispatches an event payload to `window.openframe.onEvent` listeners on all open windows.
pub fn emit_app_event(app: &AppHandle, payload: &Value) {
    let Ok(serialized) = serde_json::to_string(payload) else {
        return;
    };
    let script = format!("window.__openframeDispatch && window.__openframeDispatch({serialized});");
    for (_label, win) in app.webview_windows() {
        let _ = win.eval(&script);
    }
}

pub fn emit_view_update(app: &AppHandle, view: &Value, whole: bool) {
    if view.is_null() {
        return;
    }
    let state = app.state::<crate::state::AppState>();
    let mut sender = state.view_sender.lock().unwrap();
    let change = if whole {
        sender.whole(view)
    } else {
        sender.next(view)
    };
    drop(sender);
    if let Ok(val) = serde_json::to_value(change) {
        emit_app_event(app, &val);
    }
}

pub fn open_secondary_window(
    app: &AppHandle,
    label: &str,
    title: &str,
    hash: &str,
    query: Option<&str>,
    width: f64,
    height: f64,
) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window(label) {
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }
    let url_str = match query {
        Some(q) if !q.is_empty() => format!("index.html?{q}#{hash}"),
        _ => format!("index.html#{hash}"),
    };
    WebviewWindowBuilder::new(app, label, WebviewUrl::App(url_str.into()))
        .title(title)
        .inner_size(width, height)
        .initialization_script(PRELOAD_JS)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn close_secondary_window(app: &AppHandle, label: &str) {
    if let Some(win) = app.get_webview_window(label) {
        let _ = win.close();
    }
}

pub fn open_start_window(app: &AppHandle, has_project: bool, lang: &str) -> Result<(), String> {
    let q = format!(
        "lang={}&project={}",
        lang,
        if has_project { "1" } else { "0" }
    );
    open_secondary_window(app, "start", "Openframe", "start", Some(&q), 820.0, 560.0)
}

pub fn open_mirror_window(app: &AppHandle) -> Result<(), String> {
    open_secondary_window(app, "mirror", "Openframe Viewer", "mirror", None, 1280.0, 720.0)?;
    emit_app_event(app, &json!({ "type": "mirror", "open": true }));
    Ok(())
}

pub fn close_mirror_window(app: &AppHandle) {
    close_secondary_window(app, "mirror");
    emit_app_event(app, &json!({ "type": "mirror", "open": false }));
}

pub fn open_recbar_window(app: &AppHandle, lang: &str) -> Result<(), String> {
    let q = format!("lang={lang}");
    open_secondary_window(app, "recbar", "Openframe Recorder", "recbar", Some(&q), 480.0, 96.0)
}
