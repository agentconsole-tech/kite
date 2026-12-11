//! HTTP client for Composio Connect (`https://connect.composio.dev/mcp`, docs at
//! `docs.composio.dev/docs/composio-connect`; `server/src/services/mcp-http.ts`).
//!
//! MCP over HTTP: each call opens a session (`initialize`), then sends one JSON-RPC
//! request. Answers come as plain JSON or as server-sent events. The key is a consumer key
//! (`ck_…`) in `x-consumer-api-key`. Checked live: this endpoint answers 401 to a valid project
//! key (`ak_…`), so those are refused here with a message saying so.
//!
//! The key is never in an error or a log. Upstream error bodies aren't repeated either,
//! since a server could echo a header back.

use std::time::Duration;

use async_trait::async_trait;
use org_core::secrets::SecretValue;
use org_engine::ports::AppGateway;
use reqwest::header::CONTENT_TYPE;
use serde_json::{json, Value};

/// Composio's hosted endpoint. Not configurable from the app, so a saved key can't be
/// pointed somewhere else.
pub const ENDPOINT: &str = "https://connect.composio.dev/mcp";
const PROTOCOL: &str = "2025-06-18";
/// A single app action can be slow (a large export), not forever.
const TIMEOUT: Duration = Duration::from_secs(120);

/// [`AppGateway`] over HTTP.
#[derive(Debug, Clone)]
pub struct ComposioGateway {
    endpoint: String,
    http: reqwest::Client,
}

impl Default for ComposioGateway {
    fn default() -> Self {
        Self::at(ENDPOINT)
    }
}

/// The result inside a JSON or event-stream answer to request `id`.
fn parse_answer(body: &str, id: i64) -> Result<Value, String> {
    let mut candidates: Vec<Value> = Vec::new();
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        candidates.push(v);
    } else {
        for line in body.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                if let Ok(v) = serde_json::from_str::<Value>(data.trim()) {
                    candidates.push(v);
                }
            }
        }
    }
    let msg = candidates
        .into_iter()
        .find(|m| m.get("id").and_then(Value::as_i64) == Some(id))
        .ok_or("Composio sent an answer Kite can't read")?;
    if let Some(e) = msg.get("error") {
        let text: String = e
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error")
            .chars()
            .take(300)
            .collect();
        return Err(format!("Composio refused the request: {text}"));
    }
    msg.get("result")
        .cloned()
        .ok_or_else(|| "Composio sent an answer Kite can't read".to_string())
}

impl ComposioGateway {
    /// A client for this endpoint. Other than [`ENDPOINT`], for tests.
    pub fn at(endpoint: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        ComposioGateway {
            endpoint: endpoint.to_string(),
            http,
        }
    }

    async fn post(
        &self,
        key: &SecretValue,
        session: Option<&str>,
        msg: &Value,
    ) -> Result<(Option<String>, String), String> {
        if key.expose().starts_with("ak_") {
            return Err("That's a Composio project key (ak_). Kite needs a Composio Connect consumer key, which starts with ck_.".into());
        }
        let mut req = self
            .http
            .post(&self.endpoint)
            .header(CONTENT_TYPE, "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", PROTOCOL)
            .header("x-consumer-api-key", key.expose());
        if let Some(s) = session {
            req = req.header("mcp-session-id", s);
        }
        // `without_url` keeps the message plain; a reqwest error never holds headers.
        let res = req
            .json(msg)
            .send()
            .await
            .map_err(|e| format!("Can't reach Composio: {}", e.without_url()))?;
        let status = res.status();
        if status == 401 || status == 403 {
            return Err("Composio refused this key. Check it, or create a new one.".into());
        }
        if !status.is_success() {
            return Err(format!(
                "Composio answered with an error ({})",
                status.as_u16()
            ));
        }
        let session = res
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = res
            .text()
            .await
            .map_err(|e| format!("Composio's answer was cut off: {}", e.without_url()))?;
        Ok((session, body))
    }

    async fn request(
        &self,
        key: &SecretValue,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": { "name": "kite", "version": env!("CARGO_PKG_VERSION") } } });
        let (session, body) = self.post(key, None, &init).await?;
        parse_answer(&body, 1)?;
        self.post(
            key,
            session.as_deref(),
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await?;
        let (_, body) = self
            .post(
                key,
                session.as_deref(),
                &json!({ "jsonrpc": "2.0", "id": 2, "method": method, "params": params }),
            )
            .await?;
        parse_answer(&body, 2)
    }
}

#[async_trait]
impl AppGateway for ComposioGateway {
    async fn list_tools(&self, key: &SecretValue) -> Result<Vec<String>, String> {
        let r = self.request(key, "tools/list", json!({})).await?;
        Ok(r.get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .map(str::to_string)
            .collect())
    }

    async fn call_tool(
        &self,
        key: &SecretValue,
        tool: &str,
        arguments: Value,
    ) -> Result<Value, String> {
        self.request(
            key,
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        )
        .await
    }
}
