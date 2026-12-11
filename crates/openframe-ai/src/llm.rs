use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::Command;

use crate::keys::KeyStore;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmRequest {
    pub provider: String,
    pub model: String,
    pub system: Option<String>,
    pub messages: Vec<ChatMessage>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmResponse {
    pub provider: String,
    pub model: String,
    pub text: String,
}

async fn curl_json(url: &str, headers: &[(&str, String)], body: &Value, timeout_s: u32) -> Result<Value, String> {
    let payload = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--max-time", &timeout_s.to_string(), "-X", "POST", url]);
    cmd.args(["-H", "Content-Type: application/json"]);
    for (k, v) in headers {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    cmd.args(["-d", &payload]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    let out = cmd
        .output()
        .await
        .map_err(|e| format!("Failed to invoke curl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "HTTP request failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| {
        format!(
            "Invalid JSON response ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

/// Calls Anthropic, OpenAI-compatible (OpenAI/OpenRouter/xAI/Ollama/LM Studio), or Gemini HTTP endpoints.
pub async fn call_llm(req: &LlmRequest, keys: &dyn KeyStore) -> Result<LlmResponse, String> {
    let prov = req.provider.to_ascii_lowercase();
    let max_tok = req.max_tokens.unwrap_or(1024);

    match prov.as_str() {
        "anthropic" => {
            let key = keys
                .get("anthropic")
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Anthropic API key not set in Keychain".to_string())?;
            let model = if req.model.is_empty() {
                "claude-sonnet-4-20250514"
            } else {
                &req.model
            };
            let body = json!({
                "model": model,
                "max_tokens": max_tok,
                "system": req.system.as_deref().unwrap_or("You are Openframe video editing assistant."),
                "messages": req.messages.iter().map(|m| json!({"role": m.role, "content": m.content})).collect::<Vec<_>>()
            });
            let v = curl_json(
                "https://api.anthropic.com/v1/messages",
                &[("x-api-key", key), ("anthropic-version", "2023-06-01".into())],
                &body,
                45,
            )
            .await?;
            let text = v["content"][0]["text"]
                .as_str()
                .ok_or_else(|| format!("Unexpected Anthropic response: {v}"))?
                .to_string();
            Ok(LlmResponse {
                provider: prov,
                model: model.to_string(),
                text,
            })
        }
        "gemini" => {
            let key = keys
                .get("gemini")
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Gemini API key not set in Keychain".to_string())?;
            let model = if req.model.is_empty() {
                "gemini-2.5-flash"
            } else {
                &req.model
            };
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={key}"
            );
            let combined = req
                .messages
                .iter()
                .map(|m| format!("{}: {}", m.role, m.content))
                .collect::<Vec<_>>()
                .join("\n");
            let body = json!({
                "contents": [{ "parts": [{ "text": combined }] }],
                "generationConfig": { "maxOutputTokens": max_tok }
            });
            let v = curl_json(&url, &[], &body, 45).await?;
            let text = v["candidates"][0]["content"]["parts"][0]["text"]
                .as_str()
                .ok_or_else(|| format!("Unexpected Gemini response: {v}"))?
                .to_string();
            Ok(LlmResponse {
                provider: prov,
                model: model.to_string(),
                text,
            })
        }
        "ollama" | "lmstudio" => {
            let (url, default_model) = if prov == "ollama" {
                ("http://127.0.0.1:11434/v1/chat/completions", "llama3.2")
            } else {
                ("http://127.0.0.1:1234/v1/chat/completions", "local-model")
            };
            let model = if req.model.is_empty() { default_model } else { &req.model };
            let body = json!({
                "model": model,
                "max_tokens": max_tok,
                "messages": req.messages
            });
            let v = curl_json(url, &[], &body, 30).await?;
            let text = v["choices"][0]["message"]["content"]
                .as_str()
                .ok_or_else(|| format!("Unexpected local LLM response: {v}"))?
                .to_string();
            Ok(LlmResponse {
                provider: prov,
                model: model.to_string(),
                text,
            })
        }
        _ => {
            // OpenAI-compatible (openai, openrouter, xai, minimax, zai, custom)
            let key_name = if crate::keys::is_valid_key_name(&prov) {
                prov.as_str()
            } else {
                "openai"
            };
            let key = keys
                .get(key_name)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("{key_name} API key not set in Keychain"))?;
            let url = match prov.as_str() {
                "openrouter" => "https://openrouter.ai/api/v1/chat/completions",
                "xai" => "https://api.x.ai/v1/chat/completions",
                _ => "https://api.openai.com/v1/chat/completions",
            };
            let model = if req.model.is_empty() { "gpt-4o-mini" } else { &req.model };
            let body = json!({
                "model": model,
                "max_tokens": max_tok,
                "messages": req.messages
            });
            let v = curl_json(url, &[("Authorization", format!("Bearer {key}"))], &body, 45).await?;
            let text = v["choices"][0]["message"]["content"]
                .as_str()
                .ok_or_else(|| format!("Unexpected OpenAI response: {v}"))?
                .to_string();
            Ok(LlmResponse {
                provider: prov,
                model: model.to_string(),
                text,
            })
        }
    }
}

/// Verifies provider connectivity / Keychain presence without mutating project state.
pub async fn test_provider(provider_id: &str, keys: &dyn KeyStore) -> Result<Value, String> {
    let prov = provider_id.to_ascii_lowercase();
    if prov == "ollama" || prov == "lmstudio" {
        let port = if prov == "ollama" { 11434 } else { 1234 };
        let out = Command::new("curl")
            .args(["-sS", "--max-time", "2", &format!("http://127.0.0.1:{port}/v1/models")])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| e.to_string())?;
        return Ok(json!({
            "provider": prov,
            "ok": out.status.success(),
            "local": true
        }));
    }
    let has = keys.get(&prov).map_err(|e| e.to_string())?.is_some();
    Ok(json!({
        "provider": prov,
        "ok": has,
        "hasKey": has
    }))
}
