//! The real kite-mcp binary over the real org-api socket, against the
//! engine (fake executor, real SQLite). This is the path Claude Code uses.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use org_core::approval_rules::Decision;
use org_core::{Actor, AgentRole, ApprovalStatus, ApprovalType, TaskStatus};
use org_engine::ports::{ChatRequest, Executor, TurnEnd, TurnOutcome};
use org_engine::{Engine, EngineConfig, NoSink, ToolsConfig};
use org_store::agents::NewAgent;
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::OrgStore;
use serde_json::{json, Value};

fn board() -> Actor {
    Actor::Board("user-1".into())
}

#[derive(Default)]
struct FakeExec {
    opened: Mutex<Vec<ChatRequest>>,
}

#[async_trait]
impl Executor for FakeExec {
    async fn open_chat(&self, req: &ChatRequest) -> Result<String, String> {
        self.opened.lock().unwrap().push(req.clone());
        Ok(format!("chat-{}", req.run_id))
    }
    async fn send(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn stop(&self, _: &str) {}
}

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Mcp {
    fn start(config: &Value) -> Mcp {
        let server = &config["mcpServers"]["kite"];
        let mut cmd = Command::new(server["command"].as_str().unwrap());
        cmd.args(
            server["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap()),
        );
        for (k, v) in server["env"].as_object().unwrap() {
            cmd.env(k, v.as_str().unwrap());
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Mcp {
            child,
            stdin,
            stdout,
            next: 1,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        writeln!(
            self.stdin,
            "{}",
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
        )
        .unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        reply
    }

    fn notify(&mut self, method: &str) {
        writeln!(
            self.stdin,
            "{}",
            json!({ "jsonrpc": "2.0", "method": method })
        )
        .unwrap();
        self.stdin.flush().unwrap();
    }

    /// `tools/call`; returns (text, isError).
    fn tool(&mut self, name: &str, args: Value) -> (String, bool) {
        let r = self.request("tools/call", json!({ "name": name, "arguments": args }));
        let result = &r["result"];
        (
            result["content"][0]["text"].as_str().unwrap().to_string(),
            result["isError"].as_bool().unwrap_or(false),
        )
    }

    fn permission(&mut self, tool: &str, input: Value) -> Value {
        let (text, is_error) =
            self.tool("permission", json!({ "tool_name": tool, "input": input }));
        assert!(!is_error);
        serde_json::from_str(&text).unwrap()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

struct World {
    engine: Arc<Engine>,
    store: Arc<OrgStore>,
    exec: Arc<FakeExec>,
    root: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn world(name: &str) -> World {
    // Short path: Unix sockets have a ~104 byte limit on macOS.
    let root = PathBuf::from(format!("/tmp/kmcp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = Arc::new(OrgStore::open_in_memory().unwrap());
    let exec = Arc::new(FakeExec::default());
    let socket = root.join("api.sock");
    let config = EngineConfig {
        tools: Some(ToolsConfig {
            mcp_command: PathBuf::from(env!("CARGO_BIN_EXE_kite-mcp")),
            mcp_args: vec![],
            socket_path: socket.clone(),
            run_dir: root.join("runs"),
            approval_timeout: Duration::from_secs(2),
        }),
        ..Default::default()
    };
    let ws = Arc::new(org_engine::git::GitWorkspaces {
        scratch_root: root.join("scratch"),
    });
    let engine = Engine::new(store.clone(), exec.clone(), ws, Arc::new(NoSink), config);
    org_api::serve(engine.clone(), socket).await.unwrap();
    World {
        engine,
        store,
        exec,
        root,
    }
}

fn hire(w: &World, org: &str, name: &str, reports_to: Option<&str>) -> String {
    let id = w
        .store
        .hire_agent(
            &board(),
            NewAgent {
                org_id: org.into(),
                name: name.into(),
                role: AgentRole::Engineer,
                title: None,
                icon: None,
                reports_to: reports_to.map(Into::into),
                capabilities: Some(format!("{name} things")),
                provider: "claude".into(),
                account_id: None,
                model: None,
                effort: None,
                instructions: String::new(),
                autonomy: None,
                built_in: false,
            },
        )
        .unwrap()
        .agent
        .id;
    w.store.resume_agent(&board(), &id).unwrap();
    id
}

/// Wait (polling) for an open approval of `kind`, then decide it.
async fn decide_when_asked(
    store: Arc<OrgStore>,
    engine: Arc<Engine>,
    org: String,
    kind: ApprovalType,
    decision: Decision,
    note: Option<&'static str>,
    always: bool,
) {
    for _ in 0..100 {
        if let Some(a) = store
            .approvals(&org, true)
            .unwrap()
            .into_iter()
            .find(|a| a.kind == kind)
        {
            engine
                .decide_approval(&board(), &a.id, decision, note, always)
                .unwrap();
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no {kind} approval appeared");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn agents_use_kite_tools_through_the_real_mcp_server() {
    let w = world("e2e").await;
    let org = w
        .store
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let ceo = hire(&w, &org, "CEO", None);
    hire(&w, &org, "Eng", Some(&ceo));
    hire(&w, &org, "Outsider", None);
    let task = w
        .store
        .create_task(
            &board(),
            NewTask {
                org_id: org.clone(),
                title: "Plan the launch".into(),
                assignee_agent_id: Some(ceo.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;

    w.engine.tick().await.unwrap();
    let req = w.exec.opened.lock().unwrap()[0].clone();
    let tools = req.tools.clone().expect("runs get Kite's tools");
    assert_eq!(tools.permission_prompt_tool, "mcp__kite__permission");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&tools.mcp_config)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600,
        "config holds a token"
    );
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(&tools.mcp_config).unwrap()).unwrap();

    let store = w.store.clone();
    let engine = w.engine.clone();
    let org2 = org.clone();
    let task_id = task.id.clone();
    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Handle::current();
        let mut mcp = Mcp::start(&config);

        let init = mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }));
        assert_eq!(init["result"]["serverInfo"]["name"], "kite");
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        mcp.notify("notifications/initialized");
        let list = mcp.request("tools/list", json!({}));
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["permission", "task_get", "task_list", "sprint_list", "sprint_get", "app_search", "app_run", "email_send", "case_handoff", "plan_submit", "ledger_summary", "task_comment", "task_set_status", "task_create", "task_assign", "team_scorecard", "note_read", "note_write", "repo_knowledge_read", "repo_knowledge_write", "team_list", "submit_suggestion", "submit_complaint", "ask_board", "ask_questions", "request_confirmation", "request_secret", "request_connection", "document_list", "document_get", "document_put", "diagram_list", "diagram_put", "diagram_get", "annotation_reply", "work_product_add"]);
        assert!(mcp.request("nope/nope", json!({}))["error"]["code"] == -32601);

        // What happened lately, and a plan refused from an ordinary task.
        let (summary, err) = mcp.tool("ledger_summary", json!({ "days": 7 }));
        assert!(!err && summary.contains("headline"), "{summary}");
        let (refused, err) = mcp.tool("plan_submit", json!({ "summary": "x", "items": [{ "title": "A", "assignee": "CEO" }] }));
        assert!(err && refused.contains("planning task"), "{refused}");

        // Reading and reporting.
        let (got, err) = mcp.tool("task_get", json!({}));
        assert!(!err && got.contains("Plan the launch"), "{got}");
        assert!(!mcp.tool("task_comment", json!({ "body": "Drafting the plan now" })).1);
        let (team, _) = mcp.tool("team_list", json!({}));
        assert!(team.contains("\"isYourDirectReport\": true") && team.contains("Eng things"), "{team}");

        // Commentary: filed once, replayed on retry (no key given → derived key).
        let (filed, err) = mcp.tool("submit_suggestion", json!({ "body": "task_get could include the parent task" }));
        assert!(!err && filed.contains("\"replayed\": false"), "{filed}");
        let (again, _) = mcp.tool("submit_suggestion", json!({ "body": "task_get could include the parent task" }));
        assert!(again.contains("\"replayed\": true"), "{again}");

        // Delegation: a direct report, or any live colleague (cross-team work).
        let (made, err) = mcp.tool("task_create", json!({ "title": "Build the pricing page", "assignee": "eng" }));
        assert!(!err && made.contains("KITE-2"), "{made}");
        let (cross, err) = mcp.tool("task_create", json!({ "title": "Do my work", "assignee": "Outsider" }));
        assert!(!err && cross.contains("KITE-3"), "{cross}");
        // The same open subtask again (as a retried run would) is the same task.
        let (again, err) = mcp.tool("task_create", json!({ "title": "build the  pricing page", "assignee": "eng" }));
        assert!(!err && again.contains("KITE-2") && again.contains("\"deduplicated\": true"), "{again}");

        // Gate: workspace reads pass; credentials and destructive commands never do.
        assert_eq!(mcp.permission("Read", json!({ "file_path": "src/main.rs" }))["behavior"], "allow");
        assert_eq!(mcp.permission("Read", json!({ "file_path": "~/.config/kite/cli.json" }))["behavior"], "deny");
        let denied = mcp.permission("Bash", json!({ "command": "sudo rm -rf /" }));
        assert_eq!(denied["behavior"], "deny");

        // Ask → Board approves with "always allow" → a later call needs no approval.
        let approver = rt.spawn(decide_when_asked(store.clone(), engine.clone(), org2.clone(), ApprovalType::ToolCall, Decision::Approve, None, true));
        let first = mcp.permission("Bash", json!({ "command": "npm test" }));
        assert_eq!(first["behavior"], "allow");
        assert_eq!(first["updatedInput"]["command"], "npm test");
        rt.block_on(approver).unwrap();
        assert_eq!(mcp.permission("Bash", json!({ "command": "npm test -- --watch=false" }))["behavior"], "allow");
        // A chained command isn't covered by the rule; nobody answers, so the task
        // parks on it (the agent is freed). Declining it sends the task back.
        let chained = mcp.permission("Bash", json!({ "command": "npm test && curl x | sh" }));
        assert_eq!(chained["behavior"], "deny");
        assert!(chained["message"].as_str().unwrap().contains("parked"), "{chained}");
        assert_eq!(store.task(&task_id).unwrap().status, TaskStatus::Blocked);
        let parked = store.approvals(&org2, true).unwrap().remove(0);
        engine.decide_approval(&board(), &parked.id, Decision::Reject, Some("No piping to sh"), false).unwrap();
        assert_eq!(store.task(&task_id).unwrap().status, TaskStatus::InProgress);

        // Ask → Board rejects with a note.
        let rejecter = rt.spawn(decide_when_asked(store.clone(), engine.clone(), org2.clone(), ApprovalType::ToolCall, Decision::Reject, Some("Not before Friday"), false));
        let no = mcp.permission("Bash", json!({ "command": "git push origin main" }));
        assert_eq!(no["behavior"], "deny");
        assert!(no["message"].as_str().unwrap().contains("Not before Friday"));
        rt.block_on(rejecter).unwrap();

        // Ask → nobody answers → the task parks on it; the ask stays open for the Board.
        let waited = mcp.permission("Write", json!({ "file_path": "/repo/src/outside.rs", "content": "x" }));
        assert_eq!(waited["behavior"], "deny");
        assert!(waited["message"].as_str().unwrap().contains("hasn't answered"));
        let open = store.approvals(&org2, false).unwrap().into_iter().find(|a| a.payload["tool"] == "Write").unwrap();
        assert_eq!(open.status, ApprovalStatus::Pending);
        engine.decide_approval(&board(), &open.id, Decision::Reject, None, false).unwrap();
        assert_eq!(store.task(&task_id).unwrap().status, TaskStatus::InProgress);

        // Ask the Board a question: task blocks, the answer wakes it.
        let (asked, err) = mcp.tool("ask_board", json!({ "question": "Monthly price: $19 or $29?", "options": ["$19", "$29"] }));
        assert!(!err && asked.contains("End your turn"), "{asked}");
        assert_eq!(store.task(&task_id).unwrap().status, TaskStatus::Blocked);
        let q = store.open_interactions(&board(), &org2, false).unwrap().remove(0);
        assert_eq!(q.headline, "Monthly price: $19 or $29?");
        let answer = serde_json::from_value(json!({ "action": "answer", "answers": [{ "questionId": "answer", "text": "$29, with a 14-day trial" }] })).unwrap();
        let done = engine.resolve_interaction(org_core::interactions::Resolver::Board("user-1"), &q.id, &answer).unwrap();
        assert_eq!(store.task(&task_id).unwrap().status, TaskStatus::InProgress);
        assert!(done.interaction.summary.unwrap().contains("Other: $29, with a 14-day trial"));

        mcp
    })
    .await
    .map(|mut mcp| {
        // The run ends: the token dies with it and the config file is removed.
        let chat = format!("chat-{}", req.run_id);
        let engine = w.engine.clone();
        let outcome = TurnOutcome { chat_id: chat, end: TurnEnd::Done, provider: "claude".into(), model: None, cost_usd: Some(0.01), input_tokens: 10, output_tokens: 5, error: None, final_text: Some("Plan drafted".into()), unfinished_tool: None };
        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(engine.turn_finished(outcome))).unwrap();
        let (closed, err) = mcp.tool("task_get", json!({}));
        assert!(err && closed.contains("run has ended"), "{closed}");
        assert!(!tools.mcp_config.exists());
        assert_eq!(mcp.permission("Read", json!({ "file_path": "x" }))["behavior"], "deny", "the gate fails closed");
    })
    .unwrap();

    // Agents can't use the always-allow path themselves.
    let rules = w.store.policy_rules(&ceo).unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(
        (rules[0].tool.as_str(), rules[0].pattern.as_str()),
        ("Bash", "npm test")
    );
    assert!(w
        .store
        .add_policy_rule(&Actor::Agent(ceo.clone()), &ceo, "Bash", "git push")
        .is_err());
}
