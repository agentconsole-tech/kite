//! `kite-mcp`: the MCP server Claude Code starts for an org run
//! (`--mcp-config` written by `org-engine`). It speaks MCP over stdio
//! (JSON-RPC 2.0, one message per line) and forwards every tool call to
//! Kite's `org-api` socket with the run's token:
//!
//! - `KITE_API_SOCKET`: path of the socket.
//! - `KITE_RUN_TOKEN`: this run's token (dies with the run).
//!
//! It holds no logic: what each tool does, and whether a permission is
//! granted, is decided in `org-engine`. If Kite can't be reached the gate
//! fails closed (deny), never open.
//!
//! In the app, Kite's own executable serves this when started with
//! `--kite-mcp` (see `app/src-tauri/src/main.rs`), so no extra binary has to
//! be bundled, signed or notarized.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use serde_json::{json, Value};

const DEFAULT_PROTOCOL: &str = "2025-06-18";

/// One request to org-api; returns `result` or the error message.
fn call_api(method: &str, params: Value) -> Result<Value, String> {
    let socket = std::env::var("KITE_API_SOCKET")
        .map_err(|_| "Kite isn't connected (KITE_API_SOCKET not set)".to_string())?;
    let token = std::env::var("KITE_RUN_TOKEN").unwrap_or_default();
    let mut stream = UnixStream::connect(&socket).map_err(|e| format!("Can't reach Kite: {e}"))?;
    // Permission prompts may wait for the Board; the engine times them out first.
    stream
        .set_read_timeout(Some(Duration::from_secs(3600)))
        .ok();
    let mut line = json!({ "token": token, "method": method, "params": params }).to_string();
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("Can't reach Kite: {e}"))?;
    let mut reply = String::new();
    BufReader::new(&stream)
        .read_line(&mut reply)
        .map_err(|e| format!("No answer from Kite: {e}"))?;
    let reply: Value =
        serde_json::from_str(&reply).map_err(|_| "Kite sent an unreadable answer".to_string())?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(reply
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("Kite refused the call")
            .to_string())
    }
}

fn text(content: String, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": content }], "isError": is_error })
}

fn call_tool(name: &str, arguments: Value) -> Value {
    match call_api(name, arguments) {
        // The permission prompt tool must answer with the bare decision JSON.
        Ok(result) if name == "permission" => text(result.to_string(), false),
        Ok(result) => text(
            serde_json::to_string_pretty(&result).unwrap_or_default(),
            false,
        ),
        Err(message) if name == "permission" => text(
            json!({ "behavior": "deny", "message": message }).to_string(),
            false,
        ),
        Err(message) => text(message, true),
    }
}

/// Reply for one JSON-RPC message; `None` for notifications.
fn respond(msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(DEFAULT_PROTOCOL),
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": "kite", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "Kite tools: report progress on your task, delegate to your direct reports, see your team, ask the Board questions (ask_board, ask_questions) and for confirmations (request_confirmation), write task documents, and list/read/draw diagrams the Board can open in the Canvas (diagram_list, diagram_get, diagram_put).",
        })),
        "ping" => Ok(json!({})),
        "tools/list" => match call_api("tools/list", Value::Null) {
            Ok(tools) => Ok(json!({ "tools": tools })),
            Err(e) => Err((-32603, e)),
        },
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            Ok(call_tool(
                name,
                params.get("arguments").cloned().unwrap_or(json!({})),
            ))
        }
        other => Err((-32601, format!("Method not found: {other}"))),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    })
}

/// Serve MCP on stdin/stdout until stdin closes. Called by the `kite-mcp`
/// binary and by the Kite app when launched with `--kite-mcp`.
pub fn run_stdio() {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => respond(&msg),
            Err(_) => Some(
                json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }),
            ),
        };
        if let Some(reply) = reply {
            if writeln!(stdout, "{reply}")
                .and_then(|_| stdout.flush())
                .is_err()
            {
                break;
            }
        }
    }
}
