use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::keys::KeyStore;
use crate::llm::{call_llm, ChatMessage, LlmRequest};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantAction {
    pub tool: String,
    pub args: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantReply {
    pub message: String,
    pub actions: Vec<AssistantAction>,
    pub used_llm: bool,
}

/// Plans an AI assistant response: uses real configured LLM when available, falling back to
/// deterministic Turkish/English local editor command planning when offline / no API key is set.
pub async fn plan_assistant_turn(
    prompt: &str,
    provider: &str,
    model: &str,
    keys: &dyn KeyStore,
) -> AssistantReply {
    let lower = prompt.to_lowercase();
    let has_remote = !matches!(provider, "" | "auto" | "none")
        && (matches!(provider, "ollama" | "lmstudio")
            || keys.get(provider).ok().flatten().is_some());

    if has_remote {
        let sys = "You are Openframe AI Studio Assistant inside an NLE video editor. Reply concisely in the user's language (Turkish if Turkish). End with JSON block ONLY if recommending a tool.";
        let req = LlmRequest {
            provider: provider.to_string(),
            model: model.to_string(),
            system: Some(sys.to_string()),
            messages: vec![ChatMessage {
                role: "user".into(),
                content: prompt.to_string(),
            }],
            max_tokens: Some(400),
        };
        if let Ok(resp) = call_llm(&req, keys).await {
            return AssistantReply {
                message: resp.text,
                actions: Vec::new(),
                used_llm: true,
            };
        }
    }

    // Deterministic offline studio assistant
    let mut actions = Vec::new();
    let mut notes = Vec::new();

    if lower.contains("kodak") || lower.contains("renk") || lower.contains("lut") {
        let preset = if lower.contains("golden") || lower.contains("altın") || lower.contains("şafak") {
            "golden-hour"
        } else if lower.contains("noir") || lower.contains("siyah") {
            "noir-bw"
        } else if lower.contains("nordic") {
            "nordic-slate"
        } else {
            "kodak-2383"
        };
        actions.push(AssistantAction {
            tool: "gradeCube".into(),
            args: json!({ "preset": preset }),
        });
        notes.push(format!("`{preset}` .cube 3D LUT sinema renk profili oluşturuldu."));
    }
    if lower.contains("ritim") || lower.contains("beat") || lower.contains("müzik") {
        actions.push(AssistantAction {
            tool: "findBeats".into(),
            args: json!({}),
        });
        notes.push("Müzik vuruş noktaları (beat markers) taranıp zaman çizelgesine eklenecek.".into());
    }
    if lower.contains("böl") || lower.contains("cut") || lower.contains("razor") {
        actions.push(AssistantAction {
            tool: "razor".into(),
            args: json!({}),
        });
        notes.push("Playhead noktasında kesim (razor) hazırlanıyor.".into());
    }
    if lower.contains("altyazı") || lower.contains("caption") || lower.contains("srt") {
        actions.push(AssistantAction {
            tool: "captions".into(),
            args: json!({ "look": "cinema" }),
        });
        notes.push("Altyazı & .srt dışa aktarım katmanı hazırlandı.".into());
    }
    if lower.contains("boşluk") || lower.contains("gap") {
        actions.push(AssistantAction {
            tool: "closeAllGaps".into(),
            args: json!({}),
        });
        notes.push("Zaman çizelgesindeki tüm boşluklar kapatılacak.".into());
    }

    let message = if notes.is_empty() {
        "Openframe yerel asistan hazır. 'Kodak LUT uygula', 'ritim bul', 'boşlukları kapat' veya 'altyazı ekle' komutlarını deneyebilirsin (Keychain'e API anahtarı ekleyerek tam LLM sohbeti açılır).".into()
    } else {
        notes.join(" ")
    };

    AssistantReply {
        message,
        actions,
        used_llm: false,
    }
}
