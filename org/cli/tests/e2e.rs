//! The real `kite` binary end to end: a throwaway instance driven by commands,
//! and the device sign-in over a real org-api socket (token made by the CLI
//! side, only its hash sent; approve, call, revoke).

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use org_engine::{Engine, EngineConfig, NoSink};
use serde_json::{json, Value};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kite-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn kite(cfg: &PathBuf, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kite"))
        .args(args)
        .env("KITE_CLI_CONFIG", cfg)
        // Never the developer's real Keychain from a test.
        .env("KITE_CLI_KEYCHAIN", "0")
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into(),
        String::from_utf8_lossy(&out.stderr).into(),
    )
}

#[test]
fn a_throwaway_instance_runs_commands_in_process() {
    let root = tmp("inst");
    let dir = root.join("scratch");
    let cfg = root.join("cli.json");
    let (ok, text, err) = kite(&cfg, &["instance", "new", dir.to_str().unwrap()]);
    assert!(ok, "{err}");
    assert!(text.contains("company Scratch"));
    let inst = ["--instance", dir.to_str().unwrap()];
    let (ok, text, err) = kite(
        &cfg,
        &[&inst[..], &["task", "create", "Write the README", "--json"]].concat(),
    );
    assert!(ok, "{err}");
    let created: Value = serde_json::from_str(&text).unwrap();
    let ident = created["task"]["identifier"].as_str().unwrap().to_string();
    let (ok, text, _) = kite(&cfg, &[&inst[..], &["task", "list"]].concat());
    assert!(
        ok && text.contains(&ident) && text.contains("Write the README"),
        "{text}"
    );
    let (ok, _, _) = kite(
        &cfg,
        &[
            &inst[..],
            &["task", "comment", &ident, "Start with install steps"],
        ]
        .concat(),
    );
    assert!(ok);
    let (_, text, _) = kite(
        &cfg,
        &[&inst[..], &["task", "comments", &ident, "--json"]].concat(),
    );
    assert!(text.contains("Start with install steps"));

    let (ok, text, err) = kite(
        &cfg,
        &[
            &inst[..],
            &[
                "sprint", "create", "Sprint1", "--start", "2026-12-01", "--end", "2026-12-14",
                "--cap", "40", "--json",
            ],
        ]
        .concat(),
    );
    assert!(ok, "{err}");
    let sprint: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(sprint["name"], "Sprint1");
    let (ok, text, err) = kite(
        &cfg,
        &[&inst[..], &["sprint", "add", "Sprint1", &ident]].concat(),
    );
    assert!(ok && text.contains("added: 1"), "{err} {text}");
    let (ok, text, err) = kite(&cfg, &[&inst[..], &["sprint", "list"]].concat());
    assert!(ok && text.contains("Sprint1"), "{err} {text}");
    let (ok, text, err) = kite(&cfg, &[&inst[..], &["sprint", "start", "Sprint1"]].concat());
    assert!(ok && text.contains("active"), "{err} {text}");
    let (ok, text, err) = kite(&cfg, &[&inst[..], &["sprint", "get", "Sprint1"]].concat());
    assert!(ok && text.contains("total: 1"), "{err} {text}");
    let (ok, _, err) = kite(&cfg, &[&inst[..], &["nonsense"]].concat());
    assert!(!ok && err.contains("Unknown command"));
    let (ok, _, err) = kite(&cfg, &["instance", "new", dir.to_str().unwrap()]);
    assert!(!ok && err.contains("isn't empty"));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sign_in_is_a_device_flow_and_revoking_ends_access() {
    let root = tmp("sock");
    std::fs::create_dir_all(&root).unwrap();
    let store = Arc::new(org_store::OrgStore::open_in_memory().unwrap());
    let board = org_core::Actor::Board("board".into());
    let org = store
        .create_org(
            &board,
            org_store::orgs::NewOrg {
                name: "Acme".into(),
                ..Default::default()
            },
        )
        .unwrap();
    #[derive(Debug)]
    struct NoExec;
    #[async_trait::async_trait]
    impl org_engine::ports::Executor for NoExec {
        async fn open_chat(&self, _: &org_engine::ports::ChatRequest) -> Result<String, String> {
            Err("none".into())
        }
        async fn send(&self, _: &str, _: &str) -> Result<(), String> {
            Err("none".into())
        }
        async fn stop(&self, _: &str) {}
    }
    let engine = Engine::new(
        store.clone(),
        Arc::new(NoExec),
        Arc::new(org_engine::git::GitWorkspaces {
            scratch_root: root.join("ws"),
        }),
        Arc::new(NoSink),
        EngineConfig::default(),
    );
    let sock = root.join("k.sock");
    // The test launches `kite` as its own child, which the app would refuse.
    org_api::serve_with(engine.clone(), sock.clone(), org_api::ServeOptions { refuse_board_from_children: false }).await.unwrap();

    let call = |token: &str, method: &str, params: Value| {
        let line = json!({ "token": token, "method": method, "params": params }).to_string();
        let sock = sock.clone();
        async move {
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
            let mut s = tokio::net::UnixStream::connect(&sock).await.unwrap();
            s.write_all(format!("{line}\n").as_bytes()).await.unwrap();
            let mut r = tokio::io::BufReader::new(s);
            let mut out = String::new();
            r.read_line(&mut out).await.unwrap();
            serde_json::from_str::<Value>(&out).unwrap()
        }
    };

    let token = org_core::cli::token_from(&[9u8; 32]);
    assert_eq!(
        call("", "org.list", json!({})).await["ok"],
        false,
        "no token, no data"
    );
    let start = call(
        "",
        "cli.login",
        json!({ "clientName": "test", "tokenHash": org_engine::board_api::hash_token(&token) }),
    )
    .await;
    let device = start["result"]["deviceCode"].as_str().unwrap().to_string();
    let code = start["result"]["userCode"].as_str().unwrap().to_string();
    assert_eq!(
        call("", "cli.poll", json!({ "deviceCode": device })).await["result"],
        "pending"
    );
    assert_eq!(
        call(&token, "org.list", json!({})).await["ok"],
        false,
        "not approved yet"
    );
    engine
        .decide_cli_login(&board, &code.to_lowercase(), true)
        .unwrap();
    assert_eq!(
        call("", "cli.poll", json!({ "deviceCode": device })).await["result"],
        "approved"
    );

    let made = call(
        &token,
        "task.create",
        json!({ "orgId": org.id, "title": "From the CLI" }),
    )
    .await;
    assert_eq!(made["ok"], true, "{made}");
    assert_eq!(
        call(&token, "task.list", json!({ "orgId": org.id })).await["result"][0]["title"],
        "From the CLI"
    );
    assert_eq!(
        call(&token, "db.drop", json!({})).await["ok"],
        false,
        "only registered methods"
    );
    let tokens = store.cli_tokens().unwrap();
    assert_eq!(tokens.len(), 1);
    assert!(
        !serde_json::to_string(&tokens).unwrap().contains(&token),
        "the token itself is never stored"
    );
    store.revoke_cli_token(&board, &tokens[0].id).unwrap();
    let after = call(&token, "org.list", json!({})).await;
    assert!(
        after["error"]["message"]
            .as_str()
            .unwrap()
            .contains("revoked"),
        "{after}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn an_assistant_sees_one_company_within_its_scope() {
    let root = tmp("asst");
    std::fs::create_dir_all(&root).unwrap();
    let store = Arc::new(org_store::OrgStore::open_in_memory().unwrap());
    let board = org_core::Actor::Board("board".into());
    let acme = store
        .create_org(
            &board,
            org_store::orgs::NewOrg {
                name: "Acme".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let other = store
        .create_org(
            &board,
            org_store::orgs::NewOrg {
                name: "Other".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let mine = store
        .create_task(
            &board,
            org_store::tasks::NewTask {
                org_id: acme.id.clone(),
                title: "Acme work".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    let theirs = store
        .create_task(
            &board,
            org_store::tasks::NewTask {
                org_id: other.id.clone(),
                title: "Secret".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    #[derive(Debug)]
    struct NoExec;
    #[async_trait::async_trait]
    impl org_engine::ports::Executor for NoExec {
        async fn open_chat(&self, _: &org_engine::ports::ChatRequest) -> Result<String, String> {
            Err("none".into())
        }
        async fn send(&self, _: &str, _: &str) -> Result<(), String> {
            Err("none".into())
        }
        async fn stop(&self, _: &str) {}
    }
    let engine = Engine::new(
        store.clone(),
        Arc::new(NoExec),
        Arc::new(org_engine::git::GitWorkspaces {
            scratch_root: root.join("ws"),
        }),
        Arc::new(NoSink),
        EngineConfig::default(),
    );
    let (read_token, row) = engine
        .connect_assistant(
            &board,
            "Claude Desktop",
            &acme.id,
            org_core::cli::Scope::Read,
        )
        .unwrap();
    assert_eq!(row.org_name.as_deref(), Some("Acme"));
    let call = |t: &str, m: &str, p: Value| {
        let (engine, t, m) = (engine.clone(), t.to_string(), m.to_string());
        async move { engine.board_call(&t, &m, p).await }
    };

    let who = call(&read_token, "cli.whoami", json!({})).await.unwrap();
    assert_eq!(
        (
            who["kind"].as_str(),
            who["scope"].as_str(),
            who["orgName"].as_str()
        ),
        (Some("assistant"), Some("read"), Some("Acme"))
    );
    let tasks = call(&read_token, "task.list", json!({ "orgId": other.id }))
        .await
        .unwrap();
    assert_eq!(
        tasks.as_array().unwrap().len(),
        1,
        "its own company, whatever it asks for"
    );
    assert_eq!(tasks[0]["title"], "Acme work");
    assert!(
        call(&read_token, "task.get", json!({ "task": mine.identifier }))
            .await
            .is_ok()
    );
    assert!(
        matches!(
            call(&read_token, "task.get", json!({ "task": theirs.id })).await,
            Err(org_core::OrgError::NotFound { .. })
        ),
        "another company's task is not found"
    );
    let today = chrono::Local::now().date_naive();
    store
        .create_sprint(
            &board,
            org_store::sprints::NewSprint {
                org_id: acme.id.clone(),
                name: "Sprint A".into(),
                goal: None,
                goal_id: None,
                starts_on: today,
                ends_on: today + chrono::Duration::days(7),
                spend_cap: None,
            },
        )
        .unwrap();
    let sprints = call(&read_token, "sprint.list", json!({})).await.unwrap();
    assert_eq!(sprints[0]["name"], "Sprint A");
    let got = call(&read_token, "sprint.get", json!({ "sprint": "Sprint A" }))
        .await
        .unwrap();
    assert_eq!(got["total"], 0);
    assert!(call(&read_token, "task.create", json!({ "title": "x" }))
        .await
        .unwrap_err()
        .to_string()
        .contains("only read"));
    assert!(call(&read_token, "sprint.start", json!({ "sprint": "Sprint A" }))
        .await
        .is_err());
    assert_eq!(
        call(&read_token, "org.list", json!({}))
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let (write_token, _) = engine
        .connect_assistant(&board, "Cursor", &acme.id, org_core::cli::Scope::Write)
        .unwrap();
    let made = call(
        &write_token,
        "task.create",
        json!({ "title": "From Cursor" }),
    )
    .await
    .unwrap();
    assert_eq!(made["task"]["orgId"], acme.id.as_str());
    let added = call(
        &write_token,
        "sprint.add",
        json!({ "sprint": "Sprint A", "tasks": &mine.identifier }),
    )
    .await
    .unwrap();
    assert_eq!(added["added"], 1);
    assert!(
        call(
            &write_token,
            "feedback.export",
            json!({ "outDir": "/tmp", "stamp": "x" })
        )
        .await
        .is_err(),
        "never for assistants"
    );
    assert!(call(
        &write_token,
        "task.comment",
        json!({ "task": theirs.id, "body": "hi" })
    )
    .await
    .is_err());

    store.revoke_cli_token(&board, &row.id).unwrap();
    assert!(call(&read_token, "task.list", json!({})).await.is_err());
    let _ = std::fs::remove_dir_all(&root);
}

/// The Board token round-trips through the real macOS Keychain (touches your
/// login keychain; run by hand: `cargo test -p org-cli --test e2e keychain -- --ignored`).
#[test]
#[ignore]
fn keychain_round_trip() {
    let cfg = std::env::temp_dir().join(format!("kite-cli-keychain-{}.json", std::process::id()));
    org_cli::keychain::save(&cfg, "test", "kc_test").unwrap();
    let p = org_cli::Profile { token_in_keychain: true, ..Default::default() };
    assert_eq!(org_cli::profile_token(&cfg, "test", &p).as_deref(), Some("kc_test"));
    org_cli::keychain::forget(&cfg, "test");
    assert_eq!(org_cli::keychain::load(&cfg, "test"), None);
}
