//! The Composio client against a small local HTTP server speaking MCP. A real connection
//! is `live_composio`: `COMPOSIO_KEY=… cargo test -p org-connect --test composio -- --ignored --nocapture`.

use org_connect::composio::ComposioGateway;
use org_core::secrets::SecretValue;
use org_engine::ports::AppGateway;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn key(s: &str) -> SecretValue {
    SecretValue::new(s.into()).unwrap()
}

/// Answers each request by `reply`; returns the URL. Sends `seen` every request's lowercased head.
async fn server(
    status: u16,
    sse: bool,
    seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", l.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head, body) = loop {
                    let n = s.read(&mut chunk).await.unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(i) = text.find("\r\n\r\n") {
                        let head = text[..i].to_lowercase();
                        let len: usize = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                        if text.len() >= i + 4 + len {
                            break (head, text[i + 4..].to_string());
                        }
                    }
                };
                seen.lock().unwrap().push(format!("{head}\n{body}"));
                let msg: Value = serde_json::from_str(&body).unwrap();
                let id = msg["id"].clone();
                let result = match msg["method"].as_str().unwrap() {
                    "initialize" => json!({ "protocolVersion": "2025-06-18", "capabilities": {} }),
                    "tools/list" => json!({ "tools": [{ "name": "COMPOSIO_MULTI_EXECUTE_TOOL" }] }),
                    _ => {
                        json!({ "content": [{ "type": "text", "text": "{\"ok\":true}" }], "echo": msg["params"] })
                    }
                };
                let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
                let out = if sse {
                    format!("event: message\ndata: {reply}\n\n")
                } else {
                    reply.to_string()
                };
                let ctype = if sse {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                let res = format!("HTTP/1.1 {status} X\r\ncontent-type: {ctype}\r\nmcp-session-id: sess-1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}", out.len());
                let _ = s.write_all(res.as_bytes()).await;
            });
        }
    });
    url
}

#[tokio::test]
async fn it_speaks_mcp_in_json_and_events() {
    for sse in [false, true] {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let gw = ComposioGateway::at(&server(200, sse, seen.clone()).await);
        assert_eq!(
            gw.list_tools(&key("ck_abc")).await.unwrap(),
            ["COMPOSIO_MULTI_EXECUTE_TOOL"]
        );
        let r = gw
            .call_tool(
                &key("ck_abc"),
                "COMPOSIO_MULTI_EXECUTE_TOOL",
                json!({ "a": 1 }),
            )
            .await
            .unwrap();
        assert_eq!(
            r["echo"],
            json!({ "name": "COMPOSIO_MULTI_EXECUTE_TOOL", "arguments": { "a": 1 } })
        );
        let seen = seen.lock().unwrap();
        assert!(seen[0].contains("x-consumer-api-key: ck_abc"));
        assert!(
            !seen[0].contains("mcp-session-id"),
            "the first request opens the session"
        );
        assert!(
            seen[2].contains("mcp-session-id: sess-1"),
            "later ones use it"
        );
    }
}

#[tokio::test]
async fn project_keys_are_refused_with_a_clear_reason_before_any_request() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let gw = ComposioGateway::at(&server(200, false, seen.clone()).await);
    let e = gw.list_tools(&key("ak_abc")).await.unwrap_err();
    assert!(e.contains("ck_") && !e.contains("ak_abc"), "{e}");
    assert!(seen.lock().unwrap().is_empty(), "the key isn't sent");
}

#[tokio::test]
async fn failures_are_worded_and_never_hold_the_key() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let denied = ComposioGateway::at(&server(401, false, seen.clone()).await)
        .list_tools(&key("ck_SECRET"))
        .await
        .unwrap_err();
    assert!(
        denied.contains("refused this key") && !denied.contains("SECRET"),
        "{denied}"
    );
    let broken = ComposioGateway::at(&server(500, false, seen).await)
        .list_tools(&key("ck_SECRET"))
        .await
        .unwrap_err();
    assert!(
        broken.contains("500") && !broken.contains("SECRET"),
        "{broken}"
    );
    let down = ComposioGateway::at("http://127.0.0.1:9/mcp")
        .list_tools(&key("ck_SECRET"))
        .await
        .unwrap_err();
    assert!(
        down.contains("Can't reach") && !down.contains("SECRET"),
        "{down}"
    );
}

/// A real connection, with a key from the environment. Lists tools and Gmail's accounts.
#[tokio::test]
#[ignore]
async fn live_composio() {
    let k = key(&std::env::var("COMPOSIO_KEY").expect("set COMPOSIO_KEY"));
    let gw = ComposioGateway::default();
    let tools = gw.list_tools(&k).await.unwrap();
    println!("tools: {tools:?}");
    assert!(tools.iter().any(|t| t == "COMPOSIO_MULTI_EXECUTE_TOOL"));
    let r = gw
        .call_tool(
            &k,
            "COMPOSIO_MANAGE_CONNECTIONS",
            json!({ "toolkits": [{ "name": "gmail", "action": "list" }] }),
        )
        .await
        .unwrap();
    println!(
        "{}",
        serde_json::to_string_pretty(&r)
            .unwrap()
            .chars()
            .take(1500)
            .collect::<String>()
    );
}

/// A real vendor status check through the real HTTP engine. No key needed:
/// `cargo test -p org-connect --test composio live_status -- --ignored --nocapture`.
#[tokio::test]
#[ignore]
async fn live_status_page() {
    use org_core::flows::{check_contract, vendor_status_step};
    use org_engine::ports::{FlowRequest, HttpSender};
    for vendor in [
        "github",
        "openai",
        "vercel",
        "supabase",
        "cloudflare",
        "linear",
        "notion",
    ] {
        let step = vendor_status_step(vendor).unwrap();
        let res = org_connect::http::EngineHttp
            .send(FlowRequest {
                method: step.method.clone(),
                url: step.url.clone(),
                headers: vec![],
                body: None,
                timeout_ms: 20_000,
            })
            .await
            .unwrap();
        let json: Value = serde_json::from_str(&res.body).unwrap();
        let indicator = json["status"]["indicator"]
            .as_str()
            .unwrap_or_else(|| panic!("{vendor}: no indicator"));
        println!(
            "{vendor}: {} indicator={indicator} problems={:?}",
            res.status,
            check_contract(&step.expect, res.status, &res.body, 1)
        );
        assert_eq!(res.status, 200, "{vendor}");
    }
}
