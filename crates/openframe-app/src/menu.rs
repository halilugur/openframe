use serde_json::json;
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Wry};

use crate::windows::{emit_app_event, open_start_window};

pub fn build_app_menu(app: &AppHandle, lang: &str) -> tauri::Result<Menu<Wry>> {
    let tr = lang == "tr";

    let app_sub = SubmenuBuilder::new(app, "Openframe")
        .about(None)
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;

    let file_new = MenuItemBuilder::with_id("file:new", if tr { "Yeni Proje" } else { "New Project" })
        .accelerator("CmdOrCtrl+N")
        .build(app)?;
    let file_open = MenuItemBuilder::with_id("file:open", if tr { "Proje Aç..." } else { "Open Project..." })
        .accelerator("CmdOrCtrl+O")
        .build(app)?;
    let file_save = MenuItemBuilder::with_id("file:save", if tr { "Kaydet" } else { "Save" })
        .accelerator("CmdOrCtrl+S")
        .build(app)?;
    let file_save_as = MenuItemBuilder::with_id("file:saveAs", if tr { "Farklı Kaydet..." } else { "Save As..." })
        .accelerator("CmdOrCtrl+Shift+S")
        .build(app)?;
    let file_start = MenuItemBuilder::with_id("file:start", if tr { "Başlangıç Penceresi" } else { "Start Window" })
        .build(app)?;
    let file_close = MenuItemBuilder::with_id("file:close", if tr { "Projeyi Kapat" } else { "Close Project" })
        .accelerator("CmdOrCtrl+W")
        .build(app)?;

    let file_sub = SubmenuBuilder::new(app, if tr { "Dosya" } else { "File" })
        .item(&file_new)
        .item(&file_open)
        .separator()
        .item(&file_save)
        .item(&file_save_as)
        .separator()
        .item(&file_start)
        .item(&file_close)
        .build()?;

    let edit_undo = MenuItemBuilder::with_id("edit:undo", if tr { "Geri Al" } else { "Undo" })
        .accelerator("CmdOrCtrl+Z")
        .build(app)?;
    let edit_redo = MenuItemBuilder::with_id("edit:redo", if tr { "Yinele" } else { "Redo" })
        .accelerator("CmdOrCtrl+Shift+Z")
        .build(app)?;
    let edit_razor = MenuItemBuilder::with_id("edit:razor", if tr { "Böl (Jilet)" } else { "Split at Playhead" })
        .accelerator("CmdOrCtrl+B")
        .build(app)?;

    let edit_sub = SubmenuBuilder::new(app, if tr { "Düzenle" } else { "Edit" })
        .item(&edit_undo)
        .item(&edit_redo)
        .separator()
        .item(&PredefinedMenuItem::cut(app, None)?)
        .item(&PredefinedMenuItem::copy(app, None)?)
        .item(&PredefinedMenuItem::paste(app, None)?)
        .item(&PredefinedMenuItem::select_all(app, None)?)
        .separator()
        .item(&edit_razor)
        .build()?;

    let view_snapping = MenuItemBuilder::with_id("view:snapping", if tr { "Mıknatıs" } else { "Snapping" })
        .build(app)?;
    let view_loop = MenuItemBuilder::with_id("view:loop", if tr { "Döngü" } else { "Loop" })
        .build(app)?;
    let view_guides = MenuItemBuilder::with_id("view:guides", if tr { "Kılavuzlar" } else { "Guides" })
        .build(app)?;

    let view_sub = SubmenuBuilder::new(app, if tr { "Görünüm" } else { "View" })
        .item(&view_snapping)
        .item(&view_loop)
        .item(&view_guides)
        .separator()
        .fullscreen()
        .build()?;

    let ws_reset = MenuItemBuilder::with_id("workspace:reset", if tr { "Çalışma Alanını Sıfırla" } else { "Reset Workspace" })
        .build(app)?;
    let ws_sub = SubmenuBuilder::new(app, if tr { "Çalışma Alanı" } else { "Workspace" })
        .item(&ws_reset)
        .build()?;

    let help_report = MenuItemBuilder::with_id("help:report", if tr { "Sorun Bildir..." } else { "Report an Issue..." })
        .build(app)?;
    let help_update = MenuItemBuilder::with_id("help:update", if tr { "Güncellemeleri Denetle..." } else { "Check for Updates..." })
        .build(app)?;
    let help_sub = SubmenuBuilder::new(app, if tr { "Yardım" } else { "Help" })
        .item(&help_report)
        .item(&help_update)
        .build()?;

    MenuBuilder::new(app)
        .item(&app_sub)
        .item(&file_sub)
        .item(&edit_sub)
        .item(&view_sub)
        .item(&ws_sub)
        .item(&help_sub)
        .build()
}

pub fn handle_menu_event(app: &AppHandle, id: &str, has_project: bool, lang: &str) {
    match id {
        "file:new" => emit_app_event(app, &json!({ "type": "fileMenu", "action": "new" })),
        "file:open" => emit_app_event(app, &json!({ "type": "fileMenu", "action": "open" })),
        "file:save" => emit_app_event(app, &json!({ "type": "fileMenu", "action": "save" })),
        "file:saveAs" => emit_app_event(app, &json!({ "type": "fileMenu", "action": "saveAs" })),
        "file:close" => emit_app_event(app, &json!({ "type": "fileMenu", "action": "close" })),
        "file:start" => {
            let _ = open_start_window(app, has_project, lang);
        }
        "edit:undo" => emit_app_event(app, &json!({ "type": "editMenu", "command": "undo" })),
        "edit:redo" => emit_app_event(app, &json!({ "type": "editMenu", "command": "redo" })),
        "edit:razor" => emit_app_event(app, &json!({ "type": "editMenu", "command": "razor" })),
        "view:snapping" => emit_app_event(app, &json!({ "type": "editMenu", "command": "snapping" })),
        "view:loop" => emit_app_event(app, &json!({ "type": "editMenu", "command": "loop" })),
        "view:guides" => emit_app_event(app, &json!({ "type": "editMenu", "command": "guides" })),
        "workspace:reset" => emit_app_event(app, &json!({ "type": "workspaceMenu", "action": "reset" })),
        "help:report" => emit_app_event(app, &json!({ "type": "reportAsk" })),
        "help:update" => emit_app_event(app, &json!({ "type": "updateAsk" })),
        _ => {}
    }
}
