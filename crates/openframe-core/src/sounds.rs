use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;

use crate::bundle::BundledTools;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SoundEntry {
    pub id: String,
    pub name: String,
    pub category: String,
    pub tags: Vec<String>,
    pub path: String,
    pub duration_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
}

fn builtin_dir(tools: &BundledTools) -> Option<PathBuf> {
    let base = tools.sounds_dir.as_ref()?;
    let builtin = base.join("builtin");
    if builtin.is_dir() {
        Some(builtin)
    } else if base.is_dir() {
        Some(base.clone())
    } else {
        None
    }
}

/// Loads the built-in SFX catalog from `resources/sounds/builtin/catalog.json` (plus loose audio files).
pub fn list_builtin_sounds(tools: &BundledTools, lang: &str) -> Vec<SoundEntry> {
    let Some(dir) = builtin_dir(tools) else {
        return Vec::new();
    };
    let catalog_path = dir.join("catalog.json");
    let mut entries = Vec::new();
    if let Ok(raw) = fs::read_to_string(&catalog_path) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(arr) = val.get("sounds").and_then(|v| v.as_array()) {
                for item in arr {
                    let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let file = item.get("file").and_then(|v| v.as_str()).unwrap_or("");
                    if id.is_empty() || file.is_empty() {
                        continue;
                    }
                    let full_path = dir.join(file);
                    if !full_path.exists() {
                        continue;
                    }
                    let name = item
                        .get("title")
                        .and_then(|t| t.get(lang).or_else(|| t.get("en")))
                        .and_then(|v| v.as_str())
                        .unwrap_or(&id)
                        .to_string();
                    let category = item
                        .get("category")
                        .and_then(|v| v.as_str())
                        .unwrap_or("sfx")
                        .to_string();
                    let tags = item
                        .get("tags")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    let duration_s = item
                        .get("durationS")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(1.0);
                    let author = item.get("author").and_then(|v| v.as_str());
                    let licence = item.get("licence").and_then(|v| v.as_str());
                    let credit = match (author, licence) {
                        (Some(a), Some(l)) => Some(format!("{a} ({l})")),
                        (Some(a), None) => Some(a.to_string()),
                        _ => None,
                    };
                    entries.push(SoundEntry {
                        id,
                        name,
                        category,
                        tags,
                        path: full_path.to_string_lossy().into_owned(),
                        duration_s,
                        credit,
                    });
                }
            }
        }
    }

    if entries.is_empty() {
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if matches!(p.extension().and_then(|s| s.to_str()), Some("opus" | "wav" | "mp3" | "m4a")) {
                    let id = p.file_stem().and_then(|s| s.to_str()).unwrap_or("sfx").to_string();
                    entries.push(SoundEntry {
                        id: id.clone(),
                        name: id,
                        category: "sfx".into(),
                        tags: Vec::new(),
                        path: p.to_string_lossy().into_owned(),
                        duration_s: 1.0,
                        credit: None,
                    });
                }
            }
        }
    }
    entries
}

/// Filters built-in sound effects by query substring (ID, localized title, category, tags).
pub fn search_builtin_sounds(
    tools: &BundledTools,
    query: &str,
    category: Option<&str>,
    lang: &str,
) -> Vec<SoundEntry> {
    let q = query.trim().to_lowercase();
    let cat = category.map(|c| c.trim().to_lowercase()).filter(|c| !c.is_empty());
    list_builtin_sounds(tools, lang)
        .into_iter()
        .filter(|s| {
            if let Some(c) = &cat {
                if s.category.to_lowercase() != *c {
                    return false;
                }
            }
            if q.is_empty() {
                return true;
            }
            s.id.to_lowercase().contains(&q)
                || s.name.to_lowercase().contains(&q)
                || s.category.to_lowercase().contains(&q)
                || s.tags.iter().any(|t| t.to_lowercase().contains(&q))
        })
        .collect()
}

/// Generates a procedural SFX clip via FFmpeg `lavfi` synthesis (`whoosh`, `riser`, `boom`, `chime`, `click`, `ambient`).
pub async fn synthesize_sfx(
    ffmpeg_bin: &Path,
    kind: &str,
    dur_s: f64,
    out_wav: &Path,
) -> Result<PathBuf, String> {
    if let Some(p) = out_wav.parent() {
        let _ = tokio::fs::create_dir_all(p).await;
    }
    let dur = dur_s.clamp(0.15, 8.0);
    let safe_expr = match kind.to_lowercase().as_str() {
        "riser" | "rise" => format!(
            "aevalsrc='0.25*sin(2*PI*(110+660*t/{dur})*t)*min(1,t/{dur})':s=48000:d={dur}"
        ),
        "boom" | "impact" => format!(
            "aevalsrc='0.7*sin(2*PI*(90-55*min(1,t))*t)*exp(-3.5*t)':s=48000:d={dur}"
        ),
        "chime" | "bell" => format!(
            "aevalsrc='(0.35*sin(2*PI*523.25*t)+0.25*sin(2*PI*783.99*t))*exp(-2.8*t)':s=48000:d={dur}"
        ),
        "click" | "tap" => {
            "aevalsrc='0.65*sin(2*PI*1400*t)*exp(-55*t)':s=48000:d=0.18".to_string()
        }
        "whoosh" | "swish" => format!(
            "anoisesrc=c=pink:r=48000:d={dur}:a=0.35,bandpass=f=700:width_type=h:width=600,afade=t=in:st=0:d={:.2},afade=t=out:st={:.2}:d={:.2}",
            dur * 0.45,
            dur * 0.55,
            dur * 0.45
        ),
        _ => format!(
            "aevalsrc='(0.18*sin(2*PI*220*t)+0.12*sin(2*PI*329.63*t))*sin(PI*t/{dur})':s=48000:d={dur}"
        ),
    };
    let out = Command::new(ffmpeg_bin)
        .args(["-y", "-f", "lavfi", "-i", &safe_expr, "-ar", "48000", "-ac", "2"])
        .arg(out_wav)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Failed to synthesize SFX: {e}"))?;
    if !out.status.success() {
        return Err(format!("FFmpeg SFX failed: {}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(out_wav.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_and_searches_builtin_sounds_catalog() {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let root_res = manifest_dir
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.join("resources"));
        let tools = BundledTools::discover(root_res);
        let all = list_builtin_sounds(&tools, "tr");
        assert!(all.len() > 20, "expected >20 built-in sounds, got {}", all.len());
        let clicks = search_builtin_sounds(&tools, "click", None, "en");
        assert!(!clicks.is_empty());
    }
}
