//! # org-engine
//!
//! Makes the org *do* things (`plan/v2/08-org-port.md` §8.8 step 3,
//! `03-architecture.md` §3.4). The store decides what is allowed; the engine
//! adds the effects that need processes and folders:
//!
//! - **Orchestrator** ([`Engine::tick`], the heartbeat scheduler):
//!   picks ready work (`OrgStore::ready_work`), respects a concurrency cap,
//!   admits each run against its budgets with an estimate from the agent's
//!   past runs, claims the task (atomic checkout), prepares its git
//!   worktree, builds the context prompt and starts the turn. One tick runs
//!   at a time; [`Engine::spawn`] runs it on an interval and on [`Engine::poke`].
//! - **Turn results** ([`Engine::turn_finished`]): records cost (which may
//!   hit a hard stop and stop other agents), snapshots the agent's changes
//!   as a commit, finishes the run, then moves the task: done → `in_review`
//!   with the agent's summary; `BLOCKED:` → `blocked`; interrupted → stays
//!   in progress and resumes later in the same chat; error → the agent goes
//!   to `error` for the Board to look at. Nothing is retried silently
//!   ("surface problems, don't hide them").
//! - **Board actions with effects**: pause/terminate stop live processes;
//!   accept merges the worktree and finishes the task; send back reopens it
//!   with a note; discard throws the work away.
//!
//! The engine never touches Tauri. Changes are announced through
//! [`EngineSink`] so the app can emit `org:*` events.
#![recursion_limit = "256"]

/// Account pools: which account a run uses, picked at run start.
pub mod account_pools;
/// Quick AI services: decision model (Ask routing, test) and fast acknowledgements.
pub mod ai_services;
/// A fresh, bounded org snapshot for Brain's Assistant (daily brief, org/Ledger answers).
pub mod assistant;
/// The Board's API for the kite CLI: sign-in and one dispatcher over registered methods.
pub mod board_api;
/// Case handoffs and status card refreshes.
pub mod cases;
/// External chat channels: poll through Composio, hold strangers, deliver, send replies.
pub mod channels;
/// Code intelligence: index a project and project its graph into the Map (CG8).
pub mod codegraph;
/// One-shot company design for Brain: describe the business, get a hireable roster.
pub mod cockpit;
/// The conference room: route Board messages to agents, copy their replies back.
pub mod conference;
/// Connected apps: connecting Composio, app sign-in, `app_search`, `app_run`.
pub mod connectors;
/// Talking with an agent: sending, `/new`, handing work off.
pub mod conversations;
/// One Markdown Diligence Pack from the Map, findings, agents, approvals and Ledger.
pub mod diligence;
/// Engine health: background-loop heartbeats, database, tools and storage checks.
pub mod doctor;
/// Documents, attachments (stored by content hash), previews and work products.
pub mod documents;
/// Feedback on agent output: votes, reports, redacted traces, local exports.
pub mod feedback;
/// The first run, from an empty app to a plan in the Inbox.
pub mod first_run;
/// Running flows and vendor status checks.
pub mod flows;
/// Tool gateways: profiles, gateways, client tokens, listing and calling through Composio.
pub mod gateways;
/// Git worktrees per task: prepare, snapshot, diff, merge, discard.
pub mod git;
/// Developer labs: request cards in every state and a long-thread fixture, from a throwaway database.
pub mod labs;
/// The Map: scans, one picture of Org and System, ownership.
pub mod map;
/// Agent-built maps: start a build, record its end, and the System design / Data flow view.
pub mod map_builds;
/// Delivers Board notifications from new Ledger entries.
pub mod notify;
/// The Office view: agents placed in rooms, their state, and recent agent-to-agent meetings.
pub mod office;
/// Goal plans, the Ask bar and the morning brief.
pub mod plans;
/// Local plugin install, configuration and contributed pages.
pub mod plugins;
/// Company export and import (packages from `org_core::portability`).
pub mod portability;
/// The engine's ports: [`ports::Executor`] (agent turns) and [`ports::Workspaces`] (folders).
pub mod ports;
/// The context prompt a run starts with.
pub mod prompt;
/// Where each repository's Map and worktrees live, outside the checkout.
pub mod repo_state;
/// Repo agents: list a project's repositories, craft an agent for one, its knowledge and study task.
pub mod repo_agents;
/// Agent memory: each agent's notes and repo knowledge as Markdown files in its own folder, and the Memory tab's view.
pub mod agent_memory;
/// Runs on SSH environments: copy the worktree there and back, the remote launch.
pub mod remote;
/// Secret values in the vault, delivery to runs, redaction, agent API keys.
pub mod secrets;
/// Git repositories as skill sources: clone, list, refresh, remove.
pub mod skill_sources;
/// Skill Studio: create, edit, fork, versions, source updates and bounded tests.
pub mod skill_studio;
/// The skill catalog, imports, and what each run gets.
pub mod skills;
/// Team packages: catalog, detail, preview, install under a chosen manager, setup checks.
pub mod teams;
/// Installing org templates and listing what's left to set up.
pub mod templates;
/// Pause and resume a task tree: holds, stopping runs in flight, preview.
pub mod tree_control;
/// Local CPU/memory sample for the Code page (CG10).
pub mod usage;
/// Webhook triggers for routines: secrets, URLs, deliveries.
pub mod webhooks;
/// Read-only view of a task's worktree: git status, folders, file preview.
pub mod worktree;

/// Anthropic Managed Agents setup (probe, create, adopt).
pub mod managed_agents;
/// Routines: due schedules fire on the tick; Board actions on routines.
pub mod routines;
/// [`runtime_exec::RuntimeExecutor`]: the real executor on Kite's agent runtime.
pub mod runtime_exec;
/// M8 runtime: environments, observability, prompt-injection guard, vault secrets, services, runtime setup.
pub mod runtime_ops;
/// Board follow-ups while an agent works: queue, steer, interrupt.
pub mod steering;
/// Agent tools (`kite-mcp`), the policy gate, questions and approvals.
pub mod tools;
/// Node-by-node onboarding tour assembled from the latest Map scans.
pub mod tour;
/// Bounded waits on work a task delegated.
pub mod waits;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use org_core::agent_rules::PauseEffect;
use org_core::recovery;
use org_core::{
    Actor, Agent, AgentStatus, Id, Money, OrgError, Result, Run, RunSource, RunStatus, Task,
    TaskOrigin, TaskStatus,
};
use org_store::budgets::NewCost;
use org_store::queue::ReadyWork;
use org_store::runs::NewRun;
use org_store::tasks::TaskPatch;
use org_store::OrgStore;
use serde::Serialize;

use ports::{
    ChatRequest, DiffStat, Executor, RunTools, TurnEnd, TurnOutcome, WorkspaceRequest, Workspaces,
};
use tools::{ApprovalWaiters, RunContext, RunTokens};

/// What changed, so the UI refreshes the right thing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum OrgEvent {
    Agent(Id),
    Task(Id),
    Run(Id),
    /// Something org-wide (dashboard numbers, approvals, budgets).
    Org(Id),
}

/// Where the engine announces changes (the app turns them into `org:changed` events).
pub trait EngineSink: Send + Sync + 'static {
    /// Something changed; screens re-read.
    fn changed(&self, event: &OrgEvent);
    /// Tell the Board something (`org_core::notify` decided it should hear it).
    fn notify(&self, _notification: &org_core::notify::Notification) {}
}

/// A sink that drops everything (tests, headless use).
pub struct NoSink;
impl EngineSink for NoSink {
    fn changed(&self, _: &OrgEvent) {}
}

/// Engine tuning; [`Default`] matches the plan (3 concurrent runs, 15 s tick).
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Runs across every org at once (plan/v2 03 §3.4: default 3).
    pub max_concurrent_runs: usize,
    /// Estimate for an agent with no finished runs yet.
    pub default_estimate: Money,
    /// How often the orchestrator looks for work without being poked.
    pub tick_every: Duration,
    /// After a budget refusal, wait this long before trying the agent again
    /// (so the Ledger isn't flooded with identical refusals).
    pub budget_backoff: Duration,
    /// Kite's tools for agents (`kite-mcp`, policy gate). `None` = runs get
    /// no tools and fall back to the CLI's own permission mode.
    pub tools: Option<ToolsConfig>,
    /// Where attachment bytes live (`<app data>/org/assets`), one file per
    /// content hash. `None` = attachments are off.
    pub assets_dir: Option<PathBuf>,
    /// Where secret values live. `None` = secrets are off, and a run with a
    /// required binding goes to the Board instead of starting without it.
    pub vault: Option<Arc<dyn ports::SecretVault>>,
    /// Where library skills live (`<app data>/org/skills`). `None` = no library.
    pub skills_dir: Option<PathBuf>,
    /// How connected apps are reached. `None` = connected apps are off.
    pub apps: Option<Arc<dyn ports::AppGateway>>,
    /// How Anthropic Managed Agents is reached. `None` = managed-agent setup is off.
    pub managed: Option<Arc<dyn ports::ManagedProvider>>,
    /// How flows send requests. `None` = flows can be saved but not run.
    pub http: Option<Arc<dyn ports::HttpSender>>,
    /// One-shot text calls for the decision model and fast responses. `None` = both unavailable.
    pub quick: Option<Arc<dyn ports::QuickModel>>,
    /// Short commands (probes, vault CLIs). `None` = the system's (`runtime_ops::SystemCommands`).
    pub commands: Option<Arc<dyn ports::CommandRunner>>,
    /// Workspace services. `None` = services are off.
    pub services: Option<Arc<dyn ports::ServiceRunner>>,
    /// This Mac's Messages (iMessage channels). `None` = iMessage is off.
    pub local_messages: Option<Arc<dyn ports::LocalMessages>>,
    /// Downloads channel attachments by link. `None` = such files are marked failed.
    pub downloader: Option<Arc<dyn ports::Downloader>>,
    /// The `ssh` and `rsync` programs for SSH environments (`None` = from the PATH).
    pub ssh_program: Option<String>,
    pub rsync_program: Option<String>,
    /// Where agents' memory files live (`<app data>/org/memory`): each agent
    /// gets `<org id>/<agent id>/` with `notes.md` and, for a repo agent,
    /// `repo-knowledge.md` (`crate::agent_memory`). It's a protected path for
    /// runs. `None` = memory stays in the database only.
    pub memory_dir: Option<PathBuf>,
    /// Where the code graph lives (`<app data>/org/codegraph.sqlite3`). `None` =
    /// the Map uses the old `agent-map` scanner only.
    pub codegraph_db: Option<PathBuf>,
    /// Which code-graph tool profile agents get: `core`, `graph` (default) or `memory`.
    pub codegraph_profile: String,
    /// How long a manager may stay blocked on work it delegated before the
    /// orchestrator wakes it with a note naming what stalled. Without this a
    /// wait lasts until a child reports back, which can be never (the child has
    /// no assignee, its agent is paused or gone, it sits in the backlog, or its
    /// run doesn't end).
    pub delegation_wait_after: Duration,
    /// A delegated run still going after this is reported to the manager as a
    /// long runner when it wakes. The run isn't stopped here: a kill mid-tool
    /// has an uncertain outcome, so the Board decides.
    pub delegated_run_after: Duration,
    /// The longest a run may go (default 2 h). Past it the run is stopped,
    /// recorded as `timed_out` with an uncertain outcome, and goes to the
    /// Board; it is never retried by itself. `None` = no limit.
    pub run_time_limit: Option<Duration>,
    /// How long a task run's tool call waits on the Board before the task is
    /// parked (default 30 s): the run ends, the agent is free for other work,
    /// and the decision sends the task back to it (`org_store::approval_waits`).
    pub approval_park_after: Duration,
}

/// How runs reach Kite's tools through `kite-mcp` and `org-api`.
#[derive(Debug, Clone)]
pub struct ToolsConfig {
    /// The program that serves `kite-mcp` (the app itself, or the standalone binary).
    pub mcp_command: PathBuf,
    /// Its arguments (`["--kite-mcp"]` for the app executable).
    pub mcp_args: Vec<String>,
    /// `org-api`'s Unix socket.
    pub socket_path: PathBuf,
    /// Where per-run MCP config files are written.
    pub run_dir: PathBuf,
    /// How long a tool call waits for the Board before it's withdrawn.
    pub approval_timeout: Duration,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            max_concurrent_runs: 3,
            default_estimate: Money::from_cents(50),
            tick_every: Duration::from_secs(15),
            budget_backoff: Duration::from_secs(600),
            tools: None,
            assets_dir: None,
            vault: None,
            skills_dir: None,
            apps: None,
            managed: None,
            http: None,
            quick: None,
            commands: None,
            services: None,
            local_messages: None,
            downloader: None,
            ssh_program: None,
            rsync_program: None,
            memory_dir: None,
            codegraph_db: None,
            codegraph_profile: "graph".into(),
            delegation_wait_after: Duration::from_secs(30 * 60),
            delegated_run_after: Duration::from_secs(2 * 60 * 60),
            run_time_limit: Some(Duration::from_secs(2 * 60 * 60)),
            approval_park_after: Duration::from_secs(30),
        }
    }
}

/// Result card data for a task in review (plan/v2 02-ux "Task").
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultSummary {
    pub task: Task,
    /// The branch's change; `None` when it changed nothing (or there's no
    /// repository), so the card offers Accept, not Accept & merge.
    pub diff: Option<DiffStat>,
    pub branch_dir: Option<String>,
}

/// The org engine: orchestrator, turn results and Board actions with effects.
pub struct Engine {
    store: Arc<OrgStore>,
    executor: Arc<dyn Executor>,
    workspaces: Arc<dyn Workspaces>,
    sink: Arc<dyn EngineSink>,
    config: EngineConfig,
    wake: tokio::sync::Notify,
    tick_lock: tokio::sync::Mutex<()>,
    /// Each background loop's last pass, for the doctor.
    heartbeats: Mutex<HashMap<&'static str, org_core::doctor::Heartbeat>>,
    /// When this engine was built (the doctor's grace period starts here).
    started_at: org_core::Timestamp,
    /// Whether `spawn` started the loops.
    spawned: std::sync::atomic::AtomicBool,
    /// Itself, for work started beside a call (a fast acknowledgement).
    me: std::sync::Weak<Engine>,
    budget_backoff: Mutex<HashMap<Id, Instant>>,
    /// Live run tokens (`org-api` resolves tool calls with these).
    pub tokens: RunTokens,
    pub(crate) waiters: ApprovalWaiters,
    notifier: notify::Notifier,
    /// One scan at a time, so a commit landing during a scan waits its turn.
    pub(crate) scan_lock: tokio::sync::Mutex<()>,
    /// Values each live run received, to redact from what it reports.
    run_values: Mutex<HashMap<Id, Vec<String>>>,
    /// Where the webhook listener answers (`http://127.0.0.1:PORT`), once it's up.
    webhook_base: Mutex<Option<String>>,
    /// Runs on an SSH environment: what to copy back when their turn ends.
    pub(crate) remote_runs: Mutex<HashMap<Id, remote::RemoteState>>,
    /// Runs whose copy-back failed: their recovery item stays even after a good turn.
    remote_copy_failed: Mutex<std::collections::HashSet<Id>>,
    /// Runs whose `turn_finished` is in progress: a second call for the same
    /// run (a duplicate delivery) returns at once instead of recording its
    /// cost and moving its task again.
    finishing: Mutex<std::collections::HashSet<Id>>,
    /// Runs stopped for passing the run time limit, and when: their turn is
    /// recorded as timed out, or finished by the engine if none arrives.
    timed_out: Mutex<HashMap<Id, Instant>>,
    /// When the Ledger head was last anchored in the vault.
    anchored_at: Mutex<Option<Instant>>,
    /// Review deadlocks already woken: (parent, child, the child's review
    /// version). One wake per review, so a re-parked manager isn't re-woken
    /// for the same child until it moves.
    woken_reviews: Mutex<std::collections::HashSet<(Id, Id, i64)>>,
    /// Code intelligence for the Map (`None` = old scanner only).
    pub(crate) codegraph: Option<Arc<codegraph::CodeIntel>>,
    /// Expanded repo roots per org (nested repositories); cleared when a project changes.
    pub(crate) repos_cache: Mutex<HashMap<String, Vec<String>>>,
}

fn money_from_usd(usd: f64) -> Money {
    Money((usd * Money::MICROS_PER_DOLLAR as f64).round() as i64)
}

impl Engine {
    /// Build an engine; call [`Engine::spawn`] to start the orchestrator.
    pub fn new(
        store: Arc<OrgStore>,
        executor: Arc<dyn Executor>,
        workspaces: Arc<dyn Workspaces>,
        sink: Arc<dyn EngineSink>,
        config: EngineConfig,
    ) -> Arc<Self> {
        // Continue from where the last launch stopped (bounded), so what happened
        // while Kite was closed still notifies.
        let notifier = notify::Notifier::starting_at(store.notify_start().unwrap_or(0));
        let codegraph = config.codegraph_db.as_deref().and_then(|db| match codegraph::CodeIntel::open(db) {
            Ok(intel) => {
                let intel = Arc::new(intel);
                intel.start_onnx();
                Some(intel)
            }
            Err(error) => {
                tracing::warn!(target: "kite::org", "code intelligence is off; the Map will use the old scanner: {error}");
                None
            }
        });
        Arc::new_cyclic(|me| Engine {
            me: me.clone(),
            store,
            executor,
            workspaces,
            sink,
            config,
            wake: tokio::sync::Notify::new(),
            tick_lock: tokio::sync::Mutex::new(()),
            heartbeats: Mutex::new(HashMap::new()),
            started_at: chrono::Utc::now(),
            spawned: std::sync::atomic::AtomicBool::new(false),
            budget_backoff: Mutex::new(HashMap::new()),
            tokens: RunTokens::default(),
            waiters: ApprovalWaiters::default(),
            notifier,
            scan_lock: tokio::sync::Mutex::new(()),
            run_values: Mutex::new(HashMap::new()),
            webhook_base: Mutex::new(None),
            remote_runs: Mutex::new(HashMap::new()),
            remote_copy_failed: Mutex::new(std::collections::HashSet::new()),
            finishing: Mutex::new(std::collections::HashSet::new()),
            timed_out: Mutex::new(HashMap::new()),
            anchored_at: Mutex::new(None),
            woken_reviews: Mutex::new(std::collections::HashSet::new()),
            codegraph,
            repos_cache: Mutex::new(HashMap::new()),
        })
    }

    /// The store the engine writes through.
    pub fn store(&self) -> &OrgStore {
        &self.store
    }

    /// The catalog `kite-mcp` lists, filtered by the configured code-graph profile.
    /// With no graph database, the code-graph tools are hidden.
    pub fn tool_catalog(&self) -> serde_json::Value {
        let profile = if self.codegraph.is_none() {
            "core"
        } else {
            &self.config.codegraph_profile
        };
        crate::tools::tool_catalog_for(profile)
    }

    /// First-launch ONNX download progress for the top bar.
    pub fn codegraph_download(&self) -> crate::codegraph::DownloadProgress {
        self.codegraph
            .as_ref()
            .map(|intel| intel.download_progress())
            .unwrap_or_default()
    }

    /// Local CPU/memory sample and the active embedder, for the Code page.
    pub fn runtime_usage(&self) -> crate::usage::RuntimeUsage {
        let (embedder, dim) = self
            .codegraph
            .as_ref()
            .map(|intel| intel.embedder_info())
            .unwrap_or(("off".to_string(), 0));
        let onnx_active = self
            .codegraph
            .as_ref()
            .is_some_and(|intel| intel.onnx_active());
        crate::usage::sample(&embedder, dim, cfg!(feature = "semantic"), onnx_active)
    }

    /// Look for work now instead of at the next interval.
    pub fn poke(&self) {
        self.wake.notify_one();
    }

    /// Run the orchestrator until the runtime shuts down.
    pub fn spawn(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        self.spawned
            .store(true, std::sync::atomic::Ordering::Relaxed);
        // Before anything can retry them: a run Kite closed on mid-tool goes to the Board.
        if let Err(e) = self.escalate_uncertain_crashes() {
            tracing::warn!(target: "kite::org", "couldn't check runs interrupted by a restart: {e}");
        }
        // Beside the orchestrator: a scan takes seconds, and shouldn't hold up runs.
        let drift = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(drift.config.tick_every).await;
                let r = drift.check_drift().await;
                drift.beat(doctor::LOOP_DRIFT, &r);
                if let Err(e) = r {
                    tracing::warn!(target: "kite::org", "couldn't check for new commits: {e}");
                }
            }
        });
        // Also beside it: a slow API shouldn't hold up agents.
        let flows = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(flows.config.tick_every).await;
                let r = flows.run_due_flows().await;
                flows.beat(doctor::LOOP_FLOWS, &r);
                if let Err(e) = r {
                    tracing::warn!(target: "kite::org", "couldn't run scheduled flows: {e}");
                }
            }
        });
        // And chat channels: polling an app shouldn't hold up agents either.
        let channels = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(channels.config.tick_every).await;
                let r = channels.poll_channels().await;
                channels.beat(doctor::LOOP_CHANNELS, &r);
                if let Err(e) = r {
                    tracing::warn!(target: "kite::org", "couldn't poll chat channels: {e}");
                }
            }
        });
        let engine = self.clone();
        tokio::spawn(async move {
            loop {
                engine.anchor_ledger();
                // Outside the tick's lock: stopping a turn may finish it at once.
                if let Err(e) = engine.stop_overdue_runs().await {
                    tracing::warn!(target: "kite::org", "couldn't check run time limits: {e}");
                }
                let r = engine.tick().await;
                engine.beat(doctor::LOOP_ORCHESTRATOR, &r);
                if let Err(e) = r {
                    tracing::warn!(target: "kite::org", "orchestrator tick failed: {e}");
                }
                tokio::select! {
                    _ = tokio::time::sleep(engine.config.tick_every) => {}
                    _ = engine.wake.notified() => {}
                }
            }
        })
    }

    fn emit(&self, e: OrgEvent) {
        self.sink.changed(&e);
        self.flush_notifications();
    }

    // ─── Orchestrator ────────────────────────────────────────────────────

    /// Start as much ready work as the concurrency cap allows. Returns the
    /// ids of runs started. Only one tick runs at a time.
    pub async fn tick(&self) -> Result<Vec<Id>> {
        let _guard = self.tick_lock.lock().await;
        // Routines first, so a task they create can start in this same pass.
        self.fire_due_routines();
        self.send_due_briefs();
        // A first win the Board stopped by hand still pauses its agent again.
        self.settle_first_wins();
        self.refresh_due_cards();
        // A sprint past its last day gets one "review it" note, never a move.
        self.notify_ended_sprints()?;
        // Catch anything written without an engine event (Board commands, the API).
        self.flush_notifications();
        // A manager parked on delegated work must not wait forever.
        self.settle_delegation_waits();
        // A review that only the blocked parent can clear is a loop, not a wait.
        self.settle_review_deadlocks();
        // Asks nobody can act on any more (closed tasks, runs that ended) leave the Inbox.
        match self.store.sweep_stale_asks() {
            Ok(orgs) => orgs.into_iter().for_each(|o| self.emit(OrgEvent::Org(o))),
            Err(e) => tracing::warn!(target: "kite::org", "couldn't sweep stale asks: {e}"),
        }
        // Companies that opted into full automation accept finished work here.
        self.auto_accept_due()?;
        // An agent's stored status must match its runs, or ready_work skips it.
        for agent in self.store.reconcile_agent_status()? {
            self.emit(OrgEvent::Agent(agent));
        }
        let live = self.store.live_run_count()?;
        let slots = self.config.max_concurrent_runs.saturating_sub(live);
        if slots == 0 {
            return Ok(Vec::new());
        }
        // Work the Board queued with no owner goes to the router first, so it
        // can start in this same pass.
        self.route_intake(slots)?;
        // Ask for extra rows: some agents may be backing off after a budget refusal.
        let ready = self.store.ready_work(slots * 2 + 4)?;
        let mut started = Vec::new();
        for work in ready {
            if started.len() >= slots {
                break;
            }
            if self.backing_off(&work.agent.id) {
                continue;
            }
            match self.start_work(work).await {
                Ok(Some(run_id)) => started.push(run_id),
                Ok(None) => {}
                Err(e) => tracing::warn!(target: "kite::org", "couldn't start work: {e}"),
            }
        }
        Ok(started)
    }

    /// Tell the Board once when an active sprint passes its last day. It never
    /// closes the sprint or moves work; the Ledger is the once-only marker.
    fn notify_ended_sprints(&self) -> Result<()> {
        for sprint in self.store.sprints_ended()? {
            self.store.record_sprint_ended(&sprint)?;
        }
        Ok(())
    }

    /// Full automation: accept results that reached review.
    ///
    /// One query per company with the switch on. A task is skipped while a run
    /// still holds it, when a person owns it, or when its policy is human-only.
    /// A merge that fails is not retried every tick: the task is raised to
    /// `human_only` and gets one note, so it waits for the Board once.
    fn auto_accept_due(&self) -> Result<()> {
        for org in self.store.orgs()? {
            if org.archived_at.is_some() || org.paused_at.is_some() {
                continue;
            }
            if !self.store.automation_settings(&org.id)?.auto_accept {
                continue;
            }
            let page = self.store.tasks(&org_store::tasks::TaskQuery {
                org_id: org.id.clone(),
                statuses: vec![TaskStatus::InReview],
                limit: Some(50),
                ..Default::default()
            })?;
            for task in page.tasks {
                if task.assignee_user_id.is_some() || !org_core::automation::may_auto_accept(&task)
                {
                    continue;
                }
                let live = self.store.runs(&org_store::runs::RunQuery {
                    org_id: task.org_id.clone(),
                    task_id: Some(task.id.clone()),
                    statuses: vec![RunStatus::Queued, RunStatus::Running],
                    limit: Some(1),
                    ..Default::default()
                })?;
                if !live.is_empty() || task.execution_run_id.is_some() {
                    continue;
                }
                if self.accept_result(&Actor::System, &task.id).is_ok() {
                    self.emit(OrgEvent::Task(task.id.clone()));
                    self.emit(OrgEvent::Org(org.id.clone()));
                    continue;
                }
                // Merge conflicts and other endings Kite can't settle alone:
                // ask the Board once instead of retrying every tick.
                self.store.update_task(
                    &Actor::System,
                    &task.id,
                    TaskPatch {
                        review_policy: Some(Some(org_core::ReviewPolicy::HumanOnly)),
                        ..Default::default()
                    },
                )?;
                self.store.add_comment(
                    &Actor::System,
                    &task.id,
                    "Full automation could not finish this result (a merge conflict, or work only you can settle). It now waits for you.",
                    None,
                )?;
                self.emit(OrgEvent::Task(task.id.clone()));
                self.emit(OrgEvent::Org(org.id.clone()));
            }
        }
        Ok(())
    }

    /// Queue intake: give unowned work to the company's router.
    ///
    /// At most one queued task per company per pass, and only when the router
    /// is idle with no live run: a router that is busy keeps its queue waiting
    /// instead of piling work onto an agent that can't start it. The claim is
    /// guarded in SQL, so two engines can't take the same task, and the task is
    /// now an ordinary `todo` assigned to the router — `ready_work` starts it
    /// in this same pass.
    fn route_intake(&self, slots: usize) -> Result<()> {
        if slots == 0 {
            return Ok(());
        }
        let mut left = slots;
        for org_id in self.store.intake_orgs()? {
            if left == 0 {
                break;
            }
            let agents = self.store.agents(&org_id)?;
            let Some(router) = org_core::intake::pick_idle_router(&agents) else {
                continue;
            };
            if !self.store.live_runs(&router.id)?.is_empty() {
                continue;
            }
            let Some(queued) = self.store.intake_queue(&org_id, 1)?.into_iter().next() else {
                continue;
            };
            if self
                .store
                .claim_intake(&Actor::System, &queued.task.id, &router.id)?
                .is_some()
            {
                let org = queued.task.org_id.clone();
                self.emit(OrgEvent::Task(queued.task.id));
                self.emit(OrgEvent::Agent(router.id.clone()));
                self.emit(OrgEvent::Org(org));
                left -= 1;
            }
        }
        Ok(())
    }

    fn backing_off(&self, agent_id: &str) -> bool {
        let mut map = self
            .budget_backoff
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match map.get(agent_id) {
            Some(until) if *until > Instant::now() => true,
            Some(_) => {
                map.remove(agent_id);
                false
            }
            None => false,
        }
    }

    pub(crate) fn repo_for(&self, task: &Task) -> Result<Option<PathBuf>> {
        // A repo agent works in its own repository (`repo_agents.rs`).
        if let Some(dir) = self.repo_agent_dir(task)? {
            return Ok(Some(dir));
        }
        if let Some(p) = &task.project_id {
            if let Some(path) = self.store.project(p)?.repo_path {
                return Ok(Some(PathBuf::from(path)));
            }
        }
        Ok(self.store.org(&task.org_id)?.repo_path.map(PathBuf::from))
    }

    /// Recreate or repair a task's worktree from its repository (Board only).
    /// The workspace port reuses an existing worktree, prunes a stale git
    /// registration, and re-adds a missing one on the task branch. Open
    /// `workspace` recovery actions for the task are resolved after a success.
    pub fn repair_workspace(&self, actor: &Actor, task_id: &Id) -> Result<Task> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board repairs a workspace"));
        }
        let task = self.store.task(task_id)?;
        let agent_id = task.assignee_agent_id.clone().ok_or_else(|| {
            OrgError::invalid("Assign the task to an agent before repairing its workspace")
        })?;
        let agent = self.store.agent(&agent_id)?;
        let repo = self.repo_for(&task)?;
        let dir = self
            .workspaces
            .prepare(&WorkspaceRequest {
                org_id: &task.org_id,
                task: &task,
                agent: &agent,
                repo: repo.as_deref(),
            })
            .map_err(|e| OrgError::invalid(format!("Couldn't repair the workspace: {e}")))?;
        let dir_str = dir.to_string_lossy().to_string();
        let task = if task.worktree_path.as_deref() != Some(dir_str.as_str()) {
            self.store
                .update_task(
                    &Actor::System,
                    &task.id,
                    TaskPatch {
                        worktree_path: Some(Some(dir_str.clone())),
                        ..Default::default()
                    },
                )?
                .task
        } else {
            task
        };
        self.store.add_comment(
            &Actor::System,
            &task.id,
            &format!("Workspace repaired at {dir_str}."),
            None,
        )?;
        for a in self.store.recovery_actions(&task.org_id, true)? {
            if a.task_id == task.id
                && a.cause == recovery::Cause::Workspace
                && a.status == "needs_board"
            {
                let _ = self
                    .store
                    .resolve_recovery(actor, &a.id, Some("Workspace repaired"));
            }
        }
        self.emit(OrgEvent::Task(task.id.clone()));
        self.emit(OrgEvent::Org(task.org_id.clone()));
        self.poke();
        self.store.task(task_id)
    }

    /// The local workspace folders (checkouts and Map copies), how big they are,
    /// and how many tasks remember a worktree in them.
    pub fn workspace_report(&self) -> crate::repo_state::WorkspaceReport {
        let tasks = self.store.tasks_with_worktrees().unwrap_or(0);
        crate::repo_state::workspace_report(&self.workspaces.workspace_dirs(), tasks)
    }

    /// Delete every local workspace folder and forget the tasks' worktree paths
    /// (Board only). Repositories, branches, companies, chats and Map history
    /// stay; a task that runs again prepares a fresh worktree.
    pub fn clean_workspaces(&self, actor: &Actor) -> Result<crate::repo_state::WorkspaceClean> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board cleans workspaces"));
        }
        let live = self.store.live_run_count()?;
        if live > 0 {
            return Err(OrgError::invalid(format!(
                "{live} run{} still in flight. Stop the agents, then clean the workspaces.",
                if live == 1 { "" } else { "s" }
            )));
        }
        let (bytes, folders) = crate::repo_state::clean(&self.workspaces.workspace_dirs())
            .map_err(OrgError::storage)?;
        let tasks = self.store.clear_worktree_paths()?;
        for org in self.store.orgs()? {
            self.emit(OrgEvent::Org(org.id));
        }
        Ok(crate::repo_state::WorkspaceClean {
            bytes,
            size: org_core::doctor::human_bytes(bytes),
            folders,
            tasks,
        })
    }

    /// Admit → checkout → workspace → prompt → chat → send. `Ok(None)` when
    /// the budget refused the run (recorded in the Ledger by the store).
    async fn start_work(&self, work: ReadyWork) -> Result<Option<Id>> {
        let ReadyWork { task, agent } = work;
        let estimate = self
            .store
            .estimate_run_cost(&agent.id, 10, self.config.default_estimate)?;
        let queued = self.store.queue_run(
            &Actor::System,
            NewRun {
                agent_id: agent.id.clone(),
                task_id: Some(task.id.clone()),
                source: RunSource::Scheduler,
                estimate,
            },
        )?;
        let Some(run) = queued.run else {
            self.budget_backoff
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(
                    agent.id.clone(),
                    Instant::now() + self.config.budget_backoff,
                );
            self.emit(OrgEvent::Agent(agent.id.clone()));
            return Ok(None);
        };
        // A run that couldn't start is a failed attempt like any other: it gets
        // a recovery row, so it backs off and ends with the Board instead of
        // being retried on every tick.
        let fail = |msg: String| {
            let _ = self
                .store
                .finish_run(&run.id, RunStatus::Failed, Some(&msg));
            let cause = recovery::classify(&msg);
            let attempt = self
                .store
                .open_recovery(&task.id)
                .ok()
                .flatten()
                .map(|a| a.attempts)
                .unwrap_or(0)
                + 1;
            let plan = recovery::plan(cause, attempt, false, &task.id);
            if self
                .store
                .record_failure(&task.id, &agent.id, &run.id, cause, &msg, None, plan, None)
                .is_ok()
                && plan == recovery::Plan::Escalate
            {
                let _ = self.store.add_comment(
                    &Actor::System,
                    &task.id,
                    &format!("Couldn't start a run: {msg}. Needs your attention: {}", cause.explain()),
                    Some(&run.id),
                );
                self.emit(OrgEvent::Org(task.org_id.clone()));
            }
            self.emit(OrgEvent::Run(run.id.clone()));
            OrgError::invalid(msg)
        };

        let task = match self.store.checkout_task(&agent.id, &task.id, &run.id, None) {
            Ok(t) => t,
            Err(e) => {
                let _ = self
                    .store
                    .finish_run(&run.id, RunStatus::Cancelled, Some(&e.to_string()));
                return Ok(None);
            }
        };
        let repo = self.repo_for(&task)?;
        let workdir = match self.workspaces.prepare(&WorkspaceRequest {
            org_id: &task.org_id,
            task: &task,
            agent: &agent,
            repo: repo.as_deref(),
        }) {
            Ok(dir) => dir,
            Err(e) => {
                // A broken workspace isn't something a retry fixes: the Board
                // gets a recovery item with git's own message as evidence.
                let msg = format!("Couldn't prepare a workspace for {}: {e}", task.identifier);
                let _ = self
                    .store
                    .finish_run(&run.id, RunStatus::Failed, Some(&msg));
                self.store.record_failure(
                    &task.id,
                    &agent.id,
                    &run.id,
                    recovery::Cause::Workspace,
                    &msg,
                    None,
                    recovery::Plan::Escalate,
                    None,
                )?;
                self.store.add_comment(
                    &Actor::System,
                    &task.id,
                    &format!(
                        "{msg}. Needs your attention: {}",
                        recovery::Cause::Workspace.explain()
                    ),
                    Some(&run.id),
                )?;
                self.emit(OrgEvent::Task(task.id.clone()));
                self.emit(OrgEvent::Org(task.org_id.clone()));
                return Ok(None);
            }
        };
        let workdir_str = workdir.to_string_lossy().to_string();
        let task = if task.worktree_path.as_deref() != Some(workdir_str.as_str()) {
            self.store
                .update_task(
                    &Actor::System,
                    &task.id,
                    TaskPatch {
                        worktree_path: Some(Some(workdir_str.clone())),
                        ..Default::default()
                    },
                )?
                .task
        } else {
            task
        };

        // An agent on an account pool runs on the account the router picks.
        let agent = match self.route_account(&agent, &task, &run.id)? {
            account_pools::Routed::Run(a) => *a,
            account_pools::Routed::Wait(msg, secs) => {
                let _ = self
                    .store
                    .finish_run(&run.id, RunStatus::Cancelled, Some(&msg));
                self.budget_backoff
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(agent.id.clone(), Instant::now() + Duration::from_secs(secs));
                self.emit(OrgEvent::Agent(agent.id.clone()));
                return Ok(None);
            }
            account_pools::Routed::Stuck(msg) => {
                let _ = self
                    .store
                    .finish_run(&run.id, RunStatus::Failed, Some(&msg));
                self.store.record_failure(
                    &task.id,
                    &agent.id,
                    &run.id,
                    recovery::Cause::Workspace,
                    &msg,
                    None,
                    recovery::Plan::Escalate,
                    None,
                )?;
                self.store.add_comment(
                    &Actor::System,
                    &task.id,
                    &format!("{msg} Needs your attention."),
                    Some(&run.id),
                )?;
                self.emit(OrgEvent::Task(task.id.clone()));
                self.emit(OrgEvent::Org(task.org_id.clone()));
                return Ok(None);
            }
        };
        // Before anything is claimed: a run that can't get its secrets doesn't start.
        let env = match self.resolve_run_env(&agent, &task, &run.id).await {
            Ok(env) => env,
            Err(msg) => {
                let _ = self
                    .store
                    .finish_run(&run.id, RunStatus::Failed, Some(&msg));
                self.store.record_failure(
                    &task.id,
                    &agent.id,
                    &run.id,
                    recovery::Cause::Secret,
                    &msg,
                    None,
                    recovery::Plan::Escalate,
                    None,
                )?;
                self.store.add_comment(
                    &Actor::System,
                    &task.id,
                    &format!(
                        "{msg} Needs your attention: {}",
                        recovery::Cause::Secret.explain()
                    ),
                    Some(&run.id),
                )?;
                self.emit(OrgEvent::Task(task.id.clone()));
                self.emit(OrgEvent::Org(task.org_id.clone()));
                return Ok(None);
            }
        };
        let env_names = env.names();
        // A Skill Studio test runs the exact version it was started on.
        let tested = match task.origin {
            TaskOrigin::SkillTest => self
                .store
                .skill_test_for_task(&task.id)?
                .map(|t| -> Result<_> {
                    Ok((
                        self.store.library_skill(&t.skill_id)?.name,
                        self.store.skill_version(&t.skill_id, t.version)?.files,
                    ))
                })
                .transpose()?,
            _ => None,
        };
        let (skills, skill_policy) = match self.prepare_run_skills(
            &agent,
            &run.id,
            tested.as_ref().map(|(n, f)| (n.as_str(), f.as_slice())),
        ) {
            Ok(v) => v,
            Err(msg) => {
                let msg = format!("Couldn't prepare {}'s skills: {msg}", agent.name);
                self.forget_run_values(&run.id);
                let _ = self
                    .store
                    .finish_run(&run.id, RunStatus::Failed, Some(&msg));
                self.store.record_failure(
                    &task.id,
                    &agent.id,
                    &run.id,
                    recovery::Cause::Workspace,
                    &msg,
                    None,
                    recovery::Plan::Escalate,
                    None,
                )?;
                self.store.add_comment(
                    &Actor::System,
                    &task.id,
                    &format!("{msg}. Needs your attention."),
                    Some(&run.id),
                )?;
                self.emit(OrgEvent::Task(task.id.clone()));
                self.emit(OrgEvent::Org(task.org_id.clone()));
                return Ok(None);
            }
        };
        let resume_chat = self.store.task_session_chat(&task.id, &agent.id)?;
        // OpenCode keeps a session's own working directory. A resumed session
        // can stay in an earlier folder (or one the agent moved itself to), so
        // a task run starts a fresh session in the current worktree instead.
        // Conversations keep their continuity.
        let resume_chat = if agent.provider == agent_providers::opencode::ID
            && task.conversation_agent_id.is_none()
        {
            None
        } else {
            resume_chat
        };
        // A resumed chat on a different harness starts a fresh CLI session, so
        // give that run the full context (a follow-up prompt assumes the old
        // session is still there). Unknown chats keep the old behaviour.
        let follow_up = match resume_chat.as_deref() {
            Some(chat) => self
                .executor
                .chat_provider(chat)
                .is_none_or(|p| p == agent.provider),
            None => false,
        };
        // Answers waiting for this task go to this run only; confirmed once the prompt is sent.
        // So do Board messages queued while the previous run worked.
        let answers = self.store.claim_deliveries(&task.id, &run.id)?;
        let messages = self.store.claim_messages(&task.id, &run.id)?;
        let fail = |msg: String| {
            let _ = self.store.release_deliveries(&run.id);
            let _ = self.store.release_messages(&run.id);
            fail(msg)
        };
        let prompt = self
            .prompt_for(
                &agent,
                &task,
                &workdir_str,
                follow_up,
                &answers,
                &messages,
                &env_names,
                skill_policy.prompt_note().as_deref(),
            )
            .map_err(|e| fail(e.to_string()))?;
        let tools = self
            .provision_tools(RunContext {
                run_id: run.id.clone(),
                agent_id: agent.id.clone(),
                org_id: task.org_id.clone(),
                task_id: Some(task.id.clone()),
                workdir: workdir.clone(),
            })
            .map_err(|e| {
                fail(format!(
                    "Couldn't set up Kite's tools for {}: {e}",
                    agent.name
                ))
            })?;
        // On an SSH environment: copy the worktree there and launch through ssh.
        let (env, skills, remote) = match self.remote_target(&agent, &task)? {
            Some(target) => {
                let vars: Vec<(String, String)> = env
                    .0
                    .iter()
                    .map(|(k, v)| (k.clone(), v.expose().to_string()))
                    .collect();
                let token = tools
                    .as_ref()
                    .and_then(|t| std::fs::read_to_string(&t.mcp_config).ok())
                    .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                    .and_then(|v| {
                        v.pointer("/mcpServers/kite/env/KITE_RUN_TOKEN")
                            .and_then(|t| t.as_str())
                            .map(str::to_string)
                    });
                match self
                    .prepare_remote(
                        &target,
                        &task,
                        &run.id,
                        &workdir,
                        &agent.provider,
                        tools.as_ref(),
                        &vars,
                        token.as_deref(),
                    )
                    .await
                {
                    // Library skills are folders on this Mac: not offered remotely (blocked ones stay blocked).
                    Ok(r) => (
                        Default::default(),
                        ports::RunSkills {
                            add_dirs: Vec::new(),
                            disallowed_tools: skills.disallowed_tools,
                        },
                        Some(r),
                    ),
                    Err(msg) => {
                        self.close_tools(&run.id, None).await;
                        let _ = self.finish_remote(&run.id).await;
                        let msg = format!("{msg} ({})", target.host);
                        let _ = fail(msg.clone());
                        self.store.record_failure(
                            &task.id,
                            &agent.id,
                            &run.id,
                            recovery::Cause::Workspace,
                            &msg,
                            None,
                            recovery::Plan::Escalate,
                            None,
                        )?;
                        self.store.add_comment(
                            &Actor::System,
                            &task.id,
                            &format!("{msg}. Needs your attention."),
                            Some(&run.id),
                        )?;
                        self.emit(OrgEvent::Task(task.id.clone()));
                        return Ok(None);
                    }
                }
            }
            None => (env, skills, None),
        };
        let chat_id = match self
            .executor
            .open_chat(&ChatRequest {
                run_id: run.id.clone(),
                // A first win runs in Shadow whatever the agent's own level.
                agent: org_core::Agent {
                    autonomy: org_core::first_run::run_autonomy(task.origin, agent.autonomy),
                    ..agent.clone()
                },
                task: task.clone(),
                workdir: workdir.clone(),
                resume_chat,
                tools,
                env,
                skills,
                remote,
                // Off unless the Board turned the company's sandbox on (Claude only).
                settings: org_core::sandbox::claude_settings(
                    &self.store.sandbox_settings(&task.org_id).unwrap_or_default(),
                    &agent.provider,
                ),
                // The gate's protected places, for CLIs the gate can't see.
                deny_paths: self.scope_for(workdir.clone()).deny_globs(),
            })
            .await
        {
            Ok(c) => c,
            Err(e) => {
                self.close_tools(&run.id, None).await;
                let _ = self.finish_remote(&run.id).await;
                return Err(fail(format!(
                    "Couldn't open a chat for {}: {e}",
                    agent.name
                )));
            }
        };
        self.store.start_run(&run.id, Some(&chat_id))?;
        if let Err(e) = self.executor.send(&chat_id, &prompt).await {
            self.close_tools(&run.id, Some(&chat_id)).await;
            return Err(fail(format!("{} couldn't start: {e}", agent.name)));
        }
        if !answers.is_empty() {
            self.store.confirm_deliveries(&run.id)?;
        }
        if !messages.is_empty() {
            self.store.confirm_messages(&run.id)?;
        }
        self.emit(OrgEvent::Run(run.id.clone()));
        self.emit(OrgEvent::Task(task.id.clone()));
        self.emit(OrgEvent::Agent(agent.id.clone()));
        Ok(Some(run.id))
    }

    /// Token + `--mcp-config` file for one run; `None` when tools are off.
    fn provision_tools(&self, ctx: RunContext) -> std::result::Result<Option<RunTools>, String> {
        let Some(cfg) = &self.config.tools else {
            return Ok(None);
        };
        std::fs::create_dir_all(&cfg.run_dir).map_err(|e| e.to_string())?;
        let path = cfg.run_dir.join(format!("{}.mcp.json", ctx.run_id));
        let token = self.tokens.issue(ctx);
        let body = serde_json::json!({
            "mcpServers": { "kite": {
                "type": "stdio",
                "command": cfg.mcp_command,
                "args": cfg.mcp_args,
                "env": { "KITE_API_SOCKET": cfg.socket_path, "KITE_RUN_TOKEN": token },
            } }
        });
        write_private(&path, body.to_string().as_bytes()).map_err(|e| e.to_string())?;
        Ok(Some(RunTools {
            mcp_config: path,
            permission_prompt_tool: "mcp__kite__permission".into(),
        }))
    }

    /// Revoke the run's token, delete its config, withdraw its open tool requests.
    async fn close_tools(&self, run_id: &str, chat_id: Option<&str>) {
        self.tokens.revoke_run(run_id);
        self.forget_run_values(run_id);
        self.clean_run_skills(run_id);
        if let Some(cfg) = &self.config.tools {
            let _ = std::fs::remove_file(cfg.run_dir.join(format!("{run_id}.mcp.json")));
        }
        if let Ok(run) = self.store.run(run_id) {
            if let Err(e) = self.withdraw_run_requests(&run.org_id, run_id) {
                tracing::warn!(target: "kite::org", "couldn't withdraw requests of run {run_id}: {e}");
            }
        }
        if let Some(chat) = chat_id {
            self.executor.release(chat).await;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prompt_for(
        &self,
        agent: &Agent,
        task: &Task,
        workdir: &str,
        follow_up: bool,
        answers: &[org_store::interactions::Delivery],
        messages: &[org_store::steering::QueuedMessage],
        secret_env: &[String],
        skills_note: Option<&str>,
    ) -> Result<String> {
        let org = self.store.org(&task.org_id)?;
        let project = task
            .project_id
            .as_deref()
            .map(|p| self.store.project(p))
            .transpose()?;
        let goal_id = task
            .goal_id
            .clone()
            .or_else(|| project.as_ref().and_then(|p| p.goal_id.clone()));
        let goals = goal_id
            .map(|g| self.store.goal_ancestry(&g))
            .transpose()?
            .unwrap_or_default();
        // A committed task's prompt carries its sprint, its goal and the clock.
        // Conversations and hidden tasks never have one.
        let sprint_line = match task.sprint_id.as_deref() {
            Some(id) if task.conversation_agent_id.is_none() => {
                let sprint = self.store.sprint(id)?;
                let progress = self.store.sprint_progress(id)?;
                Some(org_core::sprints::prompt_line(
                    &sprint,
                    chrono::Local::now().date_naive(),
                    progress.counts.done,
                    progress.counts.total,
                ))
            }
            _ => None,
        };
        let mut comments = self.store.comments(&task.id)?;
        let conversation = task.conversation_agent_id.is_some();
        let reset_at = self.store.conversation_reset_at(&task.id)?;
        if conversation {
            // The agent sees this session only, and Kite's own notes aren't part of it.
            // Inbound channel messages are Kite notes too, but they're the person speaking: keep them.
            comments.retain(|c| {
                (c.author != Actor::System || c.body.starts_with(org_core::channels::INBOUND_MARK))
                    && reset_at.is_none_or(|at| c.created_at > at)
            });
        }
        if follow_up {
            // Only what's new since the agent last spoke on this task.
            let last_mine = comments
                .iter()
                .rposition(|c| c.author == Actor::Agent(agent.id.clone()));
            if let Some(i) = last_mine {
                comments.drain(..=i);
            }
            // Queued messages were already in an earlier prompt as messages.
            let delivered = self.store.delivered_message_comments(&task.id)?;
            comments.retain(|c| !delivered.contains(&c.id));
        }
        // The newest *finished* run: this run is already queued by now.
        let previous = self
            .store
            .runs(&org_store::runs::RunQuery {
                org_id: task.org_id.clone(),
                task_id: Some(task.id.clone()),
                agent_id: Some(agent.id.clone()),
                statuses: vec![
                    RunStatus::Succeeded,
                    RunStatus::Failed,
                    RunStatus::Cancelled,
                    RunStatus::TimedOut,
                ],
                limit: Some(1),
                ..Default::default()
            })?
            .into_iter()
            .next();
        let stopped = previous
            .as_ref()
            .is_some_and(|r| r.status == RunStatus::Cancelled);
        let notes = [
            self.materials(&task.id)?,
            self.case_context(&task.id)?,
            self.apps_context(&agent.id)?,
        ];
        let notes: Vec<String> = notes.into_iter().flatten().collect();
        let materials = (!notes.is_empty()).then(|| notes.join("\n"));
        let owned_areas = if follow_up {
            None
        } else {
            self.owned_areas(agent)?
        };
        let previous_failure = previous
            .filter(|r| {
                r.status == RunStatus::Failed && reset_at.is_none_or(|at| r.created_at > at)
            })
            .map(|r| r.error.unwrap_or_else(|| "unknown error".into()));
        let agents = self.store.agents(&task.org_id)?;
        let names: HashMap<String, String> = agents
            .iter()
            .map(|a| (a.id.clone(), a.name.clone()))
            .collect();
        let manager = agent
            .reports_to
            .as_ref()
            .and_then(|id| agents.iter().find(|a| &a.id == id))
            .map(|a| a.name.as_str());
        let mut direct_reports: Vec<String> = agents
            .iter()
            .filter(|a| {
                a.reports_to.as_deref() == Some(agent.id.as_str())
                    && a.status != AgentStatus::Terminated
            })
            .map(|a| a.name.clone())
            .collect();
        direct_reports.sort();
        let name_of = |actor: &Actor| match actor {
            Actor::Board(_) => "Board".to_string(),
            Actor::System => "Kite".to_string(),
            Actor::Agent(id) => names.get(id).cloned().unwrap_or_else(|| "An agent".into()),
        };
        let no_repo = self.repo_for(task)?.is_none();
        // Queued work gets a triage prompt instead of a delivery prompt: the
        // router sees the team's record and hands the task over.
        // Take in edits made to the agent's memory files before reading them.
        self.sync_memory(agent);
        let agent_notes = self.store.agent_note(&task.org_id, &agent.id)?;
        let triage = if !conversation && self.store.triage_pending(&task.id, &agent.id)? {
            let records = self.store.agent_records(&task.org_id)?;
            let team = org_core::intake::team_record(
                records
                    .iter()
                    .map(|r| org_core::intake::TeamLine {
                        name: &r.name,
                        role: r.role.as_str(),
                        status: r.status.as_str(),
                        open: r.open,
                        done: r.done,
                        spend_usd: r.spend.micros() as f64 / 1_000_000.0,
                        held_up: r.held_up,
                        up: r.up,
                        down: r.down,
                        reports_to: r.reports_to_name.as_deref(),
                    })
                    .collect(),
            );
            Some(org_core::intake::triage_block(
                &task.identifier,
                &agent.name,
                &team,
                agent_notes.as_deref(),
            ))
        } else {
            None
        };
        // A repo agent's repository and knowledge, on every new chat.
        let repo_block = if follow_up || triage.is_some() {
            None
        } else {
            self.repo_prompt_block(agent)?
        };
        let mut out = prompt::build(&prompt::PromptContext {
            org: &org,
            agent,
            task,
            project: project.as_ref(),
            sprint: sprint_line.as_deref(),
            goals: &goals,
            comments: &comments,
            name_of: &name_of,
            workdir,
            no_repo,
            follow_up,
            previous_failure: previous_failure.as_deref(),
            answers,
            messages,
            stopped,
            materials: materials.as_deref(),
            secret_env,
            skills_note,
            conversation,
            manager,
            direct_reports: &direct_reports,
            owned_areas: owned_areas.as_deref(),
            // Local runs: unchanged prompt. Only team runs (org-remote) go without tools.
            kite_tools: true,
            triage: triage.as_deref(),
            agent_notes: agent_notes.as_deref(),
        });
        if let Some(block) = repo_block {
            out.push_str(&block);
        }
        Ok(out)
    }

    // ─── Turn results ────────────────────────────────────────────────────

    /// Called for every finished turn. Ignores chats the engine doesn't own,
    /// runs that already finished and runs another call is already finishing,
    /// so it is safe to call more than once, also concurrently.
    ///
    /// Ending the run and moving its task happen under the orchestrator's
    /// lock: between the two the task is unlocked but still `in_progress`, and
    /// a tick in that gap would start a second run on it.
    pub async fn turn_finished(&self, outcome: TurnOutcome) -> Result<()> {
        let Some(run) = self.store.run_by_chat(&outcome.chat_id)? else {
            return Ok(());
        };
        if run.status != RunStatus::Running {
            return Ok(());
        }
        if !self
            .finishing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(run.id.clone())
        {
            return Ok(());
        }
        let result = self.finish_turn(run.clone(), outcome).await;
        self.finishing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&run.id);
        result
    }

    async fn finish_turn(&self, run: Run, mut outcome: TurnOutcome) -> Result<()> {
        // Re-read under the claim: an earlier call may have finished it meanwhile.
        let run = self.store.run(&run.id)?;
        if run.status != RunStatus::Running {
            return Ok(());
        }
        // Stopped at the time limit: whatever it was doing may be half done.
        let timed_out = self
            .timed_out
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&run.id)
            .is_some();
        if timed_out {
            let limit = self.config.run_time_limit.map(|d| d.as_secs() / 60).unwrap_or(0);
            outcome.end = TurnEnd::Error;
            outcome.error = Some(format!("Stopped after running longer than {limit} minutes"));
            outcome
                .unfinished_tool
                .get_or_insert_with(|| "whatever it was doing at the time limit".into());
        }
        // Whatever the run says about itself is stored and shown: no secret values in it.
        outcome.error = outcome.error.map(|t| self.redact_for_run(&run.id, &t));
        outcome.final_text = outcome.final_text.map(|t| self.redact_for_run(&run.id, &t));
        let task = run
            .task_id
            .as_deref()
            .map(|t| self.store.task(t))
            .transpose()?;

        // 1. Cost (may pause agents on a hard stop; stop the ones still running).
        if outcome.cost_usd.is_some() || outcome.input_tokens > 0 || outcome.output_tokens > 0 {
            let cost = self.store.record_cost(
                &Actor::System,
                NewCost {
                    agent_id: run.agent_id.clone(),
                    run_id: Some(run.id.clone()),
                    task_id: run.task_id.clone(),
                    provider: outcome.provider.clone(),
                    model: outcome.model.clone().unwrap_or_else(|| "unknown".into()),
                    priced: outcome.cost_usd.is_some(),
                    input_tokens: outcome.input_tokens,
                    output_tokens: outcome.output_tokens,
                    cost: outcome.cost_usd.map(money_from_usd).unwrap_or(Money::ZERO),
                    billing: Some(self.executor.billing_of(&self.store.agent(&run.agent_id)?)),
                },
            )?;
            for agent_id in cost.agents_to_stop.iter().filter(|a| **a != run.agent_id) {
                self.stop_live_runs(agent_id).await?;
            }
            if !cost.incidents.is_empty() {
                self.emit(OrgEvent::Org(run.org_id.clone()));
            }
        }

        // 2. Keep the agent's changes as a commit on the task branch (copied back first if it ran remotely).
        // (The lock is let go before the copy: finish_remote takes it too.)
        let was_remote = self
            .remote_runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(&run.id);
        let copy_back_failed = if was_remote {
            self.finish_remote(&run.id).await.err()
        } else {
            None
        };
        if let Some(e) = copy_back_failed {
            // The work is only on the remote now: stop here (another run would copy this Mac's older files over it).
            self.remote_copy_failed
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(run.id.clone());
            if let Some(t) = &run.task_id {
                let msg = format!("{e}. The changes are still in the task's folder on the remote machine; nothing else runs on this task until you look");
                self.store.record_failure(
                    t,
                    &run.agent_id,
                    &run.id,
                    recovery::Cause::Workspace,
                    &msg,
                    None,
                    recovery::Plan::Escalate,
                    None,
                )?;
                self.store
                    .add_comment(&Actor::System, t, &format!("{msg}."), Some(&run.id))?;
            }
        }
        let agent = self.store.agent(&run.agent_id)?;
        // A conversation, status card, skill test or map build produces no result to review, so nothing is kept from its folder.
        if let Some(t) = task.as_ref().filter(|t| {
            t.conversation_agent_id.is_none()
                && !matches!(t.origin, TaskOrigin::StatusCard | TaskOrigin::SkillTest | TaskOrigin::MapBuild)
        }) {
            if let Some(dir) = &t.worktree_path {
                let msg = format!(
                    "{}: {}\n\nRun {} by {}",
                    t.identifier, t.title, run.id, agent.name
                );
                if let Err(e) = self.workspaces.snapshot(Path::new(dir), &msg, &agent.name) {
                    tracing::warn!(target: "kite::org", "snapshot of {} failed: {e}", t.identifier);
                }
            }
        }

        // 3. Finish the run (the store moves the agent and clears the task lock).
        // From here until the task has moved, no tick may run (see the doc above).
        let _tick = self.tick_lock.lock().await;
        let status = match outcome.end {
            _ if timed_out => RunStatus::TimedOut,
            TurnEnd::Done => RunStatus::Succeeded,
            TurnEnd::Interrupted => RunStatus::Cancelled,
            TurnEnd::Error => RunStatus::Failed,
        };
        self.store
            .finish_run(&run.id, status, outcome.error.as_deref())?;
        self.close_tools(&run.id, Some(&outcome.chat_id)).await;

        // 4. Move the task.
        if let Some(t) = task.map(|t| self.store.task(&t.id)).transpose()? {
            self.apply_result(&run, &agent, &t, &outcome)?;
            if t.origin == TaskOrigin::FirstWin {
                self.after_first_win(&t)?;
            }
            self.emit(OrgEvent::Task(t.id.clone()));
        }
        // A handoff the agent asked for, only after a turn that finished cleanly.
        if outcome.end == TurnEnd::Done {
            self.apply_queued_handoff(&run.id)?;
        }
        self.emit(OrgEvent::Run(run.id.clone()));
        self.emit(OrgEvent::Agent(run.agent_id.clone()));
        self.poke();
        Ok(())
    }

    fn apply_result(
        &self,
        run: &Run,
        agent: &Agent,
        task: &Task,
        outcome: &TurnOutcome,
    ) -> Result<()> {
        let me = Actor::Agent(agent.id.clone());
        // The router's triage run finished: close the intake claim. A failed or
        // stopped run leaves it open, so the router gets the task again.
        if outcome.end == TurnEnd::Done
            && self.store.triage_pending(&task.id, &agent.id)?
        {
            self.store.mark_triaged(&Actor::System, &task.id)?;
        }
        // A status card's result is its summary. It never retries by itself: a failure
        // is shown on the card, and the Board decides whether to spend another run.
        if task.origin == TaskOrigin::StatusCard {
            if let Some(card) = self.store.status_card_for_task(&task.id)? {
                let result = match outcome.end {
                    TurnEnd::Done => Ok(outcome.final_text.as_deref().unwrap_or("")),
                    TurnEnd::Interrupted => Err("The refresh was stopped"),
                    TurnEnd::Error => {
                        Err(outcome.error.as_deref().unwrap_or("The agent's run failed"))
                    }
                };
                self.store.finish_card_refresh(&card.id, result)?;
                self.emit(OrgEvent::Org(card.org_id));
                if let Some(dir) = self.store.task(&task.id)?.worktree_path.as_deref() {
                    let _ = self
                        .workspaces
                        .discard(self.repo_for(task)?.as_deref(), Path::new(dir));
                }
            }
            return Ok(());
        }
        // A map build's result is the diagram it saved; like a status card, it never retries by itself.
        if task.origin == TaskOrigin::MapBuild {
            return self.finish_map_build_run(task, outcome);
        }
        // A skill test's result is its output; like a status card, it never retries by itself.
        if task.origin == TaskOrigin::SkillTest {
            if let Some(test) = self.store.skill_test_for_task(&task.id)? {
                let result = match outcome.end {
                    TurnEnd::Done => Ok(outcome.final_text.as_deref().unwrap_or("")),
                    TurnEnd::Interrupted => Err("The test was stopped"),
                    TurnEnd::Error => {
                        Err(outcome.error.as_deref().unwrap_or("The agent's run failed"))
                    }
                };
                self.store.finish_skill_test(&test.id, result)?;
                self.emit(OrgEvent::Org(test.org_id));
                if let Some(dir) = self.store.task(&task.id)?.worktree_path.as_deref() {
                    let _ = self
                        .workspaces
                        .discard(self.repo_for(task)?.as_deref(), Path::new(dir));
                }
            }
            return Ok(());
        }
        // A conversation parks after each turn and never goes to review. Failures
        // take the same recovery path as task work, unless `/new` replaced the run.
        if task.conversation_agent_id.is_some() {
            let superseded = self
                .store
                .conversation_reset_at(&task.id)?
                .is_some_and(|at| run.created_at <= at);
            match outcome.end {
                TurnEnd::Done => {
                    self.store.settle_conversation_turn(
                        &agent.id,
                        &task.id,
                        run,
                        outcome.final_text.as_deref(),
                    )?;
                    if !superseded {
                        self.queue_channel_reply(&task.id, &run.id, outcome.final_text.as_deref())?;
                        self.room_reply(&task.id, &agent.id, outcome.final_text.as_deref())?;
                    }
                    if !self
                        .remote_copy_failed
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .remove(&run.id)
                    {
                        self.store.resolve_recovered(&task.id)?;
                    }
                    return Ok(());
                }
                TurnEnd::Interrupted => {
                    return self
                        .store
                        .settle_conversation_turn(&agent.id, &task.id, run, None)
                }
                TurnEnd::Error if superseded => {
                    return self
                        .store
                        .settle_conversation_turn(&agent.id, &task.id, run, None)
                }
                TurnEnd::Error => {}
            }
        }
        match outcome.end {
            TurnEnd::Done => {
                let text = outcome.final_text.as_deref().map(str::trim).unwrap_or("");
                if task.status != TaskStatus::InProgress {
                    // Someone moved it while the agent worked; keep their decision.
                    if !text.is_empty() {
                        self.store.add_comment(&me, &task.id, text, Some(&run.id))?;
                    }
                    return Ok(());
                }
                if let Some(reason) = prompt::blocked_reason(text) {
                    self.store.add_comment(
                        &me,
                        &task.id,
                        &format!("Blocked: {reason}"),
                        Some(&run.id),
                    )?;
                    self.store
                        .transition_task(&me, &task.id, TaskStatus::Blocked, None)?;
                    self.note_delegated_result(task, "is blocked")?;
                } else if task.origin == TaskOrigin::Planning
                    && self.store.open_plan(&task.id)?.is_some()
                {
                    // The plan is with the Board: nothing to review, nothing to do until they answer.
                    if !text.is_empty() {
                        self.store.add_comment(&me, &task.id, text, Some(&run.id))?;
                    }
                    self.park_planning_task(&me, task)?;
                } else {
                    let body = if text.is_empty() {
                        "Finished (no summary given)."
                    } else {
                        text
                    };
                    self.store.add_comment(&me, &task.id, body, Some(&run.id))?;
                    // A manager isn't ready for review while its delegated
                    // children are still being worked on. Park it as blocked
                    // and wake it when the last one reaches a stopping point
                    // (`note_delegated_result`), so the Board can't accept an
                    // empty result before the work it delegated comes back.
                    let waiting = self.open_delegated_children(task, &agent.id)?;
                    if waiting.is_empty() {
                        self.store
                            .transition_task(&me, &task.id, TaskStatus::InReview, None)?;
                        self.note_delegated_result(task, "is ready for review")?;
                        // The branch is the result's work product (one per task, kept current).
                        if let Some(diff) = task
                            .worktree_path
                            .as_deref()
                            .and_then(|d| self.workspaces.diff_stat(Path::new(d)))
                            .filter(|d| !d.is_empty())
                        {
                            self.record_branch(&task.id, &task.identifier, &diff, Some(&run.id));
                        }
                    } else {
                        let list = waiting
                            .iter()
                            .map(|c| c.identifier.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        self.store.add_comment(
                            &Actor::System,
                            &task.id,
                            &format!("Waiting on {list} before this can be reviewed."),
                            Some(&run.id),
                        )?;
                        self.store
                            .park_on_children(&me, &task.id)?;
                        self.note_delegated_result(task, "is blocked")?;
                    }
                }
            }
            // Paused or stopped: the task stays in progress and resumes later.
            TurnEnd::Interrupted => {}
            TurnEnd::Error => {
                let why = outcome.error.as_deref().unwrap_or("The agent's run failed");
                let cause = recovery::classify(why);
                let attempt = self
                    .store
                    .open_recovery(&task.id)?
                    .map(|a| a.attempts)
                    .unwrap_or(0)
                    + 1;
                let plan =
                    recovery::plan(cause, attempt, outcome.unfinished_tool.is_some(), &task.id);
                let reset = recovery::quota_reset_epoch(why)
                    .and_then(|s| chrono::DateTime::from_timestamp(s, 0));
                let action = self.store.record_failure(
                    &task.id,
                    &agent.id,
                    &run.id,
                    cause,
                    why,
                    outcome.unfinished_tool.as_deref(),
                    plan,
                    reset,
                )?;
                let note = match plan {
                    recovery::Plan::RetryIn(0) => format!("Run failed: {why}. {} will continue now (attempt {} of {}).", agent.name, action.attempts, action.max_attempts),
                    recovery::Plan::RetryIn(s) => format!("Run failed: {why}. {} will continue in {}s (attempt {} of {}).", agent.name, s, action.attempts, action.max_attempts),
                    recovery::Plan::WaitForQuota => format!("Run stopped: {why}. Waiting for the usage limit to reset, then {} continues.", agent.name),
                    recovery::Plan::Escalate => match &outcome.unfinished_tool {
                        Some(tool) => format!("Run stopped while using {tool}, so its outcome is uncertain. Needs your attention: check what it did, then retry."),
                        None => format!("Run failed: {why}. Needs your attention: {}", cause.explain()),
                    },
                };
                self.store
                    .add_comment(&Actor::System, &task.id, &note, Some(&run.id))?;
                self.emit(OrgEvent::Org(task.org_id.clone()));
            }
        }
        // A failed copy-back keeps its recovery item even after a good turn.
        let kept = self
            .remote_copy_failed
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&run.id);
        if outcome.end == TurnEnd::Done && !kept {
            self.store.resolve_recovered(&task.id)?;
        }
        Ok(())
    }

    /// Subtasks of `task` assigned to another agent that are still being
    /// worked on (backlog, todo or in progress). A subtask in review or
    /// blocked has reached a stopping point: the manager can act on it, so it
    /// no longer keeps the parent waiting.
    fn open_delegated_children(&self, task: &Task, agent_id: &str) -> Result<Vec<Task>> {
        let page = self.store.tasks(&org_store::tasks::TaskQuery {
            org_id: task.org_id.clone(),
            parent_id: Some(Some(task.id.clone())),
            statuses: vec![
                TaskStatus::Backlog,
                TaskStatus::Todo,
                TaskStatus::InProgress,
            ],
            ..Default::default()
        })?;
        Ok(page
            .tasks
            .into_iter()
            .filter(|c| c.assignee_agent_id.as_deref() != Some(agent_id))
            .collect())
    }

    /// Tell the manager who delegated `child` that it reached a stopping point,
    /// and wake it if it had parked in review or on the children.
    ///
    /// The parent task belongs to the manager when the two are assigned to
    /// different agents. A System comment records the child's state; an
    /// `in_review` parent is sent back to `in_progress`, and a parent blocked
    /// on children goes back to `todo` once none are left, so the
    /// orchestrator can start the manager's review run. Done and cancelled
    /// parents get nothing; a live parent gets the comment but is not
    /// reopened. Same-agent parent/child work, and a conversation's handoff
    /// links, get nothing.
    fn note_delegated_result(&self, child: &Task, state: &str) -> Result<()> {
        let Some(parent_id) = child.parent_id.as_deref() else {
            return Ok(());
        };
        let parent = self.store.task(parent_id)?;
        if parent.assignee_agent_id.is_none()
            || parent.assignee_agent_id == child.assignee_agent_id
            || matches!(parent.status, TaskStatus::Done | TaskStatus::Cancelled)
        {
            return Ok(());
        }
        let body = format!(
            "{} {}: {}. Work you delegated needs your attention.",
            child.identifier, state, child.title
        );
        self.store
            .add_comment(&Actor::System, &parent.id, &body, None)?;
        // A manager that ended its turn after delegating is in review (older
        // runs) or blocked on its children (current); send it back so it can
        // read the result. A live run or a task hold is left to the
        // orchestrator, which already sees the comment on its next turn.
        let parent_agent = parent.assignee_agent_id.as_deref().unwrap_or("");
        let still_waiting = !self
            .open_delegated_children(&parent, parent_agent)?
            .is_empty();
        if parent.status == TaskStatus::InReview
            && self.store.task_queue(&parent.id)?.live_run_id.is_none()
        {
            self.store
                .transition_task(&Actor::System, &parent.id, TaskStatus::InProgress, None)?;
        } else if parent.status == TaskStatus::Blocked && !still_waiting {
            self.store
                .transition_task(&Actor::System, &parent.id, TaskStatus::Todo, None)?;
        }
        self.emit(OrgEvent::Task(parent.id.clone()));
        self.poke();
        Ok(())
    }

    /// Save the Ledger's newest chained entry in the vault (the Keychain), at
    /// most once a minute, so a rewrite of history in the database file is
    /// caught by [`org_store::OrgStore::verify_ledger`] even if the rewriter
    /// recomputes every hash. No vault: nothing is anchored.
    pub fn anchor_ledger(&self) {
        let Some(vault) = &self.config.vault else { return };
        {
            let mut at = self.anchored_at.lock().unwrap_or_else(|p| p.into_inner());
            if at.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
                return;
            }
            *at = Some(Instant::now());
        }
        let Ok(Some(head)) = self.store.ledger_head() else { return };
        if self.ledger_anchor().as_ref() == Some(&head) {
            return;
        }
        // A broken chain must not be blessed by a fresh anchor.
        if !self.store.chain_holds_since(self.ledger_anchor().as_ref()).unwrap_or(false) {
            tracing::warn!(target: "kite::org", "the Ledger's hash chain doesn't hold; not anchoring it");
            return;
        }
        if let Ok(v) = org_core::secrets::SecretValue::new(head.encode()) {
            if let Err(e) = vault.put(LEDGER_ANCHOR, 0, &v) {
                tracing::warn!(target: "kite::org", "couldn't anchor the Ledger: {e}");
            }
        }
    }

    /// The Ledger head last anchored in the vault, if any.
    pub fn ledger_anchor(&self) -> Option<org_store::ledger::LedgerHead> {
        let v = self.config.vault.as_ref()?.get(LEDGER_ANCHOR, 0).ok()??;
        org_store::ledger::LedgerHead::decode(v.expose())
    }

    /// After a restart: a run Kite closed on while one of its tools was still
    /// running (read from the saved transcript) may have half done it, so its
    /// automatic retry is replaced by a Board escalation naming the tool.
    /// Returns how many were escalated.
    pub fn escalate_uncertain_crashes(&self) -> Result<usize> {
        let mut n = 0;
        for org in self.store.orgs()? {
            for a in self.store.recovery_actions(&org.id, false)? {
                if a.status == "needs_board" || a.uncertain_tool.is_some() || a.message != org_store::INTERRUPTED_RUN {
                    continue;
                }
                let Some(run_id) = &a.last_run_id else { continue };
                let Some(chat) = self.store.run(run_id)?.chat_id else { continue };
                let Some(tool) = self.executor.interrupted_tool(&chat) else { continue };
                self.store.record_failure(
                    &a.task_id,
                    &a.agent_id,
                    run_id,
                    a.cause,
                    &a.message,
                    Some(&tool),
                    recovery::Plan::Escalate,
                    None,
                )?;
                self.store.add_comment(
                    &Actor::System,
                    &a.task_id,
                    &format!("Kite closed while this run was using {tool}, so its outcome is uncertain. Needs your attention: check what it did, then retry."),
                    Some(run_id),
                )?;
                self.emit(OrgEvent::Org(org.id.clone()));
                n += 1;
            }
        }
        Ok(n)
    }

    /// Stop runs past [`EngineConfig::run_time_limit`]. A stopped run's turn
    /// is then recorded as `timed_out` and escalated (see `finish_turn`); one
    /// whose process never reports back within [`TIMEOUT_GRACE`] is finished
    /// here the same way. Returns how many runs were stopped or finished.
    pub async fn stop_overdue_runs(&self) -> Result<usize> {
        let Some(limit) = self.config.run_time_limit else {
            return Ok(0);
        };
        let before = self.store.now()
            - chrono::Duration::from_std(limit).unwrap_or(chrono::Duration::hours(2));
        let mut acted = 0;
        for run in self.store.runs_running_since(before)? {
            let stopped_at = {
                let mut map = self.timed_out.lock().unwrap_or_else(|p| p.into_inner());
                let first = !map.contains_key(&run.id);
                let at = *map.entry(run.id.clone()).or_insert_with(Instant::now);
                (!first).then_some(at)
            };
            let Some(chat) = run.chat_id.clone() else {
                self.timed_out.lock().unwrap_or_else(|p| p.into_inner()).remove(&run.id);
                self.store.finish_run(&run.id, RunStatus::TimedOut, Some("Never reported back"))?;
                acted += 1;
                continue;
            };
            match stopped_at {
                None => {
                    tracing::warn!(target: "kite::org", "run {} passed its time limit; stopping it", run.id);
                    self.executor.stop(&chat).await;
                    acted += 1;
                }
                Some(at) if at.elapsed() >= TIMEOUT_GRACE => {
                    // The process never reported its end: finish it as if it had.
                    let agent = self.store.agent(&run.agent_id)?;
                    self.turn_finished(TurnOutcome {
                        chat_id: chat,
                        end: TurnEnd::Error,
                        provider: agent.provider,
                        model: None,
                        cost_usd: None,
                        input_tokens: 0,
                        output_tokens: 0,
                        error: None,
                        final_text: None,
                        unfinished_tool: None,
                    })
                    .await?;
                    acted += 1;
                }
                Some(_) => {}
            }
        }
        Ok(acted)
    }

    pub(crate) async fn stop_live_runs(&self, agent_id: &str) -> Result<()> {
        for run in self.store.live_runs(agent_id)? {
            match &run.chat_id {
                Some(chat) => self.executor.stop(chat).await,
                // Queued but never started: nothing to kill.
                None => {
                    self.store.finish_run(
                        &run.id,
                        RunStatus::Cancelled,
                        Some("Stopped before it started"),
                    )?;
                }
            }
        }
        Ok(())
    }

    // ─── Board actions with effects ──────────────────────────────────────

    /// Pause an agent; a running turn is stopped (process tree killed).
    pub async fn pause_agent(
        &self,
        actor: &Actor,
        agent_id: &Id,
        reason: Option<&str>,
    ) -> Result<Agent> {
        let (agent, effect) = self.store.pause_agent(actor, agent_id, reason)?;
        if effect == PauseEffect::CancelRunThenPause {
            self.stop_live_runs(agent_id).await?;
        }
        self.emit(OrgEvent::Agent(agent_id.clone()));
        Ok(agent)
    }

    /// Pause every agent in the org (the kill switch, ⌘⇧.).
    pub async fn pause_all(&self, actor: &Actor, org_id: &Id) -> Result<usize> {
        let mut n = 0;
        for a in self.store.agents(org_id)? {
            if matches!(
                a.status,
                org_core::AgentStatus::Idle
                    | org_core::AgentStatus::Running
                    | org_core::AgentStatus::Error
            ) {
                self.pause_agent(actor, &a.id, Some("Paused with Pause all"))
                    .await?;
                n += 1;
            }
        }
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(n)
    }

    /// Resume a paused or errored agent and look for work at once.
    pub fn resume_agent(&self, actor: &Actor, agent_id: &Id) -> Result<Agent> {
        let agent = self.store.resume_agent(actor, agent_id)?;
        self.emit(OrgEvent::Agent(agent_id.clone()));
        self.poke();
        Ok(agent)
    }

    /// Stop the agent's runs and terminate it (irreversible).
    pub async fn terminate_agent(&self, actor: &Actor, agent_id: &Id) -> Result<Agent> {
        self.stop_live_runs(agent_id).await?;
        let agent = self.store.terminate_agent(actor, agent_id)?;
        self.emit(OrgEvent::Agent(agent_id.clone()));
        self.emit(OrgEvent::Org(agent.org_id.clone()));
        Ok(agent)
    }

    /// What the result card shows for a task in review.
    pub fn result_summary(&self, task_id: &Id) -> Result<ResultSummary> {
        let task = self.store.task(task_id)?;
        let diff = task
            .worktree_path
            .as_deref()
            .and_then(|d| self.workspaces.diff_stat(Path::new(d)))
            .filter(|d| !d.is_empty());
        Ok(ResultSummary {
            branch_dir: task.worktree_path.clone(),
            diff,
            task,
        })
    }

    /// Accept a result: merge the worktree (if any) and mark the task done.
    /// A branch that changed nothing isn't merged: its worktree and branch
    /// are removed and the thread says nothing was merged.
    /// A merge conflict leaves the task in review and the repo untouched.
    /// Refused while a run holds the task; the move to done is guarded by the
    /// status version read at the start, so a concurrent send-back wins.
    pub fn accept_result(&self, actor: &Actor, task_id: &Id) -> Result<Task> {
        let task = self.store.task(task_id)?;
        if task.status != TaskStatus::InReview {
            return Err(OrgError::invalid(format!(
                "{} isn't waiting for review",
                task.identifier
            )));
        }
        org_core::review_policy::check_signoff(task.review_policy, actor, &task.created_by)?;
        // A merge removes the worktree: never while a run is still editing it.
        let live = self.store.runs(&org_store::runs::RunQuery {
            org_id: task.org_id.clone(),
            task_id: Some(task.id.clone()),
            statuses: vec![RunStatus::Queued, RunStatus::Running],
            limit: Some(1),
            ..Default::default()
        })?;
        if !live.is_empty() || task.execution_run_id.is_some() {
            return Err(OrgError::conflict(
                format!("{} still has a run in progress; wait for it to end, then accept", task.identifier),
                task.assignee_agent_id.clone(),
            ));
        }
        if let (Some(dir), Some(repo)) = (task.worktree_path.as_deref(), self.repo_for(&task)?) {
            let unchanged = self
                .workspaces
                .diff_stat(Path::new(dir))
                .is_some_and(|d| d.is_empty());
            if unchanged {
                self.workspaces
                    .discard(Some(&repo), Path::new(dir))
                    .map_err(OrgError::invalid)?;
                self.store.add_comment(
                    &Actor::System,
                    &task.id,
                    "Accepted. The branch had no code changes, so nothing was merged.",
                    None,
                )?;
                self.store.update_task(
                    &Actor::System,
                    &task.id,
                    TaskPatch {
                        worktree_path: Some(None),
                        ..Default::default()
                    },
                )?;
            } else if Path::new(dir).join(".git").exists() || crate::git::is_workspace(Path::new(dir)) {
                let merged = self
                    .workspaces
                    .merge(
                        &repo,
                        Path::new(dir),
                        &format!("Merge {}: {}", task.identifier, task.title),
                    )
                    .map_err(OrgError::invalid)?;
                self.store.add_comment(
                    &Actor::System,
                    &task.id,
                    &format!(
                        "Merged `{}` ({}).",
                        merged.branch,
                        &merged.commit[..merged.commit.len().min(10)]
                    ),
                    None,
                )?;
                self.record_merge(actor, &task.id, &merged.branch, &merged.commit);
                self.store.update_task(
                    &Actor::System,
                    &task.id,
                    TaskPatch {
                        worktree_path: Some(None),
                        ..Default::default()
                    },
                )?;
            }
        }
        // Version-guarded: a send-back that landed during the merge wins, and
        // the task goes on in progress instead of being marked done.
        let done = self.store.transition_task(
            actor,
            &task.id,
            TaskStatus::Done,
            Some(task.status_version),
        )?;
        self.emit(OrgEvent::Task(task.id.clone()));
        // Work that was waiting on this can start now.
        for t in self.store.unblocked_by(&task.id)? {
            self.emit(OrgEvent::Task(t.id));
        }
        self.poke();
        Ok(done)
    }

    /// Send a result back with a note; the agent continues in the same chat.
    pub fn send_back(&self, actor: &Actor, task_id: &Id, note: &str) -> Result<Task> {
        let task = self.store.task(task_id)?;
        if task.status != TaskStatus::InReview {
            return Err(OrgError::invalid(format!(
                "{} isn't waiting for review",
                task.identifier
            )));
        }
        self.store.add_comment(actor, &task.id, note, None)?;
        let t = self
            .store
            .transition_task(actor, &task.id, TaskStatus::InProgress, None)?;
        self.emit(OrgEvent::Task(task.id.clone()));
        self.poke();
        Ok(t)
    }

    /// Throw a result away and cancel the task.
    pub fn discard_result(&self, actor: &Actor, task_id: &Id) -> Result<Task> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board can discard work"));
        }
        let task = self.store.task(task_id)?;
        if let Some(dir) = task.worktree_path.as_deref() {
            self.workspaces
                .discard(self.repo_for(&task)?.as_deref(), Path::new(dir))
                .map_err(OrgError::invalid)?;
            self.store.update_task(
                &Actor::System,
                &task.id,
                TaskPatch {
                    worktree_path: Some(None),
                    ..Default::default()
                },
            )?;
        }
        let t = self
            .store
            .transition_task(actor, &task.id, TaskStatus::Cancelled, None)?;
        self.emit(OrgEvent::Task(task.id.clone()));
        Ok(t)
    }
}

/// The vault entry holding the Ledger's anchored head (`seq:hash`).
pub const LEDGER_ANCHOR: &str = "kite-ledger-anchor";

/// How long a run stopped at the time limit has to report its end before the
/// engine finishes it itself.
pub const TIMEOUT_GRACE: Duration = Duration::from_secs(5 * 60);

/// Write a file readable only by its owner (it holds a run token).
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    opts.mode(0o600);
    opts.open(path)?.write_all(bytes)
}
