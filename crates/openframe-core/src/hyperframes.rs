use std::fs;
use std::path::Path;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;

use crate::bundle::BundledTools;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipeInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimationDraft {
    pub id: String,
    pub recipe: String,
    pub prompt: String,
    pub duration_s: f64,
    pub html_path: String,
    pub preview_png: String,
    #[serde(default)]
    pub images: Vec<Value>,
    #[serde(default)]
    pub note: String,
}

/// Lists all staged HyperFrames HTML/GSAP animation recipes under `resources/recipes/`.
pub fn list_recipes(tools: &BundledTools) -> Vec<RecipeInfo> {
    let Some(dir) = &tools.recipes_dir else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let id = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let recipe_json = path.join("recipe.json");
        if !recipe_json.is_file() {
            continue;
        }
        let meta = fs::read_to_string(&recipe_json)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
        let name = meta
            .as_ref()
            .and_then(|v| v.get("name").and_then(|n| n.as_str()))
            .unwrap_or(&id)
            .to_string();
        let description = meta
            .as_ref()
            .and_then(|v| v.get("description").and_then(|d| d.as_str()))
            .unwrap_or("HyperFrames motion recipe")
            .to_string();
        out.push(RecipeInfo {
            id,
            name,
            description,
            dir: path.to_string_lossy().into_owned(),
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Builds a standalone animated HTML5/CSS HyperFrame card for motion overlays or stage previews.
pub fn build_hyperframe_html(recipe: &str, title: &str, subtitle: &str, accent_hex: &str) -> String {
    let accent = if accent_hex.starts_with('#') {
        accent_hex
    } else {
        "#e69156"
    };
    let esc_title = title.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let esc_sub = subtitle.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<!doctype html>
<html><head><meta charset="utf-8"><style>
html,body{{margin:0;width:100%;height:100%;background:transparent;display:flex;align-items:flex-end;justify-content:flex-start;padding:72px;box-sizing:border-box;font-family:-apple-system,BlinkMacSystemFont,'SF Pro Display',sans-serif;}}
.card{{background:rgba(10,14,22,0.82);backdrop-filter:blur(18px);border:1.5px solid {accent};border-left:7px solid {accent};border-radius:16px;padding:24px 34px;max-width:860px;box-shadow:0 24px 60px rgba(0,0,0,0.45);animation:enter .65s cubic-bezier(.16,1,.3,1) both;}}
.eyebrow{{font-size:13px;font-weight:700;letter-spacing:.14em;text-transform:uppercase;color:{accent};margin-bottom:8px;}}
.title{{font-size:44px;font-weight:800;line-height:1.12;color:#f8fafc;margin:0;}}
.sub{{font-size:21px;font-weight:500;color:#cbd5e1;margin-top:10px;}}
@keyframes enter{{from{{opacity:0;transform:translateY(28px) scale(.97)}}to{{opacity:1;transform:none}}}}
</style></head><body>
<div class="card" data-recipe="{recipe}">
  <div class="eyebrow">OPENFRAME • {recipe}</div>
  <h1 class="title">{esc_title}</h1>
  <div class="sub">{esc_sub}</div>
</div>
</body></html>"#
    )
}

/// Renders a crisp transparent 1920x1080 RGBA overlay PNG for a HyperFrame card via macOS CoreGraphics (`swift`).
pub async fn render_hyperframe_card(
    title: &str,
    subtitle: &str,
    recipe: &str,
    accent_hex: &str,
    out_png: &Path,
) -> Result<(), String> {
    if let Some(p) = out_png.parent() {
        let _ = fs::create_dir_all(p);
    }
    let swift_src = r#"
import Foundation
import AppKit
import CoreGraphics

let args = CommandLine.arguments
guard args.count >= 6 else { exit(1) }
let titleStr = args[1]
let subStr = args[2]
let recipeStr = args[3].uppercased()
let outPath = args[5]

let W = 1920
let H = 1080
let colorSpace = CGColorSpaceCreateDeviceRGB()
guard let ctx = CGContext(
    data: nil, width: W, height: H, bitsPerComponent: 8, bytesPerRow: W * 4,
    space: colorSpace, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
) else { exit(2) }

let nsCtx = NSGraphicsContext(cgContext: ctx, flipped: false)
NSGraphicsContext.current = nsCtx

let cardRect = NSRect(x: 96, y: 112, width: 980, height: 220)
let path = NSBezierPath(roundedRect: cardRect, xRadius: 20, yRadius: 20)
NSColor(red: 0.04, green: 0.06, blue: 0.10, alpha: 0.84).setFill()
path.fill()
NSColor(red: 0.90, green: 0.57, blue: 0.34, alpha: 0.95).setStroke()
path.lineWidth = 3.0
path.stroke()

let accentBar = NSBezierPath(roundedRect: NSRect(x: 96, y: 112, width: 10, height: 220), xRadius: 5, yRadius: 5)
NSColor(red: 0.90, green: 0.57, blue: 0.34, alpha: 1.0).setFill()
accentBar.fill()

let eyAttr: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 18, weight: .bold),
    .foregroundColor: NSColor(red: 0.90, green: 0.57, blue: 0.34, alpha: 1.0)
]
(recipeStr as NSString).draw(at: NSPoint(x: 138, y: 282), withAttributes: eyAttr)

let tAttr: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 48, weight: .heavy),
    .foregroundColor: NSColor(white: 0.98, alpha: 1.0)
]
(titleStr as NSString).draw(at: NSPoint(x: 138, y: 205), withAttributes: tAttr)

let sAttr: [NSAttributedString.Key: Any] = [
    .font: NSFont.systemFont(ofSize: 24, weight: .medium),
    .foregroundColor: NSColor(white: 0.82, alpha: 1.0)
]
(subStr as NSString).draw(at: NSPoint(x: 138, y: 150), withAttributes: sAttr)

NSGraphicsContext.current = nil
guard let cgImg = ctx.makeImage() else { exit(3) }
let rep = NSBitmapImageRep(cgImage: cgImg)
guard let pngData = rep.representation(using: .png, properties: [:]) else { exit(4) }
try? pngData.write(to: URL(fileURLWithPath: outPath))
"#;

    let tmp_swift = std::env::temp_dir().join(format!("of_hf_{}.swift", std::process::id()));
    fs::write(&tmp_swift, swift_src).map_err(|e| e.to_string())?;
    let out = Command::new("/usr/bin/swift")
        .arg(&tmp_swift)
        .arg(title)
        .arg(subtitle)
        .arg(recipe)
        .arg(accent_hex)
        .arg(out_png)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Failed to render HyperFrame PNG: {e}"))?;
    let _ = fs::remove_file(&tmp_swift);
    if !out.status.success() || !out_png.exists() {
        return Err(format!(
            "HyperFrame render failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

/// Renders an interactive `openframe-cap://` HTML preview page for live animated captions.
pub fn render_caption_stage_html(look_id: &str, text: &str, accent_hex: &str) -> String {
    let escaped_text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let accent = if accent_hex.starts_with('#') {
        accent_hex
    } else {
        "#e69156"
    };
    format!(
        r#"<!doctype html>
<html><head><meta charset="utf-8"><style>
body{{margin:0;background:transparent;display:flex;align-items:center;justify-content:center;height:100vh;font-family:-apple-system,BlinkMacSystemFont,sans-serif;}}
.cap{{padding:10px 22px;border-radius:12px;background:rgba(12,16,24,.78);color:#f8fafc;border:1px solid {accent};font-size:28px;font-weight:600;letter-spacing:.02em;animation:rise .45s cubic-bezier(.16,1,.3,1);}}
@keyframes rise{{from{{opacity:0;transform:translateY(14px);filter:blur(4px)}}to{{opacity:1;transform:none;filter:none}}}}
</style></head><body><div class="cap" data-look="{look_id}">{escaped_text}</div></body></html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_hyperframe_html_stage() {
        let html = build_hyperframe_html("callout-list", "Openframe Stüdyo", "60 FPS Motor", "#e69156");
        assert!(html.contains("Openframe Stüdyo"));
        assert!(html.contains("callout-list"));
    }
}
