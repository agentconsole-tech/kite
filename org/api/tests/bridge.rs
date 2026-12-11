//! The Python tool bridge for remote runs (`org_core::environments::BRIDGE_PY`)
//! against Kite's real socket: it lists the tools and fails closed on a
//! permission prompt with a dead token. Skipped when `python3` isn't installed.

use std::io::Write;
use std::sync::Arc;

use async_trait::async_trait;
use org_engine::git::GitWorkspaces;
use org_engine::ports::{ChatRequest, Executor};
use org_engine::{Engine, EngineConfig, NoSink};

struct NoRuntime;
#[async_trait]
impl Executor for NoRuntime {
    async fn open_chat(&self, _req: &ChatRequest) -> Result<String, String> {
        Err("no runtime".into())
    }
    async fn send(&self, _chat_id: &str, _prompt: &str) -> Result<(), String> {
        Err("no runtime".into())
    }
    async fn stop(&self, _chat_id: &str) {}
}

#[tokio::test]
async fn the_remote_bridge_lists_tools_and_fails_closed() {
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("python3 not installed; skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("kb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("k.sock");
    let store = Arc::new(org_store::OrgStore::open_in_memory().unwrap());
    let engine = Engine::new(
        store,
        Arc::new(NoRuntime),
        Arc::new(GitWorkspaces {
            scratch_root: dir.join("s"),
        }),
        Arc::new(NoSink),
        EngineConfig::default(),
    );
    org_api::serve(engine, sock.clone()).await.unwrap();
    let script = dir.join("kite_mcp.py");
    std::fs::write(&script, org_core::environments::BRIDGE_PY).unwrap();

    let out = tokio::task::spawn_blocking(move || {
        let mut child = std::process::Command::new("python3")
            .arg(&script)
            .env("KITE_API_SOCKET", &sock)
            .env("KITE_RUN_TOKEN", "kr_dead")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        for m in [
            serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }),
            serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "permission", "arguments": { "tool_name": "Bash", "input": { "command": "rm -rf /" } } } }),
        ] {
            writeln!(stdin, "{m}").unwrap();
        }
        drop(stdin);
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    })
    .await
    .unwrap();
    let replies: Vec<serde_json::Value> = out
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies.len(), 3, "no reply to a notification: {out}");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "kite");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    assert!(
        tools.iter().any(|t| t["name"] == "permission")
            && tools.iter().any(|t| t["name"] == "task_comment")
    );
    let decision: serde_json::Value =
        serde_json::from_str(replies[2]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        decision["behavior"], "deny",
        "a dead token is denied, never allowed"
    );
    let _ = std::fs::remove_dir_all(dir);
}
