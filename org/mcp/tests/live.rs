//! Live end to end with real Claude Code on YOUR login (one small haiku
//! task). Opt-in:
//!
//! ```bash
//! cd org && cargo test -p kite-mcp --test live -- --ignored --nocapture
//! ```
//!
//! Real agent runtime + RuntimeExecutor, real org engine, real git worktree,
//! kite-mcp + policy gate over the real socket. Proves the wiring the app
//! uses (step 5) works against the actual CLI, not just the fakes.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use agent_core::{Chat, Turn};
use agent_runtime::{AgentRuntime, RuntimeSink};
use agent_store::AgentStore;
use agent_supervisor::Supervisor;
use org_core::{Actor, AgentRole, RunStatus, TaskStatus};
use org_engine::git::GitWorkspaces;
use org_engine::runtime_exec::{outcome_from_turn, RuntimeExecutor};
use org_engine::{Engine, EngineConfig, NoSink, ToolsConfig};
use org_store::agents::NewAgent;
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::OrgStore;

/// Forwards finished turns to the engine, like the app's TauriSink.
struct Forward(OnceLock<Arc<Engine>>, tokio::runtime::Handle);
impl RuntimeSink for Forward {
    fn turn_updated(&self, turn: &Turn) {
        if let (Some(engine), Some(outcome)) = (self.0.get(), outcome_from_turn(turn, "claude")) {
            let engine = engine.clone();
            self.1.spawn(async move {
                engine.turn_finished(outcome).await.unwrap();
            });
        }
    }
    fn chat_updated(&self, _: &Chat) {}
    fn queue_changed(&self, _: &str, _: usize) {}
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn live_claude_completes_an_org_task_through_the_gate() {
    let root = PathBuf::from(format!("/tmp/klive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "Founder"]);
    git(&repo, &["config", "user.email", "founder@example.com"]);
    std::fs::write(repo.join("README.md"), "probe\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);

    let agent_store = Arc::new(AgentStore::open_in_memory().unwrap());
    let (supervisor, _) = Supervisor::new(None);
    let forward = Arc::new(Forward(OnceLock::new(), tokio::runtime::Handle::current()));
    let runtime = AgentRuntime::new(agent_store.clone(), supervisor, forward.clone());

    let store = Arc::new(OrgStore::open_in_memory().unwrap());
    let socket = root.join("api.sock");
    let config = EngineConfig {
        tools: Some(ToolsConfig {
            mcp_command: PathBuf::from(env!("CARGO_BIN_EXE_kite-mcp")),
            mcp_args: vec![],
            socket_path: socket.clone(),
            run_dir: root.join("runs"),
            approval_timeout: Duration::from_secs(20),
        }),
        ..Default::default()
    };
    let engine = Engine::new(
        store.clone(),
        Arc::new(RuntimeExecutor {
            runtime,
            store: agent_store,
        }),
        Arc::new(GitWorkspaces {
            scratch_root: root.join("scratch"),
        }),
        Arc::new(NoSink),
        config,
    );
    let _ = forward.0.set(engine.clone());
    org_api::serve(engine.clone(), socket).await.unwrap();

    let board = Actor::Board("board".into());
    let org = store
        .create_org(
            &board,
            NewOrg {
                name: "Probe".into(),
                repo_path: Some(repo.to_string_lossy().into()),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let agent = store
        .hire_agent(
            &board,
            NewAgent {
                org_id: org.clone(),
                name: "Eng".into(),
                role: AgentRole::Engineer,
                title: None,
                icon: None,
                reports_to: None,
                capabilities: None,
                provider: "claude".into(),
                account_id: None,
                model: Some("haiku".into()),
                effort: None,
                instructions: "Be brief. Use the Write tool for files; don't use the shell.".into(),
                autonomy: Some(1),
                built_in: false,
            },
        )
        .unwrap()
        .agent
        .id;
    engine.resume_agent(&board, &agent).unwrap();
    let task = store
        .create_task(
            &board,
            NewTask {
                org_id: org.clone(),
                title: "Create hello.txt".into(),
                description: Some("Create a file named hello.txt containing exactly: hi".into()),
                assignee_agent_id: Some(agent.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;

    assert_eq!(engine.tick().await.unwrap().len(), 1);
    let mut status = TaskStatus::InProgress;
    for _ in 0..240 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        status = store.task(&task.id).unwrap().status;
        if status != TaskStatus::InProgress {
            break;
        }
    }
    let comments = store.comments(&task.id).unwrap();
    for c in &comments {
        eprintln!("[comment] {:?}: {}", c.author, c.body);
    }
    assert_eq!(
        status,
        TaskStatus::InReview,
        "task should be waiting for review"
    );

    let t = store.task(&task.id).unwrap();
    let wt = PathBuf::from(t.worktree_path.clone().unwrap());
    let run = store
        .runs(&org_store::runs::RunQuery {
            org_id: org.clone(),
            ..Default::default()
        })
        .unwrap()
        .remove(0);
    eprintln!(
        "[run] {:?} cost {} tokens in/out {}/{}",
        run.status, run.cost, run.input_tokens, run.output_tokens
    );
    assert_eq!(run.status, RunStatus::Succeeded);
    assert!(
        run.cost.micros() > 0,
        "cost was recorded from the real turn"
    );
    assert!(
        engine
            .result_summary(&task.id)
            .unwrap()
            .diff
            .unwrap()
            .files_changed
            >= 1
    );

    engine.accept_result(&board, &task.id).unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.join("hello.txt"))
            .unwrap()
            .trim(),
        "hi"
    );
    assert!(!wt.exists());
    eprintln!("[repo] {}", git(&repo, &["log", "--oneline", "-3"]));
    let _ = std::fs::remove_dir_all(&root);
}
