use std::fs;
use std::io::Write;
use std::path::Path;

use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const DEFAULT_MCP_PORT: u16 = 47361;
const MIN_TOKEN_LEN: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpConfig {
    pub enabled: bool,
    pub port: u16,
    pub token: String,
    pub actual_port: Option<u16>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: DEFAULT_MCP_PORT,
            token: new_token(),
            actual_port: None,
        }
    }
}

pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn load_mcp_config(file: &Path) -> McpConfig {
    let raw: Option<Value> = fs::read_to_string(file)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());

    let mut cfg = McpConfig::default();
    let mut needs_save = raw.is_none();

    if let Some(Value::Object(map)) = &raw {
        if let Some(Value::Bool(b)) = map.get("enabled") {
            cfg.enabled = *b;
        } else {
            needs_save = true;
        }
        if let Some(Value::Number(n)) = map.get("port") {
            if let Some(p) = n.as_u64() {
                if (1024..=65535).contains(&p) {
                    cfg.port = p as u16;
                } else {
                    needs_save = true;
                }
            }
        } else {
            needs_save = true;
        }
        if let Some(Value::String(t)) = map.get("token") {
            if t.len() >= MIN_TOKEN_LEN {
                cfg.token = t.clone();
            } else {
                needs_save = true;
            }
        } else {
            needs_save = true;
        }
        if let Some(ap) = map.get("actualPort") {
            match ap {
                Value::Null => cfg.actual_port = None,
                Value::Number(n) => {
                    if let Some(p) = n.as_u64() {
                        if (1024..=65535).contains(&p) {
                            cfg.actual_port = Some(p as u16);
                        } else {
                            needs_save = true;
                        }
                    }
                }
                _ => needs_save = true,
            }
        } else {
            needs_save = true;
        }
    } else {
        needs_save = true;
    }

    if needs_save {
        let _ = save_mcp_config(file, &cfg);
    }
    cfg
}

pub fn save_mcp_config(file: &Path, cfg: &McpConfig) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = file.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(cfg)?;
    {
        let mut f = fs::File::create(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(&data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp_path, file)?;
    Ok(())
}

pub fn mcp_state_view(cfg: &McpConfig) -> Value {
    let port = cfg.actual_port.unwrap_or(cfg.port);
    let url = format!("http://127.0.0.1:{port}/mcp");
    let claude_desktop = serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "openframe": {
                "url": url,
                "headers": {
                    "Authorization": format!("Bearer {}", cfg.token)
                }
            }
        }
    }))
    .unwrap_or_default();

    json!({
        "enabled": cfg.enabled,
        "running": false,
        "port": port,
        "token": cfg.token,
        "url": url,
        "configs": if cfg.enabled {
            json!({
                "claudeDesktop": claude_desktop,
                "claudeCode": format!("claude mcp add --transport http openframe {url} --header \"Authorization: Bearer {}\"", cfg.token),
            })
        } else {
            Value::Null
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_strong_token_and_saves_config() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("mcp.json");
        let cfg = load_mcp_config(&file);
        assert!(cfg.enabled);
        assert_eq!(cfg.token.len(), 64);
        assert!(file.exists());
    }
}
