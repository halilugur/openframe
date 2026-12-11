use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleCatalogItem {
    pub id: String,
    pub category: String,
    pub mood: Vec<String>,
    pub palette: String,
    #[serde(rename = "use")]
    pub use_cases: Vec<String>,
    #[serde(default)]
    pub new: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct RawStyleEntry {
    category: String,
    #[serde(default)]
    mood: Vec<String>,
    #[serde(default)]
    palette: String,
    #[serde(default, rename = "use")]
    use_cases: Vec<String>,
    #[serde(default)]
    new: bool,
}

pub fn load_styles_catalog(styles_dir: Option<&Path>) -> Vec<StyleCatalogItem> {
    let Some(dir) = styles_dir else {
        return Vec::new();
    };
    let path = dir.join("catalog.json");
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(map) = serde_json::from_str::<BTreeMap<String, RawStyleEntry>>(&text) else {
        return Vec::new();
    };
    map.into_iter()
        .map(|(id, e)| StyleCatalogItem {
            id,
            category: e.category,
            mood: e.mood,
            palette: e.palette,
            use_cases: e.use_cases,
            new: e.new,
        })
        .collect()
}

pub fn caption_looks() -> Vec<Value> {
    vec![
        json!({
            "id": "kil-lacivert",
            "name": { "en": "Kil Navy", "tr": "Kil Lacivert" },
            "colors": { "text": "#efe8dd", "accent": "#d9875f", "box": "#1c2537" },
            "hasBox": true
        }),
        json!({
            "id": "loud",
            "name": { "en": "Loud", "tr": "Loud" },
            "colors": { "text": "#ffffff", "accent": "#ffd23f" },
            "hasBox": false
        }),
        json!({
            "id": "dinamik",
            "name": { "en": "Dynamic", "tr": "Dinamik" },
            "colors": { "text": "#ffffff", "accent": "#ffffff", "box": "#000000" },
            "hasBox": true
        }),
        json!({
            "id": "hap",
            "name": { "en": "Pill", "tr": "Hap" },
            "colors": { "text": "#ffffff", "accent": "#ff5a5f", "box": "#ff5a5f" },
            "hasBox": true
        }),
        json!({
            "id": "karaoke",
            "name": { "en": "Karaoke", "tr": "Karaoke" },
            "colors": { "text": "#ffffff", "accent": "#7be0ff" },
            "hasBox": false
        }),
        json!({
            "id": "daktilo",
            "name": { "en": "Typewriter", "tr": "Daktilo" },
            "colors": { "text": "#f4f1ea", "accent": "#f4f1ea", "box": "rgba(10,12,16,0.7)" },
            "hasBox": true
        }),
        json!({
            "id": "sakin",
            "name": { "en": "Calm", "tr": "Sakin" },
            "colors": { "text": "#e4e1da", "accent": "#e4e1da" },
            "hasBox": false
        }),
        json!({
            "id": "bant",
            "name": { "en": "Band", "tr": "Bant" },
            "colors": { "text": "#ffffff", "accent": "#ffffff", "box": "rgba(10,12,16,0.62)" },
            "hasBox": true
        }),
        json!({
            "id": "editoryal",
            "name": { "en": "Editorial", "tr": "Editoryal" },
            "colors": { "text": "#ffffff", "accent": "#e8c58a" },
            "hasBox": false
        }),
    ]
}

pub fn load_sounds_view(sounds_dir: Option<&Path>) -> Value {
    let mut sounds = Vec::new();
    let mut pack = "none";
    if let Some(dir) = sounds_dir {
        let builtin = dir.join("builtin");
        if builtin.is_dir() {
            pack = "builtin";
            if let Ok(entries) = fs::read_dir(&builtin) {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.is_file() {
                        let name = p
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default()
                            .to_string();
                        sounds.push(json!({
                            "id": name,
                            "name": name,
                            "category": "builtin",
                            "path": p.to_string_lossy(),
                        }));
                    }
                }
            }
        }
    }
    json!({ "sounds": sounds, "pack": pack })
}

pub fn load_transcribe_engines(config_dir: Option<&Path>) -> Option<Value> {
    let path = config_dir?.join("transcribe-engines.json");
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn parses_staged_styles_catalog() {
        let styles_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources/styles");
        let list = load_styles_catalog(Some(&styles_dir));
        assert!(list.len() >= 100, "expected 100+ styles, got {}", list.len());
        assert!(list.iter().any(|s| s.id == "kil-lacivert" || s.id == "beyaz-tahta"));
    }
}
