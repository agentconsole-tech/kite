//! The webhook listener over a real socket: a signed POST fires the routine
//! (202), a replay is 200, a bad signature 401, an unknown URL 404.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use org_core::secrets::SecretValue;
use org_core::webhooks::{hmac_sha256_hex, WebhookSigning};
use org_core::Actor;
use org_engine::git::GitWorkspaces;
use org_engine::ports::{ChatRequest, Executor, SecretVault};
use org_engine::{Engine, EngineConfig, NoSink};
use org_store::routines::RoutineDef;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Default)]
struct MapVault(Mutex<HashMap<String, SecretValue>>);
impl SecretVault for MapVault {
    fn put(&self, id: &str, v: i64, value: &SecretValue) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .insert(format!("{id}/{v}"), value.clone());
        Ok(())
    }
    fn get(&self, id: &str, v: i64) -> Result<Option<SecretValue>, String> {
        Ok(self.0.lock().unwrap().get(&format!("{id}/{v}")).cloned())
    }
    fn delete(&self, id: &str, v: i64) -> Result<(), String> {
        self.0.lock().unwrap().remove(&format!("{id}/{v}"));
        Ok(())
    }
}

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

async fn post(
    addr: std::net::SocketAddr,
    path: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> u16 {
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut req = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    s.write_all(body).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    out.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn signed_posts_fire_and_everything_else_is_refused() {
    let dir = std::env::temp_dir().join(format!("org-api-webhooks-{}", std::process::id()));
    let store = Arc::new(org_store::OrgStore::open_in_memory().unwrap());
    let board = Actor::Board("board".into());
    let org = store
        .create_org(
            &board,
            org_store::orgs::NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let engine = Engine::new(
        store.clone(),
        Arc::new(NoRuntime),
        Arc::new(GitWorkspaces {
            scratch_root: dir.join("scratch"),
        }),
        Arc::new(NoSink),
        EngineConfig {
            vault: Some(Arc::new(MapVault::default())),
            ..Default::default()
        },
    );
    let r = engine
        .create_routine(
            &board,
            &org,
            RoutineDef {
                title: "Triage".into(),
                description: None,
                assignee_agent_id: None,
                project_id: None,
                goal_id: None,
                priority: org_core::TaskPriority::Medium,
                concurrency_policy: org_core::routines::ConcurrencyPolicy::AlwaysEnqueue,
                catch_up_policy: org_core::routines::CatchUpPolicy::SkipMissed,
                variables: vec![],
                folder: None,
            },
        )
        .unwrap();
    let addr = org_api::webhooks::serve(engine.clone(), 0).await.unwrap();
    assert!(addr.ip().is_loopback());
    let made = engine
        .create_webhook(&board, &r.id, "GitHub", WebhookSigning::Github, None)
        .unwrap();
    let url = made.view.url.clone().unwrap();
    assert!(url.starts_with(&format!("http://{addr}/hooks/")));
    let path = format!("/hooks/{}", made.view.webhook.public_id);

    let body = br#"{"action":"opened"}"#;
    let sig = format!(
        "sha256={}",
        hmac_sha256_hex(made.secret.as_bytes(), &[body])
    );
    assert_eq!(
        post(addr, &path, &[("X-Hub-Signature-256", sig.clone())], body).await,
        202
    );
    assert_eq!(
        post(addr, &path, &[("X-Hub-Signature-256", sig)], body).await,
        200,
        "a replay is acknowledged, not fired"
    );
    assert_eq!(
        post(
            addr,
            &path,
            &[("X-Hub-Signature-256", "sha256=bad".into())],
            body
        )
        .await,
        401
    );
    assert_eq!(post(addr, "/hooks/unknown", &[], body).await, 404);
    let runs = store.routine_runs(&r.id, 10).unwrap();
    assert_eq!(runs.len(), 1, "only the first delivery fired");
    let _ = std::fs::remove_dir_all(dir);
}
