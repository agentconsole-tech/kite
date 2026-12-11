//! Board (dotted) calls from a process Kite started are refused before the
//! token is read; the same call from outside Kite's process tree reaches the
//! Board API. Skipped when `python3` isn't installed.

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

/// One request line from a child process (python3), its reply line.
fn ask_from_child(sock: &std::path::Path, line: &str) -> String {
    let script = "import socket,sys\ns=socket.socket(socket.AF_UNIX)\ns.connect(sys.argv[1])\ns.sendall((sys.argv[2]+'\\n').encode())\nprint(s.makefile().readline().strip())";
    let out = std::process::Command::new("python3").args(["-c", script]).arg(sock).arg(line).output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn board_calls_from_kites_own_children_are_refused() {
    if std::process::Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not installed; skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("kp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let engine = Engine::new(
        Arc::new(org_store::OrgStore::open_in_memory().unwrap()),
        Arc::new(NoRuntime),
        Arc::new(GitWorkspaces { scratch_root: dir.join("s") }),
        Arc::new(NoSink),
        EngineConfig::default(),
    );
    let guarded = dir.join("g.sock");
    let open = dir.join("o.sock");
    org_api::serve(engine.clone(), guarded.clone()).await.unwrap();
    org_api::serve_with(engine, open.clone(), org_api::ServeOptions { refuse_board_from_children: false }).await.unwrap();

    let board = r#"{"token":"kc_nope","method":"task.list","params":{}}"#;
    let tools = r#"{"method":"tools/list"}"#;
    let (refused, agent_tools, unguarded) = tokio::task::spawn_blocking(move || {
        (ask_from_child(&guarded, board), ask_from_child(&guarded, tools), ask_from_child(&open, board))
    })
    .await
    .unwrap();
    assert!(refused.contains("forbidden") && refused.contains("processes Kite started"), "{refused}");
    assert!(agent_tools.contains("\"ok\":true"), "agent-side calls still work: {agent_tools}");
    // Without the check the call reaches the Board API (and fails on the bad token instead).
    assert!(!unguarded.contains("processes Kite started"), "{unguarded}");
    assert!(!org_api::descends_from_us(std::process::id() as i32), "this process isn't its own child");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An executor that reports a chosen process as every run's CLI.
struct PidRuntime(std::sync::Mutex<Option<u32>>);
#[async_trait]
impl Executor for PidRuntime {
    async fn open_chat(&self, _req: &ChatRequest) -> Result<String, String> {
        Err("no runtime".into())
    }
    async fn send(&self, _chat_id: &str, _prompt: &str) -> Result<(), String> {
        Err("no runtime".into())
    }
    async fn stop(&self, _chat_id: &str) {}
    fn run_pid(&self, _chat_id: &str) -> Option<u32> {
        *self.0.lock().unwrap()
    }
}

/// A run token works only from inside its run's process tree.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_token_only_works_inside_its_run() {
    if std::process::Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not installed; skipped");
        return;
    }
    use org_core::{Actor, AgentRole, Money, RunSource};
    let dir = std::env::temp_dir().join(format!("kr-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(org_store::OrgStore::open_in_memory().unwrap());
    let board = Actor::Board("u".into());
    let org = store.create_org(&board, org_store::orgs::NewOrg { name: "Acme".into(), ..Default::default() }).unwrap().id;
    let agent = store
        .hire_agent(&board, org_store::agents::NewAgent {
            org_id: org.clone(), name: "Eng".into(), role: AgentRole::Engineer, title: None, icon: None, reports_to: None,
            capabilities: None, provider: "claude".into(), account_id: None, model: None, effort: None,
            instructions: String::new(), autonomy: None, built_in: false,
        })
        .unwrap()
        .agent
        .id;
    store.resume_agent(&board, &agent).unwrap();
    let task = store.create_task(&board, org_store::tasks::NewTask { org_id: org.clone(), title: "T".into(), assignee_agent_id: Some(agent.clone()), ..Default::default() }).unwrap().task.id;
    let run = store.queue_run(&Actor::System, org_store::runs::NewRun { agent_id: agent.clone(), task_id: Some(task.clone()), source: RunSource::Scheduler, estimate: Money::ZERO }).unwrap().run.unwrap().id;
    store.checkout_task(&agent, &task, &run, None).unwrap();
    store.start_run(&run, Some("chat-1")).unwrap();

    let exec = Arc::new(PidRuntime(std::sync::Mutex::new(None)));
    let engine = Engine::new(store, exec.clone(), Arc::new(GitWorkspaces { scratch_root: dir.join("s") }), Arc::new(NoSink), EngineConfig::default());
    let token = engine.tokens.issue(org_engine::tools::RunContext { run_id: run, agent_id: agent, org_id: org, task_id: Some(task), workdir: dir.clone() });
    let sock = dir.join("r.sock");
    org_api::serve(engine, sock.clone()).await.unwrap();
    let call = format!(r#"{{"token":"{token}","method":"task_get","params":{{}}}}"#);

    // The run's process is this test process: the python client is inside its tree.
    *exec.0.lock().unwrap() = Some(std::process::id());
    let (s2, c2) = (sock.clone(), call.clone());
    let inside = tokio::task::spawn_blocking(move || ask_from_child(&s2, &c2)).await.unwrap();
    assert!(inside.contains("\"ok\":true"), "{inside}");

    // The run's process is an unrelated sibling: the same token is refused.
    let mut sibling = std::process::Command::new("sleep").arg("5").spawn().unwrap();
    *exec.0.lock().unwrap() = Some(sibling.id());
    let outside = tokio::task::spawn_blocking(move || ask_from_child(&sock, &call)).await.unwrap();
    let _ = sibling.kill();
    let _ = sibling.wait();
    assert!(outside.contains("forbidden") && outside.contains("outside its run"), "{outside}");
    let _ = std::fs::remove_dir_all(&dir);
}
