//! Delegation prompts and follow-ups: a manager is told its team, must name a
//! report when it delegates, gets woken when the report's task finishes, and a
//! Board note on finished work sends it back. Uses the same fake executor and
//! real store as `engine.rs`; kept separate so the delegation rules read on
//! their own.
//!
//! Run with `cargo test -p org-engine --test delegation`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use org_core::{Actor, AgentRole, TaskStatus};
use org_engine::ports::{ChatRequest, Executor, TurnEnd, TurnOutcome};
use org_engine::{Engine, EngineConfig, NoSink};
use org_store::agents::NewAgent;
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::work::NewProject;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("user-1".into())
}

#[derive(Default)]
struct FakeExec {
    sent: Mutex<Vec<(String, String)>>,
    next: Mutex<u32>,
    /// What `interrupted_tool` reports for any chat.
    interrupted: Mutex<Option<String>>,
}

#[async_trait]
impl Executor for FakeExec {
    async fn open_chat(&self, req: &ChatRequest) -> Result<String, String> {
        if let Some(c) = &req.resume_chat {
            return Ok(c.clone());
        }
        let mut n = self.next.lock().unwrap();
        *n += 1;
        Ok(format!("chat-{n}"))
    }
    async fn send(&self, chat_id: &str, prompt: &str) -> Result<(), String> {
        self.sent
            .lock()
            .unwrap()
            .push((chat_id.into(), prompt.into()));
        Ok(())
    }
    async fn stop(&self, _chat_id: &str) {}
    fn interrupted_tool(&self, _chat_id: &str) -> Option<String> {
        self.interrupted.lock().unwrap().clone()
    }
}

impl FakeExec {
    fn last_sent(&self) -> (String, String) {
        self.sent
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("nothing sent")
    }
}

struct World {
    engine: Arc<Engine>,
    exec: Arc<FakeExec>,
    store: Arc<OrgStore>,
    org: String,
    _tmp: TempDir,
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn world(name: &str) -> World {
    world_with(name, EngineConfig::default())
}

fn world_with(name: &str, config: EngineConfig) -> World {
    let root = std::env::temp_dir().join(format!("org-delegation-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let store = Arc::new(OrgStore::open_in_memory().unwrap());
    let org = store
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let exec = Arc::new(FakeExec::default());
    let ws = Arc::new(org_engine::git::GitWorkspaces {
        scratch_root: root.join("scratch"),
    });
    let engine = Engine::new(
        store.clone(),
        exec.clone(),
        ws,
        Arc::new(NoSink),
        config,
    );
    World {
        engine,
        exec,
        store,
        org,
        _tmp: TempDir(root),
    }
}

impl World {
    fn hire(&self, name: &str, reports_to: Option<&str>) -> String {
        let id = self
            .store
            .hire_agent(
                &board(),
                NewAgent {
                    org_id: self.org.clone(),
                    name: name.into(),
                    role: AgentRole::Engineer,
                    title: None,
                    icon: None,
                    reports_to: reports_to.map(Into::into),
                    capabilities: None,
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
        self.engine.resume_agent(&board(), &id).unwrap();
        id
    }

    fn task(&self, title: &str, agent: &str) -> org_core::Task {
        self.store
            .create_task(
                &board(),
                NewTask {
                    org_id: self.org.clone(),
                    title: title.into(),
                    description: Some(format!("Please {title}.")),
                    assignee_agent_id: Some(agent.into()),
                    ..Default::default()
                },
            )
            .unwrap()
            .task
    }

    async fn finish(&self, chat: &str, text: &str) {
        self.engine
            .turn_finished(TurnOutcome {
                chat_id: chat.into(),
                end: TurnEnd::Done,
                provider: "claude".into(),
                model: Some("opus".into()),
                cost_usd: None,
                input_tokens: 1,
                output_tokens: 1,
                error: None,
                final_text: Some(text.into()),
                unfinished_tool: None,
            })
            .await
            .unwrap();
    }

    fn token_for(&self, chat: &str) -> String {
        let run = self.store.run_by_chat(chat).unwrap().expect("run");
        let task = self.store.task(run.task_id.as_deref().unwrap()).unwrap();
        self.engine.tokens.issue(org_engine::tools::RunContext {
            run_id: run.id,
            agent_id: run.agent_id,
            org_id: run.org_id,
            task_id: run.task_id,
            workdir: PathBuf::from(task.worktree_path.unwrap()),
        })
    }

    /// The manager whose run is `chat` delegates `title` to `assignee`.
    async fn delegate(&self, chat: &str, title: &str, assignee: &str) -> org_core::Task {
        let token = self.token_for(chat);
        let made = self
            .engine
            .call_tool(
                &token,
                "task_create",
                serde_json::json!({ "title": title, "assignee": assignee }),
            )
            .await
            .expect("delegated");
        self.store
            .task_by_identifier(made["identifier"].as_str().unwrap())
            .unwrap()
    }
}

#[tokio::test]
async fn managers_see_their_team_and_must_name_a_report_when_delegating() {
    let w = world("prompt");
    let lead = w.hire("Lead", None);
    let eng = w.hire("Engineer", Some(&lead));

    let t = w.task("ship the fix", &lead);
    w.engine.tick().await.unwrap();
    let (chat, prompt) = w.exec.last_sent();
    assert!(
        prompt.contains("You report to the Board (the human founder)"),
        "{prompt}"
    );
    assert!(
        prompt.contains("## Your team") && prompt.contains("Your direct reports: Engineer"),
        "{prompt}"
    );
    assert!(
        prompt.contains("not in a project with a repository") && prompt.contains("don't create a worktree of your own"),
        "{prompt}"
    );

    let token = w.token_for(&chat);
    let refused = w
        .engine
        .call_tool(
            &token,
            "task_create",
            serde_json::json!({ "title": "write tests" }),
        )
        .await
        .expect_err("a manager must name who owns the work");
    assert!(refused.to_string().contains("direct reports"), "{refused}");

    // Its own name keeps work on itself; a direct report gets the delegated one.
    let mine = w
        .engine
        .call_tool(
            &token,
            "task_create",
            serde_json::json!({ "title": "keep this", "assignee": "Lead" }),
        )
        .await
        .unwrap();
    let made = w
        .store
        .task_by_identifier(mine["identifier"].as_str().unwrap())
        .unwrap();
    assert_eq!(made.assignee_agent_id.as_deref(), Some(lead.as_str()));

    let theirs = w
        .engine
        .call_tool(
            &token,
            "task_create",
            serde_json::json!({ "title": "write the fix", "assignee": "Engineer" }),
        )
        .await
        .unwrap();
    let made = w
        .store
        .task_by_identifier(theirs["identifier"].as_str().unwrap())
        .unwrap();
    assert_eq!(made.assignee_agent_id.as_deref(), Some(eng.as_str()));

    // Naming a project binds the delegated task to that project's repository.
    let project = w
        .store
        .create_project(
            &board(),
            NewProject {
                org_id: w.org.clone(),
                name: "ZeroTo60".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let bound = w
        .engine
        .call_tool(
            &token,
            "task_create",
            serde_json::json!({ "title": "in the repo", "assignee": "Engineer", "project": "ZeroTo60" }),
        )
        .await
        .unwrap();
    let made = w
        .store
        .task_by_identifier(bound["identifier"].as_str().unwrap())
        .unwrap();
    assert_eq!(made.project_id.as_deref(), Some(project.id.as_str()));

    // A report sees the real reporting line, not the Board.
    let r = w.task("do the work", &eng);
    w.engine.tick().await.unwrap();
    let (_, prompt) = w.exec.last_sent();
    assert!(prompt.contains("You report to Lead."), "{prompt}");

    // Silence unused fields on purpose: the tasks are read through the store.
    let _ = (t, r);
}

#[tokio::test]
async fn a_manager_can_bring_in_an_agent_outside_its_reporting_line() {
    let w = world("collaborate");
    let lead = w.hire("Lead", None);
    let _engineer = w.hire("Engineer", Some(&lead));
    let designer = w.hire("Designer", None);

    let t = w.task("improve the inbox", &lead);
    w.engine.tick().await.unwrap();
    let (chat, prompt) = w.exec.last_sent();
    assert!(
        prompt.contains("You can also bring in any other agent"),
        "{prompt}"
    );
    let token = w.token_for(&chat);
    let made = w
        .engine
        .call_tool(
            &token,
            "task_create",
            serde_json::json!({ "title": "design the inbox", "assignee": "Designer" }),
        )
        .await
        .expect("a peer can own the work");
    let child = w
        .store
        .task_by_identifier(made["identifier"].as_str().unwrap())
        .unwrap();
    assert_eq!(child.assignee_agent_id.as_deref(), Some(designer.as_str()));

    // The individual agent that gets work without having reports is told how to
    // bring in a colleague too, so collaboration doesn't depend on a team tree.
    w.finish(&chat, "Delegated the design.").await;
    w.engine.tick().await.unwrap();
    let (_, prompt) = w.exec.last_sent();
    assert!(
        prompt.contains("## Collaborating") && prompt.contains("any agent in the company"),
        "{prompt}"
    );
    let _ = t;
}

#[tokio::test]
async fn a_finished_subtask_wakes_its_manager_to_review() {
    let w = world("wake");
    let lead = w.hire("Lead", None);
    let eng = w.hire("Engineer", Some(&lead));
    let parent = w.task("ship the release", &lead);

    w.engine.tick().await.unwrap();
    let (chat, _) = w.exec.last_sent();
    let token = w.token_for(&chat);
    let made = w
        .engine
        .call_tool(
            &token,
            "task_create",
            serde_json::json!({ "title": "fix the bug", "assignee": "Engineer" }),
        )
        .await
        .unwrap();
    let child_ident = made["identifier"].as_str().unwrap().to_string();
    let child = w.store.task_by_identifier(&child_ident).unwrap();
    assert_eq!(child.assignee_agent_id.as_deref(), Some(eng.as_str()));

    // The manager ends its turn after delegating: the parent waits on the child.
    w.finish(&chat, "Delegated the fix.").await;
    assert_eq!(
        w.store.task(&parent.id).unwrap().status,
        TaskStatus::Blocked,
        "the parent isn't ready for review before the delegated work lands"
    );
    let notes = w.store.comments(&parent.id).unwrap();
    assert!(
        notes.iter().any(|c| c.author == Actor::System
            && c.body.contains("Waiting on")
            && c.body.contains(&child_ident)),
        "{notes:?}"
    );

    // The report's run starts and finishes.
    w.engine.tick().await.unwrap();
    let (child_chat, _) = w.exec.last_sent();
    w.finish(&child_chat, "Fixed it.").await;

    let after = w.store.task(&parent.id).unwrap();
    assert_eq!(
        after.status,
        TaskStatus::Todo,
        "the manager is released to review the child"
    );
    let notes = w.store.comments(&parent.id).unwrap();
    assert!(
        notes
            .iter()
            .any(|c| c.author == Actor::System && c.body.contains(&child_ident)),
        "{notes:?}"
    );

    // The manager's next run carries the child's result.
    w.engine.tick().await.unwrap();
    let (_, prompt) = w.exec.last_sent();
    assert!(
        prompt.contains(&child_ident) && prompt.contains("Work you delegated"),
        "{prompt}"
    );
}

#[tokio::test]
async fn a_board_note_on_finished_work_sends_it_back() {
    let w = world("send-back");
    let a = w.hire("Engineer", None);
    let t = w.task("add the docs", &a);

    w.engine.tick().await.unwrap();
    let (chat, _) = w.exec.last_sent();
    w.finish(&chat, "Done.").await;
    assert_eq!(w.store.task(&t.id).unwrap().status, TaskStatus::InReview);

    let sent = w
        .engine
        .send_message(&board(), &t.id, "Please also cover the API.")
        .unwrap();
    assert!(sent.comment.is_some(), "{sent:?}");
    assert_eq!(
        w.store.task(&t.id).unwrap().status,
        TaskStatus::InProgress,
        "the note reopens the task"
    );

    w.engine.tick().await.unwrap();
    let (_, prompt) = w.exec.last_sent();
    assert!(prompt.contains("Please also cover the API."), "{prompt}");
}

// ─── Liveness: a manager can't be parked forever ─────────────────────────────
// A child that can't move never reports back, so the wake in
// `note_delegated_result` never comes. The orchestrator bounds the wait
// instead of leaving the parent `blocked` for good.

#[tokio::test]
async fn a_cancelled_subtask_releases_its_manager() {
    let w = world("cancelled-child");
    let lead = w.hire("Lead", None);
    let eng = w.hire("Engineer", Some(&lead));
    let parent = w.task("ship the release", &lead);

    w.engine.tick().await.unwrap();
    let (chat, _) = w.exec.last_sent();
    let child = w.delegate(&chat, "fix the bug", "Engineer").await;
    w.finish(&chat, "Delegated.").await;
    assert_eq!(
        w.store.task(&parent.id).unwrap().status,
        TaskStatus::Blocked
    );

    // The Board drops the child; no turn will ever report it back.
    w.store
        .transition_task(&board(), &child.id, TaskStatus::Cancelled, None)
        .unwrap();
    w.engine.tick().await.unwrap();

    let after = w.store.task(&parent.id).unwrap().status;
    assert!(
        matches!(after, TaskStatus::Todo | TaskStatus::InProgress),
        "a cancelled child can't strand its manager (left {after:?})"
    );
    let notes = w.store.comments(&parent.id).unwrap();
    assert!(
        notes
            .iter()
            .any(|c| c.author == Actor::System && c.body.contains("Nothing is left to wait on")),
        "{notes:?}"
    );
    let _ = eng;
}

#[tokio::test]
async fn a_child_with_no_assignee_wakes_its_manager_at_once() {
    let w = world("unassigned-child");
    let lead = w.hire("Lead", None);
    let parent = w.task("ship the release", &lead);

    w.engine.tick().await.unwrap();
    let (chat, _) = w.exec.last_sent();
    // The Board parks a child under the manager with nobody to do it: the
    // orchestrator never starts it, so waiting can't end on its own.
    let child = w
        .store
        .create_task(
            &board(),
            NewTask {
                org_id: w.org.clone(),
                parent_id: Some(parent.id.clone()),
                title: "nobody's work".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    w.finish(&chat, "Delegated.").await;
    assert_eq!(
        w.store.task(&parent.id).unwrap().status,
        TaskStatus::Blocked
    );

    w.engine.tick().await.unwrap();

    let after = w.store.task(&parent.id).unwrap().status;
    assert!(
        matches!(after, TaskStatus::Todo | TaskStatus::InProgress),
        "a child with no owner can't be waited on (left {after:?})"
    );
    let notes = w.store.comments(&parent.id).unwrap();
    assert!(
        notes.iter().any(|c| c.author == Actor::System
            && c.body.contains(&child.identifier)
            && c.body.contains("no one assigned")),
        "{notes:?}"
    );
}

#[tokio::test]
async fn a_paused_report_wakes_its_manager_after_the_window() {
    // A zero window stands in for the 30 minutes a real park gets.
    let w = world_with(
        "paused-child",
        EngineConfig {
            delegation_wait_after: Duration::ZERO,
            ..Default::default()
        },
    );
    let lead = w.hire("Lead", None);
    let eng = w.hire("Engineer", Some(&lead));
    let parent = w.task("ship the release", &lead);

    w.engine.tick().await.unwrap();
    let (chat, _) = w.exec.last_sent();
    let child = w.delegate(&chat, "fix the bug", "Engineer").await;
    w.finish(&chat, "Delegated.").await;
    w.engine
        .pause_agent(&board(), &eng, Some("Budget review"))
        .await
        .unwrap();

    w.engine.tick().await.unwrap();

    let after = w.store.task(&parent.id).unwrap().status;
    assert!(
        matches!(after, TaskStatus::Todo | TaskStatus::InProgress),
        "a paused report is reported, not waited on forever (left {after:?})"
    );
    let notes = w.store.comments(&parent.id).unwrap();
    assert!(
        notes.iter().any(|c| c.author == Actor::System
            && c.body.contains(&child.identifier)
            && c.body.contains("paused")),
        "{notes:?}"
    );
}

#[tokio::test]
async fn a_fresh_wait_on_a_child_that_can_start_is_left_alone() {
    let w = world("starting-child");
    let lead = w.hire("Lead", None);
    let eng = w.hire("Engineer", Some(&lead));
    let parent = w.task("ship the release", &lead);

    w.engine.tick().await.unwrap();
    let (chat, _) = w.exec.last_sent();
    w.delegate(&chat, "fix the bug", "Engineer").await;
    w.finish(&chat, "Delegated.").await;

    // The child is eligible and the window hasn't passed: the manager waits.
    w.engine.tick().await.unwrap();
    assert_eq!(
        w.store.task(&parent.id).unwrap().status,
        TaskStatus::Blocked,
        "a child that can still report back keeps its manager parked"
    );
    let _ = eng;
}

// ─── Deadlock: a review that only the blocked parent can do ──────────────────
// A parks on B's task; B is blocked by C; C is in review waiting for A's own
// run. No report can ever arrive, so the engine breaks the loop by waking A.

#[tokio::test]
async fn a_review_only_the_blocked_parent_can_do_breaks_the_loop() {
    let w = world("review-cycle");
    let lead = w.hire("Lead", None);
    let eng = w.hire("Engineer", Some(&lead));
    let parent = w.task("ship the release", &lead);

    // The lead's own child is in review: its parent's run is what reviews it.
    let review = w
        .store
        .create_task(
            &board(),
            NewTask {
                org_id: w.org.clone(),
                parent_id: Some(parent.id.clone()),
                title: "Write the notes".into(),
                assignee_agent_id: Some(lead.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    for st in [TaskStatus::InProgress, TaskStatus::InReview] {
        w.store
            .transition_task(&board(), &review.id, st, None)
            .unwrap();
    }

    // The engineer's task waits for that review.
    let delegated = w
        .store
        .create_task(
            &board(),
            NewTask {
                org_id: w.org.clone(),
                parent_id: Some(parent.id.clone()),
                title: "Fix the bug".into(),
                assignee_agent_id: Some(eng.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    // The dependency is legal while the parent still runs; the loop is closed
    // when the parent parks on the delegated child.
    w.store
        .add_blocker(&board(), &delegated.id, &review.id)
        .unwrap();
    w.store
        .park_on_children(&Actor::System, &parent.id)
        .unwrap();

    w.engine.tick().await.unwrap();

    let after = w.store.task(&parent.id).unwrap().status;
    assert!(
        matches!(after, TaskStatus::Todo | TaskStatus::InProgress),
        "the blocked parent is woken to do the review it alone can do (left {after:?})"
    );
    let notes = w.store.comments(&parent.id).unwrap();
    assert!(
        notes.iter().any(|c| c.author == Actor::System
            && c.body.contains("Deadlock")
            && c.body.contains(&review.identifier)
            && c.body.contains(&delegated.identifier)),
        "{notes:?}"
    );

    // One wake per review: parking again before the child moves doesn't nudge
    // the manager a second time for the same child.
    let live = w.store.task_queue(&parent.id).unwrap().live_run_id;
    if let Some(run) = live {
        let chat = w.store.run(&run).unwrap().chat_id.expect("chat");
        w.finish(&chat, "Reviewed it.").await;
        assert_eq!(
            w.store.task(&parent.id).unwrap().status,
            TaskStatus::Blocked,
            "the manager parks again while the delegated work is open"
        );
        w.engine.tick().await.unwrap();
        let wakes = w
            .store
            .comments(&parent.id)
            .unwrap()
            .iter()
            .filter(|c| c.body.contains("Deadlock"))
            .count();
        assert_eq!(wakes, 1, "the same review must not wake the manager twice");
    }
}

/// A run past the time limit is stopped; its turn is recorded as timed out with
/// an uncertain outcome, goes to the Board and isn't retried by itself.
#[tokio::test]
async fn a_run_past_the_time_limit_is_stopped_and_escalated() {
    let w = world_with(
        "time-limit",
        EngineConfig {
            run_time_limit: Some(std::time::Duration::ZERO),
            ..EngineConfig::default()
        },
    );
    let eng = w.hire("Eng", None);
    let t = w.task("refactor the parser", &eng);
    assert_eq!(w.engine.tick().await.unwrap().len(), 1);
    let (chat, _) = w.exec.last_sent();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert_eq!(w.engine.stop_overdue_runs().await.unwrap(), 1, "stopped once");
    assert_eq!(w.engine.stop_overdue_runs().await.unwrap(), 0, "not stopped twice within the grace");
    // The killed process reports an interrupted turn.
    w.engine
        .turn_finished(TurnOutcome {
            chat_id: chat.clone(),
            end: TurnEnd::Interrupted,
            provider: "claude".into(),
            model: None,
            cost_usd: None,
            input_tokens: 0,
            output_tokens: 0,
            error: None,
            final_text: None,
            unfinished_tool: None,
        })
        .await
        .unwrap();
    let run = w.store.run_by_chat(&chat).unwrap().unwrap();
    assert_eq!(run.status, org_core::RunStatus::TimedOut);
    let rec = w.store.open_recovery(&t.id).unwrap().expect("a recovery for the Board");
    assert_eq!(rec.status, "needs_board");
    assert!(rec.uncertain_tool.is_some());
    assert!(w.engine.tick().await.unwrap().is_empty(), "not retried by itself");
}

/// After a restart, a run Kite closed on mid-tool isn't retried: it goes to the
/// Board naming the tool. One that wasn't mid-tool keeps its bounded retry.
#[tokio::test]
async fn a_crash_mid_tool_goes_to_the_board() {
    let w = world("crash-tool");
    let eng = w.hire("Eng", None);
    let t = w.task("deploy the site", &eng);
    assert_eq!(w.engine.tick().await.unwrap().len(), 1);
    let (chat, _) = w.exec.last_sent();
    let run = w.store.run_by_chat(&chat).unwrap().unwrap();
    // What reopening the store after a crash records for the live run.
    w.store.finish_run(&run.id, org_core::RunStatus::Failed, Some(org_store::INTERRUPTED_RUN)).unwrap();
    w.store
        .record_failure(&t.id, &eng, &run.id, org_core::recovery::Cause::Transient, org_store::INTERRUPTED_RUN, None, org_core::recovery::Plan::RetryIn(0), None)
        .unwrap();

    assert_eq!(w.engine.escalate_uncertain_crashes().unwrap(), 0, "nothing was mid-tool");
    assert_eq!(w.store.open_recovery(&t.id).unwrap().unwrap().status, "retrying");

    *w.exec.interrupted.lock().unwrap() = Some("Bash".into());
    assert_eq!(w.engine.escalate_uncertain_crashes().unwrap(), 1);
    let rec = w.store.open_recovery(&t.id).unwrap().unwrap();
    assert_eq!((rec.status.as_str(), rec.uncertain_tool.as_deref()), ("needs_board", Some("Bash")));
    assert!(w.engine.tick().await.unwrap().is_empty(), "not retried by itself");
    assert_eq!(w.engine.escalate_uncertain_crashes().unwrap(), 0, "once");
}

/// P3-1: an agent comments within its own task tree and on work it owns or
/// created, not on unrelated tasks in the company.
#[tokio::test]
async fn agents_comment_within_their_task_tree() {
    let w = world("comment-scope");
    let lead = w.hire("Lead", None);
    let eng = w.hire("Eng", Some(&lead));
    let other = w.hire("Other", None);
    let parent = w.task("ship search", &lead);
    let unrelated = w.task("unrelated work", &other);
    assert_eq!(w.engine.tick().await.unwrap().len(), 2);
    let lead_chat = w.store.runs(&org_store::runs::RunQuery { org_id: w.org.clone(), agent_id: Some(lead.clone()), ..Default::default() }).unwrap()[0].chat_id.clone().unwrap();
    let child = w.delegate(&lead_chat, "build the index", "Eng").await;
    w.finish(&lead_chat, "Delegated.").await;
    let other_chat = w.store.runs(&org_store::runs::RunQuery { org_id: w.org.clone(), agent_id: Some(other.clone()), ..Default::default() }).unwrap()[0].chat_id.clone().unwrap();
    w.finish(&other_chat, "Done.").await;
    w.engine.tick().await.unwrap();
    let eng_run = w.store.runs(&org_store::runs::RunQuery { org_id: w.org.clone(), agent_id: Some(eng.clone()), ..Default::default() }).unwrap();
    let token = w.token_for(eng_run[0].chat_id.as_deref().unwrap());
    let comment = |ident: &str| {
        let token = token.clone();
        let engine = w.engine.clone();
        let ident = ident.to_string();
        async move { engine.call_tool(&token, "task_comment", serde_json::json!({ "identifier": ident, "body": "note" })).await }
    };
    assert!(comment(&child.identifier).await.is_ok(), "its own task");
    assert!(comment(&parent.identifier).await.is_ok(), "the parent it works for");
    match comment(&unrelated.identifier).await {
        Err(org_core::OrgError::Forbidden { .. }) => {}
        other => panic!("expected forbidden, got {other:?}"),
    }
}
