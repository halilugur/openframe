use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{ProjectError, Result};
use crate::store::write_json_atomic;

pub const CLOUD_SERVICE_NAMES: &[&str] = &["elevenlabs", "openai", "gemini"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub lang: String,
    pub provider: String,
    pub model: String,
    pub models: HashMap<String, String>,
    #[serde(rename = "baseURLs")]
    pub base_urls: HashMap<String, String>,
    pub thinking: HashMap<String, String>,
    pub playback: String,
    pub bin_view: String,
    pub bin_size: u8,
    #[serde(rename = "cacheGB")]
    pub cache_gb: u32,
    pub music_maker: String,
    pub transcribe: String,
    pub transcribe_service: String,
    pub suggest_cloud: bool,
    pub cloud_agreed: Vec<String>,
    pub cloud_no_ask: Vec<String>,
    pub read_speed: HashMap<String, f64>,
    pub anim_straight: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lang: "auto".to_string(),
            provider: "auto".to_string(),
            model: "claude-opus-5-5".to_string(),
            models: HashMap::new(),
            base_urls: HashMap::new(),
            thinking: HashMap::new(),
            playback: "smooth".to_string(),
            bin_view: "thumbnails".to_string(),
            bin_size: 2,
            cache_gb: 20,
            music_maker: "lyria".to_string(),
            transcribe: "local".to_string(),
            transcribe_service: "auto".to_string(),
            suggest_cloud: true,
            cloud_agreed: Vec::new(),
            cloud_no_ask: Vec::new(),
            read_speed: HashMap::new(),
            anim_straight: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsPatch {
    pub lang: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub models: Option<HashMap<String, String>>,
    #[serde(rename = "baseURLs")]
    pub base_urls: Option<HashMap<String, String>>,
    pub thinking: Option<HashMap<String, String>>,
    pub playback: Option<String>,
    pub bin_view: Option<String>,
    pub bin_size: Option<u8>,
    #[serde(rename = "cacheGB")]
    pub cache_gb: Option<u32>,
    pub music_maker: Option<String>,
    pub transcribe: Option<String>,
    pub transcribe_service: Option<String>,
    pub suggest_cloud: Option<bool>,
    pub cloud_agreed: Option<Vec<String>>,
    pub cloud_no_ask: Option<Vec<String>>,
    pub read_speed: Option<HashMap<String, f64>>,
    pub anim_straight: Option<bool>,
}

fn filter_services(list: Vec<String>) -> Vec<String> {
    CLOUD_SERVICE_NAMES
        .iter()
        .filter(|s| list.iter().any(|x| x == *s))
        .map(|s| (*s).to_string())
        .collect()
}

/// Tolerant loader matching Zod `.catch(default)` semantics in `dist/main/settings.js`.
pub fn load_settings(file: &Path) -> Settings {
    let mut s = Settings::default();
    let Ok(text) = fs::read_to_string(file) else {
        return s;
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) else {
        return s;
    };

    if let Some(Value::String(v)) = map.get("lang") {
        if matches!(v.as_str(), "auto" | "en" | "tr") {
            s.lang = v.clone();
        }
    }
    if let Some(Value::String(v)) = map.get("provider") {
        if v.len() <= 100 {
            s.provider = v.clone();
        }
    }
    if let Some(Value::String(v)) = map.get("model") {
        if !v.is_empty() && v.len() <= 500 {
            s.model = v.clone();
        }
    }
    if let Some(v) = map.get("models") {
        if let Ok(m) = serde_json::from_value::<HashMap<String, String>>(v.clone()) {
            s.models = m;
        }
    }
    if let Some(v) = map.get("baseURLs") {
        if let Ok(m) = serde_json::from_value::<HashMap<String, String>>(v.clone()) {
            s.base_urls = m;
        }
    }
    if let Some(v) = map.get("thinking") {
        if let Ok(m) = serde_json::from_value::<HashMap<String, String>>(v.clone()) {
            if m.values().all(|x| matches!(x.as_str(), "off" | "on")) {
                s.thinking = m;
            }
        }
    }
    if let Some(Value::String(v)) = map.get("playback") {
        if matches!(v.as_str(), "smooth" | "full") {
            s.playback = v.clone();
        }
    }
    if let Some(Value::String(v)) = map.get("binView") {
        if matches!(v.as_str(), "thumbnails" | "list") {
            s.bin_view = v.clone();
        }
    }
    if let Some(Value::Number(n)) = map.get("binSize") {
        if let Some(v) = n.as_u64() {
            if matches!(v, 1 | 2 | 3) {
                s.bin_size = v as u8;
            }
        }
    }
    if let Some(Value::Number(n)) = map.get("cacheGB") {
        if let Some(v) = n.as_u64() {
            if (1..=2000).contains(&v) {
                s.cache_gb = v as u32;
            }
        }
    }
    if let Some(Value::String(v)) = map.get("musicMaker") {
        if matches!(v.as_str(), "lyria" | "elevenlabs") {
            s.music_maker = v.clone();
        }
    }
    if let Some(Value::String(v)) = map.get("transcribe") {
        if matches!(v.as_str(), "local" | "cloud") {
            s.transcribe = v.clone();
        }
    }
    if let Some(Value::String(v)) = map.get("transcribeService") {
        if v == "auto" || CLOUD_SERVICE_NAMES.contains(&v.as_str()) {
            s.transcribe_service = v.clone();
        }
    }
    if let Some(Value::Bool(v)) = map.get("suggestCloud") {
        s.suggest_cloud = *v;
    }
    if let Some(v) = map.get("cloudAgreed") {
        if let Ok(list) = serde_json::from_value::<Vec<String>>(v.clone()) {
            s.cloud_agreed = filter_services(list);
        }
    }
    if let Some(v) = map.get("cloudNoAsk") {
        if let Ok(list) = serde_json::from_value::<Vec<String>>(v.clone()) {
            s.cloud_no_ask = filter_services(list);
        }
    }
    if let Some(v) = map.get("readSpeed") {
        if let Ok(m) = serde_json::from_value::<HashMap<String, f64>>(v.clone()) {
            if m.values().all(|x| x.is_finite() && *x > 0.0) {
                s.read_speed = m;
            }
        }
    }
    if let Some(Value::Bool(v)) = map.get("animStraight") {
        s.anim_straight = *v;
    }
    s
}

/// Validates a strict patch and persists the updated settings atomically.
pub fn save_settings(file: &Path, patch: SettingsPatch) -> Result<Settings> {
    let mut s = load_settings(file);

    if let Some(lang) = patch.lang {
        if !matches!(lang.as_str(), "auto" | "en" | "tr") {
            return Err(ProjectError::Validation("Invalid lang".into()));
        }
        s.lang = lang;
    }
    if let Some(provider) = patch.provider {
        if provider.len() > 100 {
            return Err(ProjectError::Validation("provider too long".into()));
        }
        s.provider = provider;
    }
    if let Some(model) = patch.model {
        if model.is_empty() || model.len() > 500 {
            return Err(ProjectError::Validation("Invalid model".into()));
        }
        s.model = model;
    }
    if let Some(models) = patch.models {
        s.models = models;
    }
    if let Some(base_urls) = patch.base_urls {
        s.base_urls = base_urls;
    }
    if let Some(thinking) = patch.thinking {
        if !thinking.values().all(|v| matches!(v.as_str(), "off" | "on")) {
            return Err(ProjectError::Validation("Invalid thinking value".into()));
        }
        s.thinking = thinking;
    }
    if let Some(playback) = patch.playback {
        if !matches!(playback.as_str(), "smooth" | "full") {
            return Err(ProjectError::Validation("Invalid playback".into()));
        }
        s.playback = playback;
    }
    if let Some(bin_view) = patch.bin_view {
        if !matches!(bin_view.as_str(), "thumbnails" | "list") {
            return Err(ProjectError::Validation("Invalid binView".into()));
        }
        s.bin_view = bin_view;
    }
    if let Some(bin_size) = patch.bin_size {
        if !matches!(bin_size, 1 | 2 | 3) {
            return Err(ProjectError::Validation("Invalid binSize".into()));
        }
        s.bin_size = bin_size;
    }
    if let Some(cache_gb) = patch.cache_gb {
        if !(1..=2000).contains(&cache_gb) {
            return Err(ProjectError::Validation("Invalid cacheGB".into()));
        }
        s.cache_gb = cache_gb;
    }
    if let Some(mm) = patch.music_maker {
        if !matches!(mm.as_str(), "lyria" | "elevenlabs") {
            return Err(ProjectError::Validation("Invalid musicMaker".into()));
        }
        s.music_maker = mm;
    }
    if let Some(tr) = patch.transcribe {
        if !matches!(tr.as_str(), "local" | "cloud") {
            return Err(ProjectError::Validation("Invalid transcribe".into()));
        }
        s.transcribe = tr;
    }
    if let Some(ts) = patch.transcribe_service {
        if ts != "auto" && !CLOUD_SERVICE_NAMES.contains(&ts.as_str()) {
            return Err(ProjectError::Validation("Invalid transcribeService".into()));
        }
        s.transcribe_service = ts;
    }
    if let Some(sc) = patch.suggest_cloud {
        s.suggest_cloud = sc;
    }
    if let Some(ca) = patch.cloud_agreed {
        if !ca.iter().all(|x| CLOUD_SERVICE_NAMES.contains(&x.as_str())) {
            return Err(ProjectError::Validation("Invalid cloudAgreed".into()));
        }
        s.cloud_agreed = filter_services(ca);
    }
    if let Some(cn) = patch.cloud_no_ask {
        if !cn.iter().all(|x| CLOUD_SERVICE_NAMES.contains(&x.as_str())) {
            return Err(ProjectError::Validation("Invalid cloudNoAsk".into()));
        }
        s.cloud_no_ask = filter_services(cn);
    }
    if let Some(rs) = patch.read_speed {
        if !rs.values().all(|x| x.is_finite() && *x > 0.0) {
            return Err(ProjectError::Validation("Invalid readSpeed".into()));
        }
        s.read_speed = rs;
    }
    if let Some(as_) = patch.anim_straight {
        s.anim_straight = as_;
    }

    write_json_atomic(file, &s)?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerant_load_and_strict_patch() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.json");
        fs::write(&file, r#"{"lang":"zz","cacheGB":99999,"binSize":3}"#).unwrap();
        let loaded = load_settings(&file);
        assert_eq!(loaded.lang, "auto");
        assert_eq!(loaded.cache_gb, 20);
        assert_eq!(loaded.bin_size, 3);

        let err = save_settings(
            &file,
            SettingsPatch {
                cache_gb: Some(5000),
                ..Default::default()
            },
        );
        assert!(err.is_err());

        let ok = save_settings(
            &file,
            SettingsPatch {
                lang: Some("tr".into()),
                cache_gb: Some(40),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(ok.lang, "tr");
        assert_eq!(ok.cache_gb, 40);
    }
}
