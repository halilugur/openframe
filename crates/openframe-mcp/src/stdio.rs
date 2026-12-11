use std::io::{self, BufRead, Write};

use serde_json::{json, Value};

pub const MCP_STDIO_ARG: &str = "--mcp-stdio";

pub fn wants_mcp_stdio(args: &[String]) -> bool {
    args.iter().any(|a| a == MCP_STDIO_ARG)
}

/// Processes a single JSON-RPC 2.0 MCP line and returns an optional response Value.
pub fn handle_rpc_line(line: &str) -> Option<Value> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let req: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {e}") }
            }));
        }
    };

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");

    // Notifications (no id) do not get responses
    let Some(req_id) = id else {
        return None;
    };

    let resp = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "openframe-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": [
                    {
                        "name": "get_project_info",
                        "description": "Returns active Openframe project status over stdio.",
                        "inputSchema": { "type": "object", "properties": {} }
                    }
                ]
            }
        }),
        "tools/call" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "content": [{
                    "type": "text",
                    "text": "Openframe MCP stdio bridge active."
                }],
                "isError": false
            }
        }),
        _ => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {method}")
            }
        }),
    };

    Some(resp)
}

/// Runs the headless `--mcp-stdio` JSON-RPC 2.0 loop until EOF on stdin.
pub fn run_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let line = line?;
        if let Some(resp) = handle_rpc_line(&line) {
            serde_json::to_writer(&mut out, &resp)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_initialize_and_tools_list() {
        let init = handle_rpc_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#).unwrap();
        assert_eq!(init["id"], 1);
        assert_eq!(init["result"]["serverInfo"]["name"], "openframe-mcp");

        let tools = handle_rpc_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap();
        assert!(tools["result"]["tools"].as_array().unwrap().len() >= 1);

        // Notification yields None
        assert!(handle_rpc_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    }
}
