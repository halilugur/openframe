use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPreset {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub adapter: String,
    #[serde(default, rename = "baseURL")]
    pub base_url: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub key_url: Option<String>,
    #[serde(default)]
    pub capabilities: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawCatalog {
    #[serde(default)]
    providers: Vec<ProviderPreset>,
}

pub fn load_provider_catalog(config_dir: Option<&Path>) -> Vec<ProviderPreset> {
    if let Some(dir) = config_dir {
        let path = dir.join("providers.json");
        if let Ok(text) = fs::read_to_string(path) {
            if let Ok(parsed) = serde_json::from_str::<RawCatalog>(&text) {
                return parsed.providers;
            }
        }
    }
    Vec::new()
}

pub fn list_providers_view(config_dir: Option<&Path>) -> Vec<Value> {
    let mut out = vec![
        serde_json::json!({ "id": "auto", "displayName": "Auto", "kind": "agent" }),
        serde_json::json!({ "id": "claude-code", "displayName": "Claude Code", "kind": "agent" }),
        serde_json::json!({ "id": "codex", "displayName": "Codex", "kind": "agent" }),
    ];
    for p in load_provider_catalog(config_dir) {
        out.push(serde_json::to_value(&p).unwrap_or(Value::Null));
    }
    out.push(serde_json::json!({ "id": "custom", "displayName": "Custom (OpenAI-compatible)", "kind": "custom" }));
    out
}

pub fn models_for_provider(config_dir: Option<&Path>, provider_id: &str) -> Vec<String> {
    load_provider_catalog(config_dir)
        .into_iter()
        .find(|p| p.id == provider_id)
        .map(|p| p.models)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn parses_staged_provider_catalog() {
        let cfg_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources/config");
        let list = load_provider_catalog(Some(&cfg_dir));
        assert!(list.iter().any(|p| p.id == "anthropic"));
        assert!(list.iter().any(|p| p.id == "openai"));
        assert!(list.iter().any(|p| p.id == "gemini"));
    }
}
