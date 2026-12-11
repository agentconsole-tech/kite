//! Binds the org engine (`../../org`, plan/v2 08 §8.8 step 5) to the app:
//! opens `<app data>/org/org.sqlite3`, starts the orchestrator and the
//! private `org-api` socket, and exposes one `rust_org_*` command per store or
//! engine call. All logic stays in the org crates; this file only wires and
//! forwards (Kite rule: Rust computes, TS renders).
//!
//! - **Executor:** the existing agent runtime (`AgentState`), so org runs are
//!   ordinary agent chats and their transcripts show in Tools → Chats.
//! - **Turn results:** `agent.rs`'s `TauriSink::turn_updated` calls
//!   [`on_turn`], which hands finished turns to `Engine::turn_finished`.
//! - **Agent tools:** each run's MCP config launches *this executable* with
//!   `--kite-mcp` (see `main.rs`), so nothing extra is bundled or signed.
//! - **Events:** every change is emitted as `org:changed` with an
//!   `OrgEvent` (`{kind: "agent"|"task"|"run"|"org", id}`); screens re-read.
//!   `org:notification` carries a worded `Notification` when the Board should be told.
//! - **Actor:** commands act as the Board. Kite is single-user locally
//!   (local-trust mode); the Team tier adds more humans later.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use agent_core::{Turn, TurnStatus};
use agent_store::AgentStore;
use base64::Engine as _;
use org_core::approval_rules::Decision;
use org_core::org_tree::TreeNode;
use org_core::{
    Actor, Agent, Approval, BudgetIncident, BudgetPolicy, BudgetScope, Comment, Goal, Id, Money, Org, OrgError, Project, Run, Sprint, Task, TaskStatus,
};
use org_engine::git::GitWorkspaces;
use org_engine::runtime_exec::{outcome_from_turn, RuntimeExecutor};
use org_engine::{Engine, EngineConfig, EngineSink, OrgEvent, ResultSummary, ToolsConfig};
use org_store::agents::{AgentPatch, AgentRevision, Hired, NewAgent, SetupItem};
use org_store::approvals::{ApprovalComment, Decided};
use org_store::budgets::{BudgetInput, BudgetLine, SpendRow};
use org_store::dashboard::Dashboard;
use org_store::commentary::{Commentary, CommentaryQuery};
use org_store::ledger::{LedgerPage, LedgerQuery, TimelineDay};
use org_store::orgs::{NewOrg, OrgPatch};
use org_store::policy::PolicyRule;
use org_store::interactions::{Interaction, ResolvedInteraction};
use org_store::recovery::RecoveryAction;
use org_store::documents::{AnnotationThread, ArtifactQuery, ArtifactStack, Attachment, Document, DocumentInput, DocumentRevision, WorkProduct};
use org_engine::documents::Preview;
use org_store::routines::{Routine, RoutineDef, RoutineRevision, RoutineRun};
use org_store::steering::{QueuedMessage, TaskQueue};
use org_engine::steering::Sent;
use org_store::runs::RunQuery;
use org_store::sprints::{NewSprint, SprintPatch, SprintProgress};
use org_store::tasks::{CreatedTask, NewTask, TaskPage, TaskPatch, TaskQuery};
use org_store::work::{GoalPatch, NewGoal, NewProject, ProjectPatch};
use org_core::preferences::{SidebarChange, SidebarPrefs, TaskViewPrefs};
use org_store::search::{SearchQuery, SearchResults};
use org_store::task_views::{TaskView, TaskViewFilter};
use org_core::secrets::{BindingTarget, SecretValue};
use org_engine::secrets::CreatedApiKey;
use org_store::secrets::{AgentApiKey, Binding, NewBinding, Secret, UserSecretDefinition};
use org_core::skills::{AgentSkillMode, AgentSkillPolicy};
use org_engine::skills::SkillCatalog;
use org_store::skills::LibrarySkill;
use org_store::conversations::{ChatHandoff, ChatSummary, ChatView};
use org_core::plans::PlanItem;
use org_engine::plans::AskOutcome;
use org_store::plans::{AutonomySuggestion, Brief, GoalRow};
use org_engine::map::{MapView, ScanReport};
use org_core::plans::MapChange;
use org_store::findings::Finding;
use org_core::first_run::StarterAgent;
use org_core::cockpit::CompanyBlueprint;
use org_core::templates::TemplateChoice;
use org_engine::first_run::FirstRunProposal;
use org_engine::templates::TemplateView;
use org_store::first_run::FirstRunState;
use org_core::subscriptions::{NewSubscription, Subscription, SubscriptionStatus};
use org_core::plugins::Plugin;
use org_engine::plugins::PluginPageView;
use org_core::managed_agents::{ManagedAgentProfile, ManagedAgentSetup};
use org_store::cases::{Case, CaseDetail, CasePatch, CaseQuery, CaseRow, NewCase};
use org_store::status_cards::{CardInput, CardUpdate, StatusCard};
use org_core::connectors::ActionPolicy;
use org_core::flows::FlowTrigger;
use org_store::flows::{Flow, FlowInput, FlowRun};
use org_engine::connectors::AppSetup;
use org_store::connectors::{AppConnection, ConnectorsView};
use org_store::OrgStore;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::agent::AgentState;

use org_core::interactions::{Resolver, Response};
use org_core::routines::{RoutineStatus, Variable};
use agent_core::Recurrence;
use std::collections::BTreeMap;

type R<T> = Result<T, OrgError>;

/// Shared by every command: the store and the engine on top of it.
pub struct OrgState {
    store: Arc<OrgStore>,
    engine: Arc<Engine>,
    /// Kite's app data folder (every database lives under it).
    data_dir: std::path::PathBuf,
}

impl OrgState {
    /// The org store, for sibling modules (the editor reads tasks/worktrees).
    pub(crate) fn store(&self) -> &Arc<OrgStore> {
        &self.store
    }
}

/// What [`on_turn`] needs, set once by [`init`].
struct Hook {
    engine: Arc<Engine>,
    agent_store: Arc<AgentStore>,
}
static HOOK: OnceLock<Hook> = OnceLock::new();

/// The local Board (single user). See module doc.
fn board() -> Actor {
    Actor::Board("board".into())
}

/// Most notifications held while the window isn't listening yet (oldest dropped past it).
const HELD_NOTIFICATIONS_MAX: usize = 500;

/// The engine's sink. Until the window calls `rust_org_notifications_ready`, notifications
/// are held instead of emitted: the first tick runs before the webview has its
/// `org:notification` listener, and the engine has already saved its cursor past them,
/// so an emit then (the morning brief on a late launch, catch-up from while Kite was
/// closed) would be lost for good.
struct OrgSink {
    app: AppHandle,
    /// `Some` until the window is ready; then every notification is emitted live.
    held: std::sync::Mutex<Option<Vec<org_core::notify::Notification>>>,
}
impl EngineSink for OrgSink {
    fn changed(&self, event: &OrgEvent) {
        let _ = self.app.emit("org:changed", event);
    }
    fn notify(&self, notification: &org_core::notify::Notification) {
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        match held.as_mut() {
            Some(list) => {
                if list.len() >= HELD_NOTIFICATIONS_MAX {
                    list.remove(0);
                }
                list.push(notification.clone());
            }
            None => {
                let _ = self.app.emit("org:notification", notification);
            }
        }
    }
}
static SINK: OnceLock<Arc<OrgSink>> = OnceLock::new();

fn changed(app: &AppHandle, event: OrgEvent) {
    let _ = app.emit("org:changed", event);
}

/// Workspace services on the agent Supervisor: own process group, tree kill, killed when Kite quits.
struct SupervisedServices {
    sup: agent_supervisor::Supervisor,
    children: std::sync::Mutex<std::collections::HashMap<String, agent_supervisor::ChildHandle>>,
}

impl std::fmt::Debug for SupervisedServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SupervisedServices")
    }
}

#[async_trait::async_trait]
impl org_engine::ports::ServiceRunner for SupervisedServices {
    async fn start(&self, label: &str, program: &str, args: &[String], cwd: &std::path::Path) -> Result<String, String> {
        let spec = agent_supervisor::SpawnSpec { label: label.into(), program: program.into(), args: args.to_vec(), cwd: Some(cwd.to_path_buf()), env: vec![], pipe_stdin: false, stream_lines: false };
        let child = self.sup.spawn(spec)?;
        let key = child.id.to_string();
        self.children.lock().unwrap_or_else(|p| p.into_inner()).insert(key.clone(), child);
        Ok(key)
    }
    async fn stop(&self, handle: &str) {
        let child = self.children.lock().unwrap_or_else(|p| p.into_inner()).get(handle).map(|c| c.id);
        if let Some(id) = child {
            self.sup.kill(id).await;
        }
    }
    fn output(&self, handle: &str) -> Vec<String> {
        let out = self.children.lock().unwrap_or_else(|p| p.into_inner()).get(handle).map(|c| c.recent_output()).unwrap_or_default();
        let lines: Vec<String> = out.lines().map(str::to_string).collect();
        lines[lines.len().saturating_sub(300)..].to_vec()
    }
    fn exited(&self, handle: &str) -> Option<String> {
        let reason = self.children.lock().unwrap_or_else(|p| p.into_inner()).get(handle).and_then(|c| c.try_exit());
        reason.map(|r| match r {
            agent_supervisor::ExitReason::Exited { code } => format!("exited with code {code}"),
            agent_supervisor::ExitReason::Signaled { signal } => format!("killed by signal {signal}"),
            agent_supervisor::ExitReason::Stopped => "stopped".into(),
        })
    }
}

/// The quick model for the decision model and fast responses: the founder's
/// agent CLI as a plain text generator (Brain's `llm::AgentClient`), found on
/// first use (detection runs a login shell, so never at startup).
#[derive(Default)]
struct CliQuick {
    client: tokio::sync::OnceCell<Option<llm::AgentClient>>,
}

impl std::fmt::Debug for CliQuick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CliQuick")
    }
}

#[async_trait::async_trait]
impl org_engine::ports::QuickModel for CliQuick {
    async fn complete(&self, model: Option<&str>, system: &str, prompt: &str) -> Result<String, String> {
        use llm::LlmClient;
        let client = self
            .client
            .get_or_init(|| async { tokio::task::spawn_blocking(|| llm::AgentClient::detect(None)).await.ok().flatten() })
            .await
            .clone()
            .ok_or_else(|| "No agent CLI is installed on this Mac".to_string())?;
        client.with_model(model.map(str::to_string)).complete(system, prompt).await.map_err(|e| e.to_string())
    }
}

/// Open the org database, build the engine on the agent runtime, serve `org-api` and start the orchestrator.
pub fn init(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let data = app.path().app_data_dir()?;
    let dir = data.join("org");
    let store = Arc::new(OrgStore::open(&dir.join("org.sqlite3"))?);
    let agent = app.state::<AgentState>();
    let executor = Arc::new(RuntimeExecutor { runtime: agent.runtime.clone(), store: agent.store.clone() });
    let workspaces = Arc::new(GitWorkspaces { scratch_root: dir.join("workspaces") });

    // Per-run MCP configs hold tokens that died with the last session.
    let run_dir = dir.join("runs");
    let _ = std::fs::remove_dir_all(&run_dir);
    // So do the per-run copies of library skills.
    let _ = std::fs::remove_dir_all(dir.join("skills").join("runs"));
    let socket = org_api::socket_path(&data);
    let tools = std::env::current_exe().ok().map(|exe| ToolsConfig {
        mcp_command: exe,
        mcp_args: vec!["--kite-mcp".into()],
        socket_path: socket.clone(),
        run_dir,
        approval_timeout: Duration::from_secs(15 * 60),
    });
    if tools.is_none() {
        tracing::warn!(target: "kite::org", "couldn't find Kite's executable; org runs start without Kite's tools");
    }

    if cfg!(debug_assertions) && std::env::var("KITE_KEYCHAIN").as_deref() != Ok("1") {
        tracing::info!(target: "kite::org", "dev build: org secrets live in {} (set KITE_KEYCHAIN=1 for the Keychain)", dir.join("dev-vault.json").display());
    }
    let engine = Engine::new(store.clone(), executor, workspaces, SINK.get_or_init(|| Arc::new(OrgSink { app: app.clone(), held: std::sync::Mutex::new(Some(Vec::new())) })).clone(), EngineConfig { apps: Some(Arc::new(org_connect::composio::ComposioGateway::default())), managed: Some(Arc::new(org_connect::anthropic::AnthropicManaged::default())), http: Some(Arc::new(org_connect::http::EngineHttp)), tools, assets_dir: Some(dir.join("assets")), vault: Some(org_vault(&dir)), skills_dir: Some(dir.join("skills")), quick: Some(Arc::new(CliQuick::default())), services: Some(Arc::new(SupervisedServices { sup: agent.supervisor.clone(), children: Default::default() })), local_messages: Some(Arc::new(org_connect::imessage::MessagesApp::default())), downloader: Some(Arc::new(org_connect::download::HttpsDownloader)), codegraph_db: Some(dir.join("codegraph.sqlite3")), memory_dir: Some(dir.join("memory")), ..Default::default() });
    // No service survives a restart: settle what was marked running.
    let _ = engine.reconcile_services();
    let _ = HOOK.set(Hook { engine: engine.clone(), agent_store: agent.store.clone() });
    app.manage(OrgState { store, engine: engine.clone(), data_dir: data.clone() });

    tauri::async_runtime::spawn(async move {
        // Routine webhooks: 127.0.0.1 only (KITE_WEBHOOK_PORT, default 4747; any free port if taken).
        let port = std::env::var("KITE_WEBHOOK_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(org_api::webhooks::DEFAULT_PORT);
        match org_api::webhooks::serve(engine.clone(), port).await {
            Ok(addr) => tracing::info!(target: "kite::org", %addr, "webhook listener up"),
            Err(e) => tracing::warn!(target: "kite::org", "webhook listener couldn't start: {e}"),
        }
        match org_api::serve(engine.clone(), socket.clone()).await {
            Ok(_) => tracing::info!(target: "kite::org", socket = %socket.display(), "org api listening"),
            // Runs still start; their tool calls fail closed (denied).
            Err(e) => tracing::error!(target: "kite::org", "org api couldn't start: {e}"),
        }
        engine.spawn();
    });
    Ok(())
}

/// Called by `agent.rs` for every turn update; finished turns that belong to
/// an org run go to the engine. Safe to call repeatedly (the engine ignores
/// chats it doesn't own and runs already finished).
pub fn on_turn(turn: &Turn) {
    if turn.status == TurnStatus::Running {
        return;
    }
    let Some(hook) = HOOK.get() else { return };
    let provider = hook.agent_store.get_chat(&turn.chat_id).map(|c| c.provider).unwrap_or_else(|_| "claude".into());
    let Some(outcome) = outcome_from_turn(turn, &provider) else { return };
    let engine = hook.engine.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = engine.turn_finished(outcome).await {
            tracing::warn!(target: "kite::org", "couldn't record a finished turn: {e}");
        }
    });
}

// ─── Orgs ────────────────────────────────────────────────────────────────────

/// Every org (the switcher).
#[tauri::command]
pub fn rust_org_list(s: State<'_, OrgState>) -> R<Vec<Org>> {
    s.store.orgs()
}

/// Create an org.
#[tauri::command]
pub fn rust_org_create(app: AppHandle, s: State<'_, OrgState>, org: NewOrg) -> R<Org> {
    let o = s.store.create_org(&board(), org)?;
    changed(&app, OrgEvent::Org(o.id.clone()));
    Ok(o)
}

/// Change an org's settings.
#[tauri::command]
pub fn rust_org_update(app: AppHandle, s: State<'_, OrgState>, org_id: Id, patch: OrgPatch) -> R<Org> {
    let o = s.store.update_org(&board(), &org_id, patch)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(o)
}

/// Home numbers (counts, spend, budget state, what needs you).
#[tauri::command]
pub fn rust_org_dashboard(s: State<'_, OrgState>, org_id: Id) -> R<Dashboard> {
    s.store.dashboard(&org_id)
}

// ─── Agents ──────────────────────────────────────────────────────────────────

/// The org's agents.
#[tauri::command]
pub fn rust_org_agents(s: State<'_, OrgState>, org_id: Id) -> R<Vec<Agent>> {
    s.store.agents(&org_id)
}

/// One agent.
#[tauri::command]
pub fn rust_org_agent(s: State<'_, OrgState>, agent_id: Id) -> R<Agent> {
    s.store.agent(&agent_id)
}

/// Hire an agent (Board hires start paused).
#[tauri::command]
pub fn rust_org_hire(app: AppHandle, s: State<'_, OrgState>, agent: NewAgent) -> R<Hired> {
    let org_id = agent.org_id.clone();
    let h = s.store.hire_agent(&board(), agent)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(h)
}

/// Change an agent's setup (saved as a revision).
#[tauri::command]
pub fn rust_org_update_agent(app: AppHandle, s: State<'_, OrgState>, agent_id: Id, patch: AgentPatch) -> R<Agent> {
    let a = s.store.update_agent(&board(), &agent_id, patch)?;
    changed(&app, OrgEvent::Agent(agent_id));
    Ok(a)
}

/// Pause an agent; a running turn is stopped.
#[tauri::command]
pub async fn rust_org_pause_agent(s: State<'_, OrgState>, agent_id: Id, reason: Option<String>) -> R<Agent> {
    s.engine.pause_agent(&board(), &agent_id, reason.as_deref()).await
}

/// Resume a paused or errored agent.
#[tauri::command]
pub fn rust_org_resume_agent(s: State<'_, OrgState>, agent_id: Id) -> R<Agent> {
    s.engine.resume_agent(&board(), &agent_id)
}

/// Terminate an agent (irreversible).
#[tauri::command]
pub async fn rust_org_terminate_agent(s: State<'_, OrgState>, agent_id: Id) -> R<Agent> {
    s.engine.terminate_agent(&board(), &agent_id).await
}

/// The kill switch: pause every agent in the org. Returns how many.
#[tauri::command]
pub async fn rust_org_pause_all(s: State<'_, OrgState>, org_id: Id) -> R<usize> {
    s.engine.pause_all(&board(), &org_id).await
}

/// The reporting tree.
#[tauri::command]
pub fn rust_org_chart(s: State<'_, OrgState>, org_id: Id) -> R<Vec<TreeNode>> {
    s.store.org_chart(&org_id)
}

/// "Finish setup" checklist.
#[tauri::command]
pub fn rust_org_agent_setup(s: State<'_, OrgState>, agent_id: Id) -> R<Vec<SetupItem>> {
    s.store.agent_setup(&agent_id)
}

/// An agent's setup history.
#[tauri::command]
pub fn rust_org_agent_revisions(s: State<'_, OrgState>, agent_id: Id) -> R<Vec<AgentRevision>> {
    s.store.agent_revisions(&agent_id)
}

/// Restore an earlier setup (saved as a new revision).
#[tauri::command]
pub fn rust_org_restore_revision(app: AppHandle, s: State<'_, OrgState>, revision_id: Id) -> R<Agent> {
    let a = s.store.restore_agent_revision(&board(), &revision_id)?;
    changed(&app, OrgEvent::Agent(a.id.clone()));
    Ok(a)
}

/// An agent's "always allow" rules.
#[tauri::command]
pub fn rust_org_policy_rules(s: State<'_, OrgState>, agent_id: Id) -> R<Vec<PolicyRule>> {
    s.store.policy_rules(&agent_id)
}

/// Delete an "always allow" rule.
#[tauri::command]
pub fn rust_org_remove_policy_rule(app: AppHandle, s: State<'_, OrgState>, rule_id: Id, agent_id: Id) -> R<()> {
    s.store.remove_policy_rule(&board(), &rule_id)?;
    changed(&app, OrgEvent::Agent(agent_id));
    Ok(())
}

/// "Run now": look for work immediately.
#[tauri::command]
pub fn rust_org_run_now(s: State<'_, OrgState>) {
    s.engine.poke();
}

// ─── Goals and projects ──────────────────────────────────────────────────────

/// The org's goals.
#[tauri::command]
pub fn rust_org_goals(s: State<'_, OrgState>, org_id: Id) -> R<Vec<Goal>> {
    s.store.goals(&org_id)
}

/// Create a goal.
#[tauri::command]
pub fn rust_org_create_goal(app: AppHandle, s: State<'_, OrgState>, goal: NewGoal) -> R<Goal> {
    let g = s.store.create_goal(&board(), goal)?;
    changed(&app, OrgEvent::Org(g.org_id.clone()));
    Ok(g)
}

/// Change a goal.
#[tauri::command]
pub fn rust_org_update_goal(app: AppHandle, s: State<'_, OrgState>, goal_id: Id, patch: GoalPatch) -> R<Goal> {
    let g = s.store.update_goal(&board(), &goal_id, patch)?;
    changed(&app, OrgEvent::Org(g.org_id.clone()));
    Ok(g)
}

/// A goal and its parents, top first.
#[tauri::command]
pub fn rust_org_goal_ancestry(s: State<'_, OrgState>, goal_id: Id) -> R<Vec<Goal>> {
    s.store.goal_ancestry(&goal_id)
}

/// The org's projects.
#[tauri::command]
pub fn rust_org_projects(s: State<'_, OrgState>, org_id: Id) -> R<Vec<Project>> {
    s.store.projects(&org_id)
}

/// Per-project code-intelligence coverage: mapped, parsed, semantic.
#[tauri::command]
pub async fn rust_org_project_intel(
    s: State<'_, OrgState>,
    org_id: Id,
) -> R<Vec<org_engine::map::ProjectIntel>> {
    let engine = s.engine.clone();
    let worker = engine.clone();
    let org = org_id.clone();
    let rows = tauri::async_runtime::spawn_blocking(move || worker.project_intel(&org))
        .await
        .map_err(|e| org_core::OrgError::storage(e.to_string()))??;
    // Vectors are filled beside the screen, so this read always returns fast.
    // If a project was recreated after its Map rows were cleaned, rebuild the Map
    // in the background instead of leaving "not scanned yet" forever.
    let missing_map = rows
        .iter()
        .any(|row| row.enabled && row.repos_indexed > 0 && row.repos_mapped == 0);
    if missing_map && !engine.codegraph_progress(&org_id).active {
        let worker = engine.clone();
        let org = org_id.clone();
        tauri::async_runtime::spawn(async move {
            let _ = worker
                .scan_map(&org_core::Actor::Board("board".into()), &org)
                .await;
        });
    } else if rows
        .iter()
        .any(|row| row.enabled && row.semantic_pct < 100)
    {
        let worker = engine.clone();
        let org = org_id.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let _ = worker.backfill_semantics(&org);
        });
    }
    Ok(rows)
}

/// Live hybrid semantic search for the Code page.
#[tauri::command]
pub async fn rust_org_codegraph_search(
    s: State<'_, OrgState>,
    org_id: Id,
    query: String,
    repo: Option<String>,
    limit: Option<usize>,
) -> R<Vec<serde_json::Value>> {
    let engine = s.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.semantic_search(&org_id, &query, repo.as_deref(), limit.unwrap_or(20))
    })
    .await
    .map_err(|e| org_core::OrgError::storage(e.to_string()))?
}

/// Delete a project and its project-only work, Map rows and code graph.
#[tauri::command]
pub async fn rust_org_delete_project(
    s: State<'_, OrgState>,
    org_id: Id,
    project_id: Id,
) -> R<usize> {
    let engine = s.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.delete_project(&board(), &org_id, &project_id)
    })
    .await
    .map_err(|e| org_core::OrgError::storage(e.to_string()))?
}

/// Live scan progress for the Code page's loader.
#[tauri::command]
pub fn rust_org_codegraph_progress(
    s: State<'_, OrgState>,
    org_id: Id,
) -> R<org_engine::codegraph::ScanProgress> {
    Ok(s.engine.codegraph_progress(&org_id))
}

/// First-launch ONNX runtime/model download progress for the top bar.
#[tauri::command]
pub fn rust_org_codegraph_download(s: State<'_, OrgState>) -> R<org_engine::codegraph::DownloadProgress> {
    Ok(s.engine.codegraph_download())
}

/// CPU/memory use of Kite's local runtime (indexing + embeddings).
#[tauri::command]
pub async fn rust_org_runtime_usage(
    s: State<'_, OrgState>,
) -> R<org_engine::usage::RuntimeUsage> {
    let engine = s.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.runtime_usage())
        .await
        .map_err(|e| org_core::OrgError::storage(e.to_string()))
}

/// A bounded codebase graph for the Code page.
#[tauri::command]
pub async fn rust_org_codegraph_graph(    s: State<'_, OrgState>,
    org_id: Id,
    repo: Option<String>,
    mode: String,
    focus: Option<String>,
    limit: Option<usize>,
) -> R<org_engine::codegraph::GraphView> {
    let engine = s.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.codegraph_graph(
            &org_id,
            repo.as_deref(),
            &mode,
            focus.as_deref(),
            limit.unwrap_or(60),
        )
    })
    .await
    .map_err(|e| org_core::OrgError::storage(e.to_string()))?
}

/// Create a project.
#[tauri::command]
pub fn rust_org_create_project(app: AppHandle, s: State<'_, OrgState>, project: NewProject) -> R<Project> {
    let p = s.store.create_project(&board(), project)?;
    changed(&app, OrgEvent::Org(p.org_id.clone()));
    // CG8: a new project's folder is indexed and drawn as soon as it's added.
    if p.repo_path.is_some() {
        let engine = s.engine.clone();
        let org_id = p.org_id.clone();
        let actor = board();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = engine.scan_map(&actor, &org_id).await {
                tracing::warn!(target: "kite::org", "couldn't scan the new project: {error}");
            }
        });
    }
    Ok(p)
}

/// Change a project.
#[tauri::command]
pub fn rust_org_update_project(app: AppHandle, s: State<'_, OrgState>, project_id: Id, patch: ProjectPatch) -> R<Project> {
    let p = s.store.update_project(&board(), &project_id, patch)?;
    s.engine.invalidate_repos(&p.org_id);
    changed(&app, OrgEvent::Org(p.org_id.clone()));
    Ok(p)
}

/// Archive or restore a project.
#[tauri::command]
pub fn rust_org_set_project_archived(app: AppHandle, s: State<'_, OrgState>, project_id: Id, archived: bool) -> R<Project> {
    let p = s.store.set_project_archived(&board(), &project_id, archived)?;
    s.engine.invalidate_repos(&p.org_id);
    changed(&app, OrgEvent::Org(p.org_id.clone()));
    Ok(p)
}

// ─── Tasks ───────────────────────────────────────────────────────────────────

/// A page of tasks (filters, keyset paging).
#[tauri::command]
pub fn rust_org_tasks(s: State<'_, OrgState>, query: TaskQuery) -> R<TaskPage> {
    s.store.tasks(&query)
}

/// One task.
#[tauri::command]
pub fn rust_org_task(s: State<'_, OrgState>, task_id: Id) -> R<Task> {
    s.store.task(&task_id)
}

/// Create a task (replays a repeated idempotency key).
#[tauri::command]
pub fn rust_org_create_task(app: AppHandle, s: State<'_, OrgState>, task: NewTask) -> R<CreatedTask> {
    let c = s.store.create_task(&board(), task)?;
    changed(&app, OrgEvent::Task(c.task.id.clone()));
    s.engine.poke();
    Ok(c)
}

/// Change a task's fields.
#[tauri::command]
pub fn rust_org_update_task(app: AppHandle, s: State<'_, OrgState>, task_id: Id, patch: TaskPatch) -> R<CreatedTask> {
    let c = s.store.update_task(&board(), &task_id, patch)?;
    changed(&app, OrgEvent::Task(task_id));
    s.engine.poke();
    Ok(c)
}

/// Move a task through its status machine (`expected_version` guards stale views).
#[tauri::command]
pub fn rust_org_transition_task(app: AppHandle, s: State<'_, OrgState>, task_id: Id, to: TaskStatus, expected_version: Option<i64>) -> R<Task> {
    let t = s.store.transition_task(&board(), &task_id, to, expected_version)?;
    changed(&app, OrgEvent::Task(task_id));
    s.engine.poke();
    Ok(t)
}

/// A task's thread, oldest first.
#[tauri::command]
pub fn rust_org_comments(s: State<'_, OrgState>, task_id: Id) -> R<Vec<Comment>> {
    s.store.comments(&task_id)
}

/// Post on a task's thread now (the composer uses `rust_org_send_message`, which queues while a run is live).
#[tauri::command]
pub fn rust_org_add_comment(app: AppHandle, s: State<'_, OrgState>, task_id: Id, body: String) -> R<Comment> {
    let c = s.store.add_comment(&board(), &task_id, &body, None)?;
    changed(&app, OrgEvent::Task(task_id));
    Ok(c)
}

/// Delete a comment the Board wrote. Authors only; the Ledger keeps the deletion.
#[tauri::command]
pub fn rust_org_delete_comment(app: AppHandle, s: State<'_, OrgState>, comment_id: Id) -> R<()> {
    let c = s.store.delete_comment(&board(), &comment_id)?;
    changed(&app, OrgEvent::Task(c.task_id));
    Ok(())
}

/// Make a task wait for another.
#[tauri::command]
pub fn rust_org_add_blocker(app: AppHandle, s: State<'_, OrgState>, task_id: Id, blocked_by: Id) -> R<()> {
    s.store.add_blocker(&board(), &task_id, &blocked_by)?;
    changed(&app, OrgEvent::Task(task_id));
    Ok(())
}

/// Remove a dependency.
#[tauri::command]
pub fn rust_org_remove_blocker(app: AppHandle, s: State<'_, OrgState>, task_id: Id, blocked_by: Id) -> R<()> {
    s.store.remove_blocker(&board(), &task_id, &blocked_by)?;
    changed(&app, OrgEvent::Task(task_id));
    s.engine.poke();
    Ok(())
}

/// Unfinished tasks this one waits for.
#[tauri::command]
pub fn rust_org_open_blockers(s: State<'_, OrgState>, task_id: Id) -> R<Vec<Task>> {
    s.store.open_blockers(&task_id)
}

/// Result card: the task, its diff stat and workspace.
#[tauri::command]
pub fn rust_org_result(s: State<'_, OrgState>, task_id: Id) -> R<ResultSummary> {
    s.engine.result_summary(&task_id)
}

/// Accept a result: merge the worktree and mark the task done.
#[tauri::command]
pub fn rust_org_accept(s: State<'_, OrgState>, task_id: Id) -> R<Task> {
    s.engine.accept_result(&board(), &task_id)
}

/// Send a result back with a note; the agent continues in the same chat.
#[tauri::command]
pub fn rust_org_send_back(s: State<'_, OrgState>, task_id: Id, note: String) -> R<Task> {
    s.engine.send_back(&board(), &task_id, &note)
}

/// Throw a result away and cancel the task.
#[tauri::command]
pub fn rust_org_discard(s: State<'_, OrgState>, task_id: Id) -> R<Task> {
    s.engine.discard_result(&board(), &task_id)
}

// ─── Approvals (Inbox) ───────────────────────────────────────────────────────

/// Approvals (only open ones with `open_only`).
#[tauri::command]
pub fn rust_org_approvals(s: State<'_, OrgState>, org_id: Id, open_only: bool) -> R<Vec<Approval>> {
    s.store.approvals(&org_id, open_only)
}

/// `decision`: `approve` | `reject`. `alwaysAllow` saves a policy rule
/// (tool-call approvals only).
#[tauri::command]
pub fn rust_org_decide(s: State<'_, OrgState>, approval_id: Id, decision: String, note: Option<String>, always_allow: Option<bool>) -> R<Decided> {
    let decision = match decision.as_str() {
        "approve" => Decision::Approve,
        "reject" => Decision::Reject,
        other => return Err(OrgError::invalid(format!("Unknown decision `{other}`"))),
    };
    s.engine.decide_approval(&board(), &approval_id, decision, note.as_deref(), always_allow.unwrap_or(false))
}

/// Ask the requester to revise an approval.
#[tauri::command]
pub fn rust_org_request_revision(app: AppHandle, s: State<'_, OrgState>, approval_id: Id, note: Option<String>) -> R<Approval> {
    let a = s.store.request_revision(&board(), &approval_id, note.as_deref())?;
    changed(&app, OrgEvent::Org(a.org_id.clone()));
    Ok(a)
}

/// The discussion on an approval, oldest first.
#[tauri::command]
pub fn rust_org_approval_comments(s: State<'_, OrgState>, approval_id: Id) -> R<Vec<ApprovalComment>> {
    s.store.approval_comments(&approval_id)
}

/// Add to an approval's discussion.
#[tauri::command]
pub fn rust_org_comment_approval(app: AppHandle, s: State<'_, OrgState>, approval_id: Id, body: String) -> R<ApprovalComment> {
    let c = s.store.comment_on_approval(&board(), &approval_id, &body)?;
    changed(&app, OrgEvent::Org(c.approval_id.clone()));
    Ok(c)
}

/// Put a revised approval back in the queue.
#[tauri::command]
pub fn rust_org_resubmit_approval(app: AppHandle, s: State<'_, OrgState>, approval_id: Id) -> R<Approval> {
    let a = s.store.resubmit_approval(&board(), &approval_id, None)?;
    changed(&app, OrgEvent::Org(a.org_id.clone()));
    Ok(a)
}

// ─── Budgets and spend ───────────────────────────────────────────────────────

/// Set a monthly budget on the org, an agent or a project.
#[tauri::command]
pub fn rust_org_set_budget(app: AppHandle, s: State<'_, OrgState>, org_id: Id, scope: BudgetScope, scope_id: Id, input: BudgetInput) -> R<BudgetPolicy> {
    let p = s.store.set_budget(&board(), &org_id, scope, &scope_id, input)?;
    changed(&app, OrgEvent::Org(org_id));
    s.engine.poke();
    Ok(p)
}

/// Budgets with this month's spend.
#[tauri::command]
pub fn rust_org_budgets(s: State<'_, OrgState>, org_id: Id) -> R<Vec<BudgetLine>> {
    s.store.budget_overview(&org_id)
}

/// Budget incidents (only unresolved ones with `open_only`).
#[tauri::command]
pub fn rust_org_incidents(s: State<'_, OrgState>, org_id: Id, open_only: bool) -> R<Vec<BudgetIncident>> {
    s.store.budget_incidents(&org_id, open_only)
}

/// Resolve an incident, optionally raising the limit; agents it paused resume.
#[tauri::command]
pub fn rust_org_resolve_incident(app: AppHandle, s: State<'_, OrgState>, incident_id: Id, raise_to: Option<Money>) -> R<BudgetIncident> {
    let i = s.store.resolve_budget_incident(&board(), &incident_id, raise_to)?;
    changed(&app, OrgEvent::Org(i.org_id.clone()));
    s.engine.poke();
    Ok(i)
}

/// A company's paid accounts/seats.
#[tauri::command]
pub fn rust_org_subscriptions(s: State<'_, OrgState>, org_id: Id) -> R<Vec<Subscription>> {
    s.store.subscriptions(&org_id)
}

/// Add or edit a paid account/seat (Board only).
#[tauri::command]
pub fn rust_org_save_subscription(s: State<'_, OrgState>, subscription: NewSubscription) -> R<Subscription> {
    s.store.save_subscription(&board(), &subscription)
}

/// End, exclude or reactivate a subscription (Board only).
#[tauri::command]
pub fn rust_org_set_subscription_status(s: State<'_, OrgState>, id: Id, status: SubscriptionStatus) -> R<Subscription> {
    s.store.set_subscription_status(&board(), &id, status)
}

/// Mark a subscription as a duplicate of another, or clear the link (Board only).
#[tauri::command]
pub fn rust_org_link_subscription(s: State<'_, OrgState>, id: Id, linked_to: Option<Id>) -> R<Subscription> {
    s.store.link_subscription(&board(), &id, linked_to.as_deref())
}

/// Every installed plugin.
#[tauri::command]
pub fn rust_org_plugins(s: State<'_, OrgState>) -> R<Vec<Plugin>> {
    s.store.plugins()
}

/// Install a local plugin folder (reads and validates `plugin.json`).
#[tauri::command]
pub fn rust_org_install_plugin(s: State<'_, OrgState>, path: String) -> R<Plugin> {
    s.engine.install_plugin(&board(), std::path::Path::new(&path))
}

/// Enable or disable a plugin.
#[tauri::command]
pub fn rust_org_set_plugin_enabled(s: State<'_, OrgState>, id: Id, enabled: bool) -> R<Plugin> {
    s.store.set_plugin_enabled(&board(), &id, enabled)
}

/// Remove a plugin and its configuration.
#[tauri::command]
pub fn rust_org_remove_plugin(s: State<'_, OrgState>, id: Id) -> R<()> {
    s.store.remove_plugin(&board(), &id)
}

/// A company's configuration for a plugin.
#[tauri::command]
pub fn rust_org_plugin_config(s: State<'_, OrgState>, plugin_id: Id, org_id: Id) -> R<serde_json::Value> {
    s.store.plugin_config(&plugin_id, &org_id)
}

/// Validate and save a company's configuration for a plugin.
#[tauri::command]
pub fn rust_org_set_plugin_config(s: State<'_, OrgState>, plugin_id: Id, org_id: Id, config: serde_json::Value) -> R<()> {
    s.engine.set_plugin_config(&board(), &plugin_id, &org_id, &config)
}

/// A contributed page's text.
#[tauri::command]
pub fn rust_org_plugin_page(s: State<'_, OrgState>, plugin_id: Id, key: String) -> R<PluginPageView> {
    s.engine.plugin_page(&plugin_id, &key)
}

/// A company's Anthropic Managed Agents profiles.
#[tauri::command]
pub fn rust_org_managed_agent_profiles(s: State<'_, OrgState>, org_id: Id) -> R<Vec<ManagedAgentProfile>> {
    s.store.managed_agent_profiles(&org_id)
}

/// Probe, create or adopt a Managed Agent profile.
#[tauri::command]
pub async fn rust_org_setup_managed_agent(s: State<'_, OrgState>, input: ManagedAgentSetup) -> R<ManagedAgentProfile> {
    s.engine.setup_managed_agent(&board(), &input).await
}

/// `dimension`: `agent` | `project` | `task` | `model` | `goal` | `code` (billing code) | `billing`.
#[tauri::command]
pub fn rust_org_spend_by(s: State<'_, OrgState>, org_id: Id, dimension: String) -> R<Vec<SpendRow>> {
    s.store.spend_by(&org_id, &dimension)
}

// ─── Ledger and runs ─────────────────────────────────────────────────────────

/// A page of the Ledger.
#[tauri::command]
pub fn rust_org_ledger(s: State<'_, OrgState>, query: LedgerQuery) -> R<LedgerPage> {
    s.store.ledger(&query)
}

/// The Ledger as CSV (formula-safe).
#[tauri::command]
pub fn rust_org_ledger_csv(s: State<'_, OrgState>, query: LedgerQuery) -> R<String> {
    s.store.ledger_csv(&query)
}

/// Runs matching the query.
#[tauri::command]
pub fn rust_org_runs(s: State<'_, OrgState>, query: RunQuery) -> R<Vec<Run>> {
    s.store.runs(&query)
}

/// Audit → Commentary (agents' suggestions and complaints).
#[tauri::command]
pub fn rust_org_commentary(s: State<'_, OrgState>, query: CommentaryQuery) -> R<Vec<Commentary>> {
    s.store.commentary(&query)
}

/// Audit → Timeline. `utcOffsetMinutes` is the viewer's zone (east positive).
/// One Markdown Diligence Pack for an org: architecture, flows, vendors, findings, agents,
/// approvals and the latest audit trail. Reads only; no model is called.
#[tauri::command]
pub fn rust_org_diligence_pack(s: State<'_, OrgState>, org_id: Id, ledger_limit: Option<u32>) -> R<org_engine::diligence::DiligencePack> {
    org_engine::diligence::build(&s.store, &org_id, ledger_limit.unwrap_or(200))
}

#[tauri::command]
pub fn rust_org_timeline(s: State<'_, OrgState>, org_id: Id, days: u32, utc_offset_minutes: i32) -> R<Vec<TimelineDay>> {
    s.store.timeline(&org_id, days, utc_offset_minutes)
}

/// Recoveries: all open ones, or only those the Board owns (Inbox).
#[tauri::command]
pub fn rust_org_recoveries(s: State<'_, OrgState>, org_id: Id, board_only: bool) -> R<Vec<RecoveryAction>> {
    s.store.recovery_actions(&org_id, board_only)
}

/// The task's open recovery, if any.
#[tauri::command]
pub fn rust_org_task_recovery(s: State<'_, OrgState>, task_id: Id) -> R<Option<RecoveryAction>> {
    s.store.open_recovery(&task_id)
}

/// Retry now with a fresh attempt budget. `checked`: the Board looked at an
/// uncertain tool call's effects.
#[tauri::command]
pub fn rust_org_retry_recovery(app: AppHandle, s: State<'_, OrgState>, action_id: Id, checked: bool) -> R<RecoveryAction> {
    let a = s.store.retry_recovery(&board(), &action_id, checked)?;
    changed(&app, OrgEvent::Task(a.task_id.clone()));
    s.engine.poke();
    Ok(a)
}

/// Close a recovery without retrying.
#[tauri::command]
pub fn rust_org_resolve_recovery(app: AppHandle, s: State<'_, OrgState>, action_id: Id, note: Option<String>) -> R<RecoveryAction> {
    let a = s.store.resolve_recovery(&board(), &action_id, note.as_deref())?;
    changed(&app, OrgEvent::Task(a.task_id.clone()));
    Ok(a)
}

/// Recreate/repair a task's worktree and resolve its workspace recovery.
#[tauri::command]
pub fn rust_org_repair_workspace(app: AppHandle, s: State<'_, OrgState>, task_id: Id) -> R<Task> {
    let t = s.engine.repair_workspace(&board(), &task_id)?;
    changed(&app, OrgEvent::Task(task_id));
    Ok(t)
}

/// Inbox → Questions: open requests (dismissed ones only when asked for).
#[tauri::command]
pub fn rust_org_interactions(s: State<'_, OrgState>, org_id: Id, include_dismissed: bool) -> R<Vec<Interaction>> {
    s.store.open_interactions(&board(), &org_id, include_dismissed)
}

/// Every request on a task, oldest first (the thread shows settled ones too).
#[tauri::command]
pub fn rust_org_task_interactions(s: State<'_, OrgState>, task_id: Id) -> R<Vec<Interaction>> {
    s.store.task_interactions(&board(), &task_id)
}

/// Answer, accept or decline: `{action: "answer", answers}` | `{action: "accept", selected}` |
/// `{action: "reject", reason}`. Settles once; a repeat of the same answer replays.
#[tauri::command]
pub fn rust_org_resolve_interaction(s: State<'_, OrgState>, interaction_id: Id, response: Response) -> R<ResolvedInteraction> {
    // Same identity as board().
    s.engine.resolve_interaction(Resolver::Board("board"), &interaction_id, &response)
}

/// Dismiss (hide from the Inbox, not an answer) or reopen.
#[tauri::command]
pub fn rust_org_set_interaction_dismissed(s: State<'_, OrgState>, interaction_id: Id, dismissed: bool) -> R<Interaction> {
    s.engine.set_interaction_dismissed(&board(), &interaction_id, dismissed)
}

/// Task composer: queued behind a live run, or a comment now when nothing runs.
#[tauri::command]
pub fn rust_org_send_message(s: State<'_, OrgState>, task_id: Id, body: String) -> R<Sent> {
    s.engine.send_message(&board(), &task_id, &body)
}

/// Waiting follow-ups, why they wait, and whether steer / interrupt are available.
#[tauri::command]
pub fn rust_org_task_queue(s: State<'_, OrgState>, task_id: Id) -> R<TaskQueue> {
    s.engine.task_queue(&task_id)
}

/// Edit a queued message.
#[tauri::command]
pub fn rust_org_edit_message(s: State<'_, OrgState>, message_id: Id, body: String, expected_revision: Option<i64>) -> R<QueuedMessage> {
    s.engine.edit_message(&board(), &message_id, &body, expected_revision)
}

/// Discard a queued message.
#[tauri::command]
pub fn rust_org_discard_message(s: State<'_, OrgState>, message_id: Id, expected_revision: Option<i64>) -> R<QueuedMessage> {
    s.engine.discard_message(&board(), &message_id, expected_revision)
}

/// `ids` = every still-queued message, in the new order.
#[tauri::command]
pub fn rust_org_reorder_messages(s: State<'_, OrgState>, task_id: Id, ids: Vec<Id>) -> R<Vec<QueuedMessage>> {
    s.engine.reorder_messages(&board(), &task_id, &ids)
}

/// Send a queued message into the live turn (when the agent's CLI supports it).
#[tauri::command]
pub async fn rust_org_steer_message(s: State<'_, OrgState>, message_id: Id, expected_revision: Option<i64>) -> R<QueuedMessage> {
    s.engine.steer_message(&board(), &message_id, expected_revision).await
}

/// Stop the task's live turn (not a pause); the queue goes out with the next run.
#[tauri::command]
pub async fn rust_org_interrupt_task(s: State<'_, OrgState>, task_id: Id) -> R<()> {
    s.engine.interrupt_task(&board(), &task_id).await
}

/// What pausing or resuming a task's tree would do (tasks, skips, runs stopped, warnings).
#[tauri::command]
pub fn rust_org_tree_preview(s: State<'_, OrgState>, task_id: Id, mode: org_core::tree_control::TreeMode) -> R<org_core::tree_control::TreePreview> {
    s.engine.tree_preview(&task_id, mode)
}

/// Pause a task and its whole subtree (a hold; statuses don't change). Stops runs in flight; returns how many.
#[tauri::command]
pub async fn rust_org_pause_tree(s: State<'_, OrgState>, task_id: Id) -> R<usize> {
    s.engine.pause_tree(&board(), &task_id).await
}

/// Cancel every unfinished task in a tree (snapshot kept, runs stopped); returns tasks cancelled.
#[tauri::command]
pub async fn rust_org_cancel_tree(s: State<'_, OrgState>, task_id: Id) -> R<usize> {
    s.engine.cancel_tree(&board(), &task_id).await
}

/// Restore the latest tree cancel from its snapshot (changed tasks are skipped); returns tasks restored.
#[tauri::command]
pub fn rust_org_restore_tree(s: State<'_, OrgState>, task_id: Id) -> R<usize> {
    s.engine.restore_tree(&board(), &task_id)
}

/// Resume a paused tree from the task the pause was put on; returns holds released.
#[tauri::command]
pub fn rust_org_resume_tree(s: State<'_, OrgState>, task_id: Id) -> R<usize> {
    s.engine.resume_tree(&board(), &task_id)
}

/// Fill in this company's unpriced costs from what each run's chat reported later (no rerun). Returns (checked, recovered).
#[tauri::command]
pub fn rust_org_recover_costs(s: State<'_, OrgState>, org_id: Id) -> R<(usize, usize)> {
    s.engine.recover_costs(&board(), &org_id)
}

/// Chat channel providers for the setup form (label, target hint, default actions).
#[tauri::command]
pub fn rust_org_channel_providers() -> Vec<org_core::channels::ProviderInfo> {
    org_core::channels::providers()
}

/// The company's chat channels, newest first.
#[tauri::command]
pub fn rust_org_channels(s: State<'_, OrgState>, org_id: Id) -> R<Vec<org_store::channels::Channel>> {
    s.store.channels(&org_id)
}

/// Add a chat channel (Slack channel, Gmail search, Telegram chat or GitHub issue) for an agent.
#[tauri::command]
pub fn rust_org_create_channel(s: State<'_, OrgState>, new: org_store::channels::NewChannel) -> R<org_store::channels::Channel> {
    s.store.create_channel(&board(), new)
}

/// Rename a channel, change its agent or actions, or turn it on or off.
#[tauri::command]
pub fn rust_org_update_channel(s: State<'_, OrgState>, channel_id: Id, patch: org_store::channels::ChannelPatch) -> R<org_store::channels::Channel> {
    s.store.update_channel(&board(), &channel_id, patch)
}

/// Remove a channel and its message log (its conversations stay).
#[tauri::command]
pub fn rust_org_delete_channel(s: State<'_, OrgState>, channel_id: Id) -> R<()> {
    s.store.delete_channel(&board(), &channel_id)
}

/// A channel's senders: waiting for you first, then allowed, then blocked.
#[tauri::command]
pub fn rust_org_channel_senders(s: State<'_, OrgState>, channel_id: Id) -> R<Vec<org_store::channels::ChannelIdentity>> {
    s.store.channel_identities(&channel_id)
}

/// Allow, block or reset a sender; allowing delivers what they sent while held. Returns messages delivered.
#[tauri::command]
pub fn rust_org_set_channel_sender(s: State<'_, OrgState>, channel_id: Id, sender_id: String, status: org_core::channels::IdentityStatus) -> R<usize> {
    s.engine.set_channel_sender(&board(), &channel_id, &sender_id, status)
}

/// A channel's latest messages in and out, with delivery state.
#[tauri::command]
pub fn rust_org_channel_activity(s: State<'_, OrgState>, channel_id: Id) -> R<Vec<org_store::channels::ChannelMessage>> {
    s.store.channel_activity(&channel_id, 100)
}

/// Poll a channel now (read new messages, send queued replies).
#[tauri::command]
pub async fn rust_org_poll_channel(s: State<'_, OrgState>, channel_id: Id) -> R<org_engine::channels::PollReport> {
    s.engine.poll_channel(&channel_id).await
}

/// Retry a failed reply now.
#[tauri::command]
pub async fn rust_org_retry_channel_reply(s: State<'_, OrgState>, channel_id: Id, message_id: Id) -> R<()> {
    s.engine.retry_channel_reply(&board(), &channel_id, &message_id).await
}

/// Change a company's name, description, repository or hiring rule (Board only).
#[tauri::command]
pub fn rust_org_update_org(s: State<'_, OrgState>, org_id: Id, patch: org_store::orgs::OrgPatch) -> R<org_core::Org> {
    s.engine.update_org(&board(), &org_id, patch)
}

/// Archive (`true`) or restore a company; data is kept, runs in flight stop and nothing new starts while archived.
#[tauri::command]
pub async fn rust_org_set_org_archived(s: State<'_, OrgState>, org_id: Id, archived: bool) -> R<org_core::Org> {
    s.engine.set_org_archived(&board(), &org_id, archived).await
}

/// This Mac plus a company's saved execution environments, with capabilities.
#[tauri::command]
pub fn rust_org_environments(s: State<'_, OrgState>, org_id: Id) -> R<Vec<org_engine::runtime_ops::EnvironmentView>> {
    s.engine.environment_views(&org_id)
}

/// Save an SSH environment (new when `id` is null).
#[tauri::command]
pub fn rust_org_save_environment(s: State<'_, OrgState>, org_id: Id, id: Option<Id>, name: String, kind: org_core::environments::EnvKind, target: org_core::environments::SshTarget) -> R<org_store::environments::Environment> {
    s.engine.save_environment(&board(), &org_id, id.as_ref(), &name, kind, &target)
}

/// Delete an environment; what was assigned to it goes back to this Mac.
#[tauri::command]
pub fn rust_org_delete_environment(s: State<'_, OrgState>, id: Id) -> R<()> {
    s.store.delete_environment(&board(), &id)
}

/// Probe an environment (`id: null` = this Mac): reachability, OS, git, agent CLI.
#[tauri::command]
pub async fn rust_org_probe_environment(s: State<'_, OrgState>, id: Option<Id>) -> R<org_core::environments::ProbeResult> {
    s.engine.probe_environment(id.as_ref()).await
}

/// Assign an agent or project to an environment, or back to this Mac (`environmentId: null`).
#[tauri::command]
pub fn rust_org_assign_environment(s: State<'_, OrgState>, target: org_store::environments::BindTarget, target_id: Id, environment_id: Option<Id>) -> R<()> {
    s.engine.assign_environment(&board(), target, &target_id, environment_id.as_ref())
}

/// The environment assigned to an agent or project, if any.
#[tauri::command]
pub fn rust_org_assigned_environment(s: State<'_, OrgState>, target: org_store::environments::BindTarget, target_id: Id) -> R<Option<org_store::environments::Environment>> {
    s.store.bound_environment(target, &target_id)
}

/// A company's observability destination.
#[tauri::command]
pub fn rust_org_observability(s: State<'_, OrgState>, org_id: Id) -> R<org_core::observability::ObservabilitySettings> {
    s.store.observability(&org_id)
}

/// Save the observability destination.
#[tauri::command]
pub fn rust_org_set_observability(s: State<'_, OrgState>, org_id: Id, settings: org_core::observability::ObservabilitySettings) -> R<org_core::observability::ObservabilitySettings> {
    s.engine.set_observability(&board(), &org_id, &settings)
}

/// Send one test event to the observability destination; returns the HTTP status.
#[tauri::command]
pub async fn rust_org_test_observability(s: State<'_, OrgState>, org_id: Id) -> R<u16> {
    s.engine.test_observability(&org_id).await
}

/// The prompt-injection guard's settings.
#[tauri::command]
pub fn rust_org_guard_settings(s: State<'_, OrgState>, org_id: Id) -> R<org_core::injection::GuardSettings> {
    s.store.guard_settings(&org_id)
}

/// Save the guard's settings.
#[tauri::command]
pub fn rust_org_set_guard_settings(s: State<'_, OrgState>, org_id: Id, settings: org_core::injection::GuardSettings) -> R<org_core::injection::GuardSettings> {
    s.engine.set_guard_settings(&board(), &org_id, &settings)
}

/// The company's OS sandbox switch for agent runs (off when never set).
#[tauri::command]
pub fn rust_org_sandbox_settings(s: State<'_, OrgState>, org_id: Id) -> R<org_core::sandbox::SandboxSettings> {
    s.store.sandbox_settings(&org_id)
}

/// Turn the OS sandbox on or off for the company's Claude Code runs (from the next run).
#[tauri::command]
pub fn rust_org_set_sandbox_settings(s: State<'_, OrgState>, org_id: Id, settings: org_core::sandbox::SandboxSettings) -> R<org_core::sandbox::SandboxSettings> {
    s.store.set_sandbox_settings(&board(), &org_id, &settings)
}

/// The company's automation switch (off when never set).
#[tauri::command]
pub fn rust_org_automation(s: State<'_, OrgState>, org_id: Id) -> R<org_core::automation::AutomationSettings> {
    s.store.automation_settings(&org_id)
}

/// Turn full automation on or off: accept finished work without a Board review.
#[tauri::command]
pub fn rust_org_set_automation(s: State<'_, OrgState>, org_id: Id, settings: org_core::automation::AutomationSettings) -> R<org_core::automation::AutomationSettings> {
    s.store.set_automation_settings(&board(), &org_id, &settings)
}

/// Run the guard's fixed samples: label, what matched, whether it should have.
#[tauri::command]
pub fn rust_org_test_guard(s: State<'_, OrgState>) -> Vec<(String, Vec<&'static str>, bool)> {
    s.engine.test_guard()
}

/// The guard's recent detections.
#[tauri::command]
pub fn rust_org_guard_events(s: State<'_, OrgState>, org_id: Id) -> R<Vec<org_store::runtime_settings::GuardEvent>> {
    s.engine.guard_events(&org_id)
}

/// Import `NAME=reference` lines as secrets read from an outside vault.
#[tauri::command]
pub fn rust_org_import_vault_secrets(s: State<'_, OrgState>, org_id: Id, text: String) -> R<Vec<org_store::secrets::Secret>> {
    s.engine.import_vault_secrets(&board(), &org_id, &text)
}

/// Try reading a vault secret now (success and length only, never the value).
#[tauri::command]
pub async fn rust_org_test_vault_secret(s: State<'_, OrgState>, secret_id: Id) -> R<org_engine::runtime_ops::VaultCheck> {
    s.engine.test_vault_secret(&secret_id).await
}

/// A task's workspace services.
#[tauri::command]
pub fn rust_org_task_services(s: State<'_, OrgState>, task_id: Id) -> R<Vec<org_store::services::WorkspaceService>> {
    s.store.task_services(&task_id)
}

/// Start a service (e.g. `npm run dev`) in the task's worktree.
#[tauri::command]
pub async fn rust_org_start_service(s: State<'_, OrgState>, task_id: Id, name: String, command: String) -> R<org_store::services::WorkspaceService> {
    s.engine.start_service(&board(), &task_id, &name, &command).await
}

/// Stop a running service.
#[tauri::command]
pub async fn rust_org_stop_service(s: State<'_, OrgState>, id: Id) -> R<org_store::services::WorkspaceService> {
    s.engine.stop_service(&board(), &id).await
}

/// A service's newest output lines.
#[tauri::command]
pub fn rust_org_service_logs(s: State<'_, OrgState>, id: Id) -> R<Vec<String>> {
    s.engine.service_logs(&id)
}

/// Each agent harness on this Mac: installed, version, verified, install and sign-in hints.
#[tauri::command]
pub async fn rust_org_runtime_setup(s: State<'_, OrgState>) -> R<Vec<org_engine::runtime_ops::RuntimeStatus>> {
    let engine = s.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.runtime_setup()).await.map_err(|e| OrgError::storage(e.to_string()))
}

/// A company's tool access profiles.
#[tauri::command]
pub fn rust_org_tool_profiles(s: State<'_, OrgState>, org_id: Id) -> R<Vec<org_store::gateways::ToolProfile>> {
    s.store.tool_profiles(&org_id)
}

/// Create (`id: null`) or replace a profile's name and app actions.
#[tauri::command]
pub fn rust_org_save_tool_profile(s: State<'_, OrgState>, org_id: Id, id: Option<Id>, name: String, actions: Vec<String>) -> R<org_store::gateways::ToolProfile> {
    s.engine.save_tool_profile(&board(), &org_id, id.as_ref(), &name, &actions)
}

/// Delete a profile no gateway uses.
#[tauri::command]
pub fn rust_org_delete_tool_profile(s: State<'_, OrgState>, id: Id) -> R<()> {
    s.store.delete_tool_profile(&board(), &id)
}

/// A company's tool gateways.
#[tauri::command]
pub fn rust_org_gateways(s: State<'_, OrgState>, org_id: Id) -> R<Vec<org_store::gateways::Gateway>> {
    s.store.gateways(&org_id)
}

/// Create a gateway on a profile.
#[tauri::command]
pub fn rust_org_create_gateway(s: State<'_, OrgState>, org_id: Id, name: String, profile_id: Id) -> R<org_store::gateways::Gateway> {
    s.engine.create_gateway(&board(), &org_id, &name, &profile_id)
}

/// Turn a gateway on or off.
#[tauri::command]
pub fn rust_org_set_gateway_enabled(s: State<'_, OrgState>, id: Id, enabled: bool) -> R<org_store::gateways::Gateway> {
    s.store.set_gateway_enabled(&board(), &id, enabled)
}

/// Delete a gateway and its client tokens.
#[tauri::command]
pub fn rust_org_delete_gateway(s: State<'_, OrgState>, id: Id) -> R<()> {
    s.store.delete_gateway(&board(), &id)
}

/// Add a client to a gateway: saves its token in the kite CLI config and returns the MCP config to paste.
#[tauri::command]
pub fn rust_org_gateway_client(s: State<'_, OrgState>, gateway_id: Id, name: String) -> R<serde_json::Value> {
    let (token, row) = s.engine.gateway_client(&board(), &gateway_id, &name)?;
    let profile = format!("gateway-{}", &row.id[..8.min(row.id.len())]);
    let exe = std::env::current_exe().map_err(|e| OrgError::storage(e.to_string()))?;
    let config = org_cli::save_gateway_profile(&profile, &token, row.org_id.as_deref().unwrap_or(""), &exe).map_err(OrgError::storage)?;
    Ok(serde_json::json!({ "connection": row, "profile": profile, "config": serde_json::to_string_pretty(&config).unwrap_or_default() }))
}

/// A gateway's client tokens (revoke with `rust_org_cli_revoke`).
#[tauri::command]
pub fn rust_org_gateway_clients(s: State<'_, OrgState>, gateway_id: Id) -> R<Vec<org_store::cli::CliToken>> {
    s.engine.gateway_clients(&gateway_id)
}

/// A gateway's newest 100 listings and calls.
#[tauri::command]
pub fn rust_org_gateway_activity(s: State<'_, OrgState>, gateway_id: Id) -> R<Vec<org_store::gateways::GatewayActivity>> {
    s.engine.gateway_activity(&gateway_id)
}

/// Connect an outside assistant (Claude Desktop, Cursor, …) to one company with
/// `read` or `write` scope. Saves its token in the kite CLI config (profile
/// `assistant-…`) and returns the connection plus the MCP config snippet to paste.
#[tauri::command]
pub fn rust_org_assistant_connect(s: State<'_, OrgState>, name: String, org_id: Id, scope: org_core::cli::Scope) -> R<serde_json::Value> {
    let (token, row) = s.engine.connect_assistant(&board(), &name, &org_id, scope)?;
    let slug: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>().split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let profile = format!("assistant-{}-{}", if slug.is_empty() { "client".into() } else { slug }, &row.id[..6.min(row.id.len())]);
    let exe = std::env::current_exe().map_err(|e| OrgError::storage(e.to_string()))?;
    let config = org_cli::save_assistant_profile(&profile, &token, &org_id, &exe).map_err(OrgError::storage)?;
    Ok(serde_json::json!({ "connection": row, "profile": profile, "config": serde_json::to_string_pretty(&config).unwrap_or_default() }))
}

/// Connected assistants (active and revoked), newest first.
#[tauri::command]
pub fn rust_org_assistant_connections(s: State<'_, OrgState>) -> R<Vec<org_store::cli::CliToken>> {
    Ok(s.store.cli_tokens()?.into_iter().filter(|t| t.kind == org_core::cli::TokenKind::Assistant).collect())
}

/// CLI login requests waiting for approval.
#[tauri::command]
pub fn rust_org_cli_logins(s: State<'_, OrgState>) -> R<Vec<org_store::cli::CliLogin>> {
    s.store.pending_cli_logins()
}

/// Approve or deny a CLI login by the code the terminal shows.
#[tauri::command]
pub fn rust_org_cli_decide(s: State<'_, OrgState>, code: String, approve: bool) -> R<org_store::cli::CliLogin> {
    s.engine.decide_cli_login(&board(), &code, approve)
}

/// CLI tokens (never their values).
#[tauri::command]
pub fn rust_org_cli_tokens(s: State<'_, OrgState>) -> R<Vec<org_store::cli::CliToken>> {
    s.store.cli_tokens()
}

/// Revoke a CLI token; its next call is refused.
#[tauri::command]
pub fn rust_org_cli_revoke(s: State<'_, OrgState>, id: Id) -> R<org_store::cli::CliToken> {
    s.store.revoke_cli_token(&board(), &id)
}

/// Vote up or down on an agent's comment, or take the vote back (`vote: null`).
#[tauri::command]
pub fn rust_org_vote_feedback(s: State<'_, OrgState>, comment_id: Id, vote: Option<org_core::feedback::Vote>, reason: Option<String>) -> R<Option<org_store::feedback::FeedbackVote>> {
    s.engine.vote_feedback(&board(), &comment_id, vote, reason.as_deref())
}

/// The local person's votes on a task's comments: (comment id, vote).
#[tauri::command]
pub fn rust_org_task_feedback(s: State<'_, OrgState>, task_id: Id) -> R<Vec<(Id, org_core::feedback::Vote)>> {
    s.store.task_feedback(&board(), &task_id)
}

/// Feedback votes matching a filter, with totals.
#[tauri::command]
pub fn rust_org_feedback_report(s: State<'_, OrgState>, org_id: Id, filter: org_core::feedback::FeedbackFilter) -> R<org_engine::feedback::FeedbackReport> {
    s.engine.feedback_report(&org_id, &filter)
}

/// One vote's redacted trace (comment, context, agent, run).
#[tauri::command]
pub fn rust_org_feedback_trace(s: State<'_, OrgState>, vote_id: Id) -> R<org_engine::feedback::FeedbackTrace> {
    s.engine.feedback_trace(&vote_id)
}

/// Export matching votes and traces into a new local folder under `out_dir`. Nothing is uploaded.
#[tauri::command]
pub fn rust_org_export_feedback(s: State<'_, OrgState>, org_id: Id, filter: org_core::feedback::FeedbackFilter, out_dir: String) -> R<org_engine::feedback::FeedbackExport> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    s.engine.export_feedback(&board(), &org_id, &filter, std::path::Path::new(&out_dir), &stamp)
}

/// The conference room: messages and who's still answering (needs `experimental.conference-room`).
#[tauri::command]
pub fn rust_org_room(s: State<'_, OrgState>, org_id: Id) -> R<org_store::conference::RoomView> {
    s.engine.room(&org_id)
}

/// Post in the conference room; each @mentioned agent (or the lead) answers there.
#[tauri::command]
pub async fn rust_org_room_send(s: State<'_, OrgState>, org_id: Id, body: String) -> R<org_store::conference::RoomMessage> {
    s.engine.room_send(&board(), &org_id, &body).await
}

/// A company's AI services settings (decision model, fast responses).
#[tauri::command]
pub fn rust_org_ai_settings(s: State<'_, OrgState>, org_id: Id) -> R<org_core::ai_services::AiSettings> {
    s.engine.ai_settings(&org_id)
}

/// Save a company's AI services settings.
#[tauri::command]
pub fn rust_org_set_ai_settings(s: State<'_, OrgState>, org_id: Id, settings: org_core::ai_services::AiSettings) -> R<org_core::ai_services::AiSettings> {
    s.engine.set_ai_settings(&board(), &org_id, settings)
}

/// Run the decision model's fixed test.
#[tauri::command]
pub async fn rust_org_test_decision_model(s: State<'_, OrgState>, org_id: Id) -> R<org_store::ai_services::Invocation> {
    s.engine.test_decision_model(&board(), &org_id).await
}

/// Try the fast-response model on a sample message.
#[tauri::command]
pub async fn rust_org_test_fast_response(s: State<'_, OrgState>, org_id: Id) -> R<org_store::ai_services::Invocation> {
    s.engine.test_fast_response(&board(), &org_id).await
}

/// A service's recent calls (`decision` or `fast`).
#[tauri::command]
pub fn rust_org_ai_history(s: State<'_, OrgState>, org_id: Id, service: org_store::ai_services::Service) -> R<Vec<org_store::ai_services::Invocation>> {
    s.engine.ai_history(&org_id, service)
}

/// The announcement to show the local person today, if any.
#[tauri::command]
pub fn rust_org_announcement(s: State<'_, OrgState>) -> R<Option<org_core::announcements::Announcement>> {
    let dismissed = s.store.dismissed_announcements("board")?;
    let all = org_core::announcements::announcements();
    Ok(org_core::announcements::current(&all, &dismissed, chrono::Local::now().date_naive()).cloned())
}

/// Dismiss an announcement for the local person, in every company.
#[tauri::command]
pub fn rust_org_dismiss_announcement(s: State<'_, OrgState>, id: String) -> R<()> {
    s.store.dismiss_announcement("board", &id)
}

/// Experimental flags with their state on this Mac.
#[tauri::command]
pub fn rust_org_flags(s: State<'_, OrgState>) -> R<Vec<org_store::announcements::FlagState>> {
    s.store.flag_states()
}

/// Turn an experimental flag on or off for this Mac.
#[tauri::command]
pub fn rust_org_set_flag(s: State<'_, OrgState>, id: String, enabled: bool) -> R<org_store::announcements::FlagState> {
    s.store.set_flag(&board(), &id, enabled)
}

/// Request cards in every state, from a throwaway database (needs `dev.interaction-lab`).
#[tauri::command]
pub fn rust_org_lab_interactions(s: State<'_, OrgState>) -> R<Vec<org_engine::labs::LabCase>> {
    s.store.require_flag("dev.interaction-lab")?;
    org_engine::labs::interaction_lab()
}

/// A long made-up thread for render timing (needs `dev.performance`).
#[tauri::command]
pub async fn rust_org_lab_thread(s: State<'_, OrgState>, count: usize) -> R<org_engine::labs::LabThread> {
    s.store.require_flag("dev.performance")?;
    tauri::async_runtime::spawn_blocking(move || org_engine::labs::long_thread(count)).await.map_err(|e| org_core::OrgError::storage(e.to_string()))?
}

/// Kite's built-in team catalog.
#[tauri::command]
pub fn rust_org_team_catalog(s: State<'_, OrgState>) -> Vec<org_core::teams::TeamSummary> {
    s.engine.team_catalog()
}

/// One team's agents, roles, harnesses and instructions.
#[tauri::command]
pub fn rust_org_team_detail(s: State<'_, OrgState>, slug: String) -> R<org_engine::teams::TeamDetail> {
    s.engine.team_detail(&slug)
}

/// What installing a team into this company would create; writes nothing.
#[tauri::command]
pub fn rust_org_preview_team(s: State<'_, OrgState>, org_id: Id, slug: String, options: org_core::teams::TeamOptions) -> R<org_engine::teams::TeamPreview> {
    s.engine.preview_team(&org_id, &slug, &options)
}

/// Install a team as previewed: agents paused, schedules off, the manager under the chosen agent.
#[tauri::command]
pub fn rust_org_install_team(s: State<'_, OrgState>, org_id: Id, slug: String, options: org_core::teams::TeamOptions) -> R<org_engine::teams::TeamInstall> {
    s.engine.install_team(&board(), &org_id, &slug, &options)
}

/// Setup check (harness, sign-in, model) for each of these agents.
#[tauri::command]
pub async fn rust_org_team_setup(s: State<'_, OrgState>, agent_ids: Vec<Id>) -> R<Vec<org_engine::teams::AgentReadiness>> {
    s.engine.team_setup(&agent_ids).await
}

/// Open a library skill in Skill Studio (an old import gets version 1 now).
#[tauri::command]
pub fn rust_org_open_skill(s: State<'_, OrgState>, skill_id: Id) -> R<org_engine::skill_studio::SkillDraft> {
    s.engine.open_skill(&board(), &skill_id)
}

/// Create a library skill from a name, description and instructions (version 1).
#[tauri::command]
pub fn rust_org_create_skill(s: State<'_, OrgState>, org_id: Id, name: String, description: Option<String>, instructions: String) -> R<org_engine::skill_studio::SkillDraft> {
    s.engine.create_skill(&board(), &org_id, &name, description.as_deref(), &instructions)
}

/// Fork a read-only catalog skill folder into the library under a new name.
#[tauri::command]
pub fn rust_org_fork_skill(s: State<'_, OrgState>, org_id: Id, from: String, name: String) -> R<org_engine::skill_studio::SkillDraft> {
    s.engine.fork_skill(&board(), &org_id, std::path::Path::new(&from), &name)
}

/// Save a Studio edit as a new version; a conflict if someone saved after `base_version`.
#[tauri::command]
pub fn rust_org_save_skill(s: State<'_, OrgState>, skill_id: Id, base_version: i64, files: Vec<org_core::skill_studio::SkillFile>, note: Option<String>) -> R<org_engine::skill_studio::SkillDraft> {
    s.engine.save_skill(&board(), &skill_id, base_version, &files, note.as_deref())
}

/// A library skill's versions, newest first.
#[tauri::command]
pub fn rust_org_skill_versions(s: State<'_, OrgState>, skill_id: Id) -> R<Vec<org_store::skill_studio::SkillVersionMeta>> {
    s.engine.skill_versions(&skill_id)
}

/// File-by-file diff from version `from` to version `to`.
#[tauri::command]
pub fn rust_org_diff_skill_versions(s: State<'_, OrgState>, skill_id: Id, from: i64, to: i64) -> R<Vec<org_core::skill_studio::FileDiff>> {
    s.engine.diff_skill_versions(&skill_id, from, to)
}

/// Make an older version current again (saved as a new version).
#[tauri::command]
pub fn rust_org_restore_skill_version(s: State<'_, OrgState>, skill_id: Id, version: i64, base_version: i64) -> R<org_engine::skill_studio::SkillDraft> {
    s.engine.restore_skill_version(&board(), &skill_id, version, base_version)
}

/// The update waiting in a skill's source folder, as a diff from the current version.
#[tauri::command]
pub fn rust_org_skill_source_update(s: State<'_, OrgState>, skill_id: Id) -> R<org_engine::skill_studio::SourceUpdate> {
    s.engine.skill_source_update(&skill_id)
}

/// Take the source folder's update as a new version.
#[tauri::command]
pub fn rust_org_accept_skill_update(s: State<'_, OrgState>, skill_id: Id, base_version: i64) -> R<org_engine::skill_studio::SkillDraft> {
    s.engine.accept_source_update(&board(), &skill_id, base_version)
}

/// Start a bounded Studio test of the current version with one agent.
#[tauri::command]
pub fn rust_org_test_skill(s: State<'_, OrgState>, skill_id: Id, agent_id: Id, input: String) -> R<org_store::skill_studio::SkillTestRun> {
    s.engine.test_skill(&board(), &skill_id, &agent_id, &input)
}

/// A skill's newest 20 tests.
#[tauri::command]
pub fn rust_org_skill_tests(s: State<'_, OrgState>, skill_id: Id) -> R<Vec<org_store::skill_studio::SkillTestRun>> {
    s.engine.skill_tests(&skill_id)
}

/// The engine's health report: database, background loops, tools, secrets, folders, agents in error.
#[tauri::command]
pub fn rust_org_doctor(s: State<'_, OrgState>) -> R<org_engine::doctor::DoctorReport> {
    s.engine.doctor()
}

/// Kite's data folder and the size of what's in it, biggest first.
#[tauri::command]
pub fn rust_org_storage(s: State<'_, OrgState>) -> R<org_store::backup::StorageReport> {
    Ok(org_store::backup::storage_report(&s.data_dir))
}

/// The local workspace folders (task checkouts and Map copies) and their size.
#[tauri::command]
pub fn rust_org_workspaces(s: State<'_, OrgState>) -> R<org_engine::repo_state::WorkspaceReport> {
    Ok(s.engine.workspace_report())
}

/// Delete every local workspace folder and forget task worktree paths; repositories and company data stay.
#[tauri::command]
pub fn rust_org_clean_workspaces(app: AppHandle, s: State<'_, OrgState>) -> R<org_engine::repo_state::WorkspaceClean> {
    let live = app.state::<crate::agent::AgentState>().store.running_turns().unwrap_or(0);
    if live > 0 {
        return Err(OrgError::invalid(format!(
            "{live} agent answer{} still running. Stop the agents, then clean the workspaces.",
            if live == 1 { " is" } else { "s are" }
        )));
    }
    s.engine.clean_workspaces(&board())
}

/// Back up every Kite database into a new `kite-backup-<time>` folder under `dest_dir` (outside the data folder), each copy checked.
#[tauri::command]
pub async fn rust_org_backup(s: State<'_, OrgState>, dest_dir: String) -> R<org_store::backup::BackupReport> {
    let (store, data) = (s.store.clone(), s.data_dir.clone());
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    tauri::async_runtime::spawn_blocking(move || org_store::backup::backup_all(&store, std::path::Path::new("org/org.sqlite3"), &data, std::path::Path::new(&dest_dir), &stamp))
        .await
        .map_err(|e| org_core::OrgError::storage(e.to_string()))?
}

/// Check a company-database backup by restoring it into a throwaway copy; neither file nor live data changes.
#[tauri::command]
pub fn rust_org_verify_backup(path: String) -> R<org_store::backup::BackupCheck> {
    org_store::backup::verify_backup(std::path::Path::new(&path))
}

/// Export a company's setup (agents, goals, projects, routines, skills; no history or secrets) to a JSON file.
#[tauri::command]
pub fn rust_org_export_company(s: State<'_, OrgState>, org_id: Id, path: String) -> R<org_engine::portability::ExportSummary> {
    s.engine.export_company_to(&board(), &org_id, std::path::Path::new(&path))
}

/// Read a company package and say what importing it into `target` would do; writes nothing.
#[tauri::command]
pub fn rust_org_preview_import(s: State<'_, OrgState>, path: String, target: org_engine::portability::ImportTarget) -> R<org_core::portability::ImportPlan> {
    let pkg = org_engine::portability::read_package(std::path::Path::new(&path))?;
    s.engine.preview_import(&pkg, &target)
}

/// Import a company package as previewed: a new company, or into an existing one.
#[tauri::command]
pub fn rust_org_import_company(s: State<'_, OrgState>, path: String, target: org_engine::portability::ImportTarget) -> R<org_engine::portability::ImportReport> {
    let pkg = org_engine::portability::read_package(std::path::Path::new(&path))?;
    s.engine.import_company(&board(), &pkg, &target)
}

/// Set the company logo from an image path (PNG/JPEG/WebP/GIF, ≤ 1 MB) or clear it; returns its data URL.
#[tauri::command]
pub fn rust_org_set_logo(s: State<'_, OrgState>, org_id: Id, path: Option<String>) -> R<Option<String>> {
    s.engine.set_org_logo(&board(), &org_id, path.as_deref().map(std::path::Path::new))
}

/// The company logo as a data URL for an `<img>`, or `null`.
#[tauri::command]
pub fn rust_org_logo(s: State<'_, OrgState>, org_id: Id) -> R<Option<String>> {
    s.engine.org_logo_url(&org_id)
}

/// A task worktree's branch and changed files (read-only).
#[tauri::command]
pub fn rust_org_worktree_status(s: State<'_, OrgState>, task_id: Id) -> R<org_engine::worktree::WorktreeStatus> {
    s.engine.worktree_status(&task_id)
}

/// One folder of a task worktree (`""` = root), folders first; `.git`/`.kite` hidden.
#[tauri::command]
pub fn rust_org_worktree_dir(s: State<'_, OrgState>, task_id: Id, dir: String) -> R<Vec<org_engine::worktree::WorktreeEntry>> {
    s.engine.worktree_dir(&task_id, &dir)
}

/// A text preview of one worktree file (first 256 KB; none for binary files).
#[tauri::command]
pub fn rust_org_worktree_file(s: State<'_, OrgState>, task_id: Id, path: String) -> R<org_engine::worktree::WorktreeFile> {
    s.engine.worktree_file(&task_id, &path)
}

/// The Board's Starred and Recent sidebar links in an org.
#[tauri::command]
pub fn rust_org_nav_links(s: State<'_, OrgState>, org_id: Id) -> R<org_store::preferences::NavLinks> {
    s.store.nav_links(&board(), &org_id)
}

/// Star or unstar a task, agent or project (`kind`); returns the new lists.
#[tauri::command]
pub fn rust_org_toggle_star(s: State<'_, OrgState>, org_id: Id, kind: String, id: Id) -> R<org_store::preferences::NavLinks> {
    s.store.toggle_star(&board(), &org_id, &kind, &id)
}

/// The Board's primary agent in an org ("ask anyone" and new tasks default to it), or `null`.
#[tauri::command]
pub fn rust_org_primary_agent(s: State<'_, OrgState>, org_id: Id) -> R<Option<Id>> {
    s.store.primary_agent(&board(), &org_id)
}

/// Set or clear the Board's primary agent in an org.
#[tauri::command]
pub fn rust_org_set_primary_agent(s: State<'_, OrgState>, org_id: Id, agent_id: Option<Id>) -> R<Option<Id>> {
    s.store.set_primary_agent(&board(), &org_id, agent_id.as_ref())
}

/// Check an agent can run: CLI installed, its account signed in, its model known.
#[tauri::command]
pub async fn rust_org_check_agent(s: State<'_, OrgState>, agent_id: Id) -> R<org_engine::ports::AgentCheck> {
    s.engine.check_agent(&agent_id).await
}

/// Start the task's next run in a fresh CLI session instead of resuming the last chat.
#[tauri::command]
pub fn rust_org_reset_task_session(s: State<'_, OrgState>, task_id: Id) -> R<()> {
    s.engine.reset_task_session(&board(), &task_id)
}

/// The hold pausing a task (its own or an ancestor's), or `null`.
#[tauri::command]
pub fn rust_org_task_hold(s: State<'_, OrgState>, task_id: Id) -> R<Option<org_store::holds::TaskHold>> {
    s.store.task_hold(&task_id)
}

/// Work → Routines list (archived ones only when asked for).
#[tauri::command]
pub fn rust_org_routines(s: State<'_, OrgState>, org_id: Id, include_archived: bool) -> R<Vec<Routine>> {
    s.store.routines(&org_id, include_archived)
}

/// One routine with its schedules and latest run.
#[tauri::command]
pub fn rust_org_routine(s: State<'_, OrgState>, routine_id: Id) -> R<Routine> {
    s.store.routine(&routine_id)
}

/// Create a routine (variables are synced to its `{{placeholders}}`).
#[tauri::command]
pub fn rust_org_create_routine(s: State<'_, OrgState>, org_id: Id, def: RoutineDef) -> R<Routine> {
    s.engine.create_routine(&board(), &org_id, def)
}

/// Save a routine as its next revision (`expected_revision` guards a stale editor).
#[tauri::command]
pub fn rust_org_update_routine(s: State<'_, OrgState>, routine_id: Id, def: RoutineDef, expected_revision: Option<i64>) -> R<Routine> {
    s.engine.update_routine(&board(), &routine_id, def, expected_revision)
}

/// Activate, pause or archive.
#[tauri::command]
pub fn rust_org_set_routine_status(s: State<'_, OrgState>, routine_id: Id, status: RoutineStatus) -> R<Routine> {
    s.engine.set_routine_status(&board(), &routine_id, status)
}

/// Saved versions, newest first.
#[tauri::command]
pub fn rust_org_routine_revisions(s: State<'_, OrgState>, routine_id: Id) -> R<Vec<RoutineRevision>> {
    s.store.routine_revisions(&routine_id)
}

/// Restore an older revision (saved as a new one).
#[tauri::command]
pub fn rust_org_restore_routine_revision(s: State<'_, OrgState>, routine_id: Id, revision: i64) -> R<Routine> {
    s.engine.restore_routine_revision(&board(), &routine_id, revision)
}

/// Add a schedule.
#[tauri::command]
pub fn rust_org_add_routine_trigger(s: State<'_, OrgState>, routine_id: Id, recurrence: Recurrence, label: Option<String>) -> R<Routine> {
    s.engine.add_routine_trigger(&board(), &routine_id, recurrence, label.as_deref())
}

/// Enable, disable or change a schedule.
#[tauri::command]
pub fn rust_org_update_routine_trigger(s: State<'_, OrgState>, trigger_id: Id, enabled: Option<bool>, recurrence: Option<Recurrence>) -> R<Routine> {
    s.engine.update_routine_trigger(&board(), &trigger_id, enabled, recurrence)
}

/// Delete a schedule (its past runs stay in History).
#[tauri::command]
pub fn rust_org_delete_routine_trigger(s: State<'_, OrgState>, trigger_id: Id) -> R<Routine> {
    s.engine.delete_routine_trigger(&board(), &trigger_id)
}

/// A routine's firings, newest first.
#[tauri::command]
pub fn rust_org_routine_runs(s: State<'_, OrgState>, routine_id: Id, limit: Option<u32>) -> R<Vec<RoutineRun>> {
    s.store.routine_runs(&routine_id, limit.unwrap_or(50))
}

/// A routine's webhooks with their URLs (secrets are never listed).
#[tauri::command]
pub fn rust_org_webhooks(s: State<'_, OrgState>, routine_id: Id) -> R<Vec<org_engine::webhooks::WebhookView>> {
    s.engine.webhooks(&routine_id)
}

/// Add a webhook to a routine; the answer holds its secret, shown once.
#[tauri::command]
pub fn rust_org_create_webhook(s: State<'_, OrgState>, routine_id: Id, label: String, signing: org_core::webhooks::WebhookSigning, replay_window_secs: Option<i64>) -> R<org_engine::webhooks::WebhookSecret> {
    s.engine.create_webhook(&board(), &routine_id, &label, signing, replay_window_secs)
}

/// New secret for a webhook (shown once); the old one stops working.
#[tauri::command]
pub fn rust_org_rotate_webhook(s: State<'_, OrgState>, webhook_id: Id) -> R<org_engine::webhooks::WebhookSecret> {
    s.engine.rotate_webhook(&board(), &webhook_id)
}

/// Turn a webhook on or off.
#[tauri::command]
pub fn rust_org_set_webhook_enabled(s: State<'_, OrgState>, webhook_id: Id, enabled: bool) -> R<org_engine::webhooks::WebhookView> {
    s.engine.set_webhook_enabled(&board(), &webhook_id, enabled)
}

/// Delete a webhook and its secret; its URL stops working.
#[tauri::command]
pub fn rust_org_delete_webhook(s: State<'_, OrgState>, webhook_id: Id) -> R<()> {
    s.engine.delete_webhook(&board(), &webhook_id)
}

/// Run now with these inputs (refused if a required one is missing).
#[tauri::command]
pub fn rust_org_run_routine(s: State<'_, OrgState>, routine_id: Id, inputs: BTreeMap<String, serde_json::Value>) -> R<RoutineRun> {
    s.engine.run_routine(&board(), &routine_id, &inputs)
}

/// Editor preview: the variables these templates need (existing definitions kept).
#[tauri::command]
pub fn rust_org_routine_variables(title: String, description: Option<String>, existing: Vec<Variable>) -> Vec<Variable> {
    let templates: Vec<&str> = [Some(title.as_str()), description.as_deref()].into_iter().flatten().collect();
    org_core::routines::sync_variables(&templates, &existing)
}

/// Schedule preview for the trigger editor: the schedule in words and its next time.
#[tauri::command]
pub fn rust_org_describe_schedule(recurrence: Recurrence) -> R<SchedulePreview> {
    recurrence.validate().map_err(OrgError::invalid)?;
    let now = chrono::Utc::now();
    Ok(SchedulePreview { description: org_core::routines::describe_recurrence(&recurrence), next_run_at: recurrence.next_after(now, now) })
}

/// What [`rust_org_describe_schedule`] returns.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePreview {
    description: String,
    /// `None` when a one-off time has passed.
    next_run_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// A task's documents, by key.
#[tauri::command]
pub fn rust_org_documents(s: State<'_, OrgState>, task_id: Id) -> R<Vec<Document>> {
    s.store.documents(&task_id)
}

/// One document at its latest revision.
#[tauri::command]
pub fn rust_org_document(s: State<'_, OrgState>, document_id: Id) -> R<Document> {
    s.store.document(&document_id)
}

/// Create or save a document (`baseRevision` = the revision being edited; a stale one is refused).
#[tauri::command]
pub fn rust_org_put_document(s: State<'_, OrgState>, task_id: Id, input: DocumentInput) -> R<Document> {
    s.engine.put_document(&board(), &task_id, input, None)
}

/// Every saved version, newest first.
#[tauri::command]
pub fn rust_org_document_revisions(s: State<'_, OrgState>, document_id: Id) -> R<Vec<DocumentRevision>> {
    s.store.document_revisions(&document_id)
}

/// Restore an older revision (saved as a new one).
#[tauri::command]
pub fn rust_org_restore_document_revision(s: State<'_, OrgState>, document_id: Id, revision: i64) -> R<Document> {
    s.engine.restore_document_revision(&board(), &document_id, revision)
}

/// A document's comment threads, open first.
#[tauri::command]
pub fn rust_org_annotations(s: State<'_, OrgState>, document_id: Id) -> R<Vec<AnnotationThread>> {
    s.store.annotations(&document_id)
}

/// Comment on the quote at `[from, to)`, in characters (code points) of revision `revision`'s body.
#[tauri::command]
pub fn rust_org_create_annotation(s: State<'_, OrgState>, document_id: Id, revision: i64, from: usize, to: usize, body: String) -> R<AnnotationThread> {
    s.engine.create_annotation(&board(), &document_id, revision, from, to, &body)
}

/// Reply on a comment thread (reopens it if resolved).
#[tauri::command]
pub fn rust_org_reply_annotation(s: State<'_, OrgState>, thread_id: Id, body: String) -> R<AnnotationThread> {
    s.engine.reply_annotation(&board(), &thread_id, &body)
}

/// Resolve or reopen a comment thread.
#[tauri::command]
pub fn rust_org_set_annotation_resolved(s: State<'_, OrgState>, thread_id: Id, resolved: bool) -> R<AnnotationThread> {
    s.engine.set_annotation_resolved(&board(), &thread_id, resolved)
}

/// A task's attachments.
#[tauri::command]
pub fn rust_org_attachments(s: State<'_, OrgState>, task_id: Id) -> R<Vec<Attachment>> {
    s.store.attachments(&task_id)
}

/// Attach a file (picked in the file dialog) to a task; stored once per content.
#[tauri::command]
pub fn rust_org_attach_file(s: State<'_, OrgState>, task_id: Id, path: String) -> R<Attachment> {
    s.engine.attach_file(&board(), &task_id, std::path::Path::new(&path), None)
}

/// Attach bytes that came from the clipboard (a pasted screenshot) to a task;
/// `data` is base64, so a multi-megabyte image stays a compact IPC string. The
/// same size and name checks as a picked file apply, and storage is once per content.
#[tauri::command]
pub fn rust_org_attach_image_data(s: State<'_, OrgState>, task_id: Id, file_name: String, data: String) -> R<Attachment> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|e| OrgError::invalid(format!("That image couldn't be read: {e}")))?;
    s.engine.attach_bytes(&board(), &task_id, &file_name, &bytes, None)
}

/// Upload a Markdown file as a versioned task document.
#[tauri::command]
pub fn rust_org_upload_document(s: State<'_, OrgState>, task_id: Id, path: String) -> R<Document> {
    s.engine.upload_document(&board(), &task_id, std::path::Path::new(&path), None)
}

/// Text or image preview of an attachment (or why there is none).
#[tauri::command]
pub fn rust_org_attachment_preview(s: State<'_, OrgState>, org_id: Id, attachment_id: Id) -> R<Preview> {
    s.engine.attachment_preview_in_org(&org_id, &attachment_id)
}

/// Save an attachment to `dest` (chosen in the save dialog).
#[tauri::command]
pub fn rust_org_save_attachment(s: State<'_, OrgState>, org_id: Id, attachment_id: Id, dest: String) -> R<()> {
    s.engine.save_attachment_in_org(&org_id, &attachment_id, std::path::Path::new(&dest))
}

/// A task's work products (branch, merge, links).
#[tauri::command]
pub fn rust_org_work_products(s: State<'_, OrgState>, task_id: Id) -> R<Vec<WorkProduct>> {
    s.store.work_products(&task_id)
}

/// Record a link work product on a task (PR, deploy, preview).
#[tauri::command]
pub fn rust_org_add_work_product(app: AppHandle, s: State<'_, OrgState>, task_id: Id, title: String, url: String, summary: Option<String>) -> R<WorkProduct> {
    let w = s.store.add_work_product(&board(), &task_id, org_core::documents::WorkProductKind::Link, &title, Some(&url), summary.as_deref(), serde_json::json!({}), None)?;
    changed(&app, OrgEvent::Task(task_id));
    Ok(w)
}

/// Work → Artifacts: one stack per task, filtered by kind or text.
#[tauri::command]
pub fn rust_org_artifacts(s: State<'_, OrgState>, query: ArtifactQuery) -> R<Vec<ArtifactStack>> {
    s.store.artifacts(&query)
}

/// The org's cases, most recently changed first. Closed ones only when asked for.
#[tauri::command]
pub fn rust_org_cases(s: State<'_, OrgState>, query: CaseQuery) -> R<Vec<CaseRow>> {
    s.store.cases(&query)
}

/// The case types this org has used.
#[tauri::command]
pub fn rust_org_case_types(s: State<'_, OrgState>, org_id: Id) -> R<Vec<String>> {
    s.store.case_types(&org_id)
}

/// One case's page: details, relatives, tasks, documents, handoffs.
#[tauri::command]
pub fn rust_org_case_detail(s: State<'_, OrgState>, id: Id) -> R<CaseDetail> {
    s.store.case_detail(&id)
}

/// Create a case, with its first task if a kickoff is given. A new task wakes the engine.
#[tauri::command]
pub fn rust_org_case_create(s: State<'_, OrgState>, new: NewCase) -> R<Case> {
    let c = s.store.create_case(&board(), new)?;
    s.engine.poke();
    Ok(c)
}

/// Change a case's title, summary, status or fields. Its work isn't touched.
#[tauri::command]
pub fn rust_org_case_update(s: State<'_, OrgState>, id: Id, patch: CasePatch) -> R<Case> {
    s.store.update_case(&board(), &id, patch)
}

/// Set or clear a case's parent.
#[tauri::command]
pub fn rust_org_case_set_parent(s: State<'_, OrgState>, id: Id, parent_id: Option<Id>) -> R<Case> {
    s.store.set_case_parent(&board(), &id, parent_id.as_ref())
}

/// Link a task to a case. The first one linked becomes its primary work.
#[tauri::command]
pub fn rust_org_case_link_task(s: State<'_, OrgState>, case_id: Id, task_id: Id) -> R<()> {
    s.store.link_case_task(&board(), &case_id, &task_id)
}

/// Remove a task's link. The primary task can't be removed.
#[tauri::command]
pub fn rust_org_case_unlink_task(s: State<'_, OrgState>, case_id: Id, task_id: Id) -> R<()> {
    s.store.unlink_case_task(&board(), &case_id, &task_id)
}

/// Hand a case's primary task to another agent. `version` is what the page read.
#[tauri::command]
pub fn rust_org_case_hand_off(s: State<'_, OrgState>, id: Id, to_agent_id: Id, phase: Option<String>, note: Option<String>, version: i64) -> R<Case> {
    s.engine.hand_off_case(&board(), &id, &to_agent_id, phase.as_deref(), note.as_deref(), version)
}

/// The cases a task belongs to, for its panel.
#[tauri::command]
pub fn rust_org_task_cases(s: State<'_, OrgState>, task_id: Id) -> R<Vec<Case>> {
    s.store.task_cases(&task_id)
}

/// The org's status cards, live or archived.
#[tauri::command]
pub fn rust_org_status_cards(s: State<'_, OrgState>, org_id: Id, archived: bool) -> R<Vec<StatusCard>> {
    s.store.status_cards(&org_id, archived)
}

/// A card's past refreshes, newest first, with what each looked at.
#[tauri::command]
pub fn rust_org_status_card_updates(s: State<'_, OrgState>, id: Id) -> R<Vec<CardUpdate>> {
    s.store.status_card_updates(&id)
}

/// Save a new card. This spends nothing until it's refreshed.
#[tauri::command]
pub fn rust_org_status_card_create(s: State<'_, OrgState>, org_id: Id, input: CardInput) -> R<StatusCard> {
    s.store.create_status_card(&board(), &org_id, input)
}

/// Change a card. Its summary stays until the next refresh.
#[tauri::command]
pub fn rust_org_status_card_update(s: State<'_, OrgState>, id: Id, input: CardInput) -> R<StatusCard> {
    s.store.update_status_card(&board(), &id, input)
}

/// Archive or restore a card.
#[tauri::command]
pub fn rust_org_status_card_archive(s: State<'_, OrgState>, id: Id, archived: bool) -> R<StatusCard> {
    s.store.set_status_card_archived(&board(), &id, archived)
}

/// Refresh a card now: one paid agent run.
#[tauri::command]
pub fn rust_org_status_card_refresh(s: State<'_, OrgState>, id: Id) -> R<Task> {
    s.engine.refresh_status_card(&board(), &id)
}

/// Give up on a refresh that hasn't started.
#[tauri::command]
pub fn rust_org_status_card_cancel(s: State<'_, OrgState>, id: Id) -> R<()> {
    s.engine.cancel_card_refresh(&id)
}

/// The Connectors page: the connection, apps as last checked, action settings.
#[tauri::command]
pub fn rust_org_connectors(s: State<'_, OrgState>, org_id: Id) -> R<ConnectorsView> {
    s.store.connectors_view(&org_id)
}

/// Check a Composio key and keep it in the Keychain. A bad key leaves nothing behind.
#[tauri::command]
pub async fn rust_org_composio_connect(s: State<'_, OrgState>, org_id: Id, key: String) -> R<AppConnection> {
    s.engine.connect_composio(&board(), &org_id, SecretValue::new(key)?).await
}

/// Remove the connection and its key from Kite. Accounts stay in Composio.
#[tauri::command]
pub fn rust_org_composio_disconnect(s: State<'_, OrgState>, id: Id) -> R<()> {
    s.engine.disconnect_composio(&board(), &id)
}

/// Check an app's accounts at Composio.
#[tauri::command]
pub async fn rust_org_app_check(s: State<'_, OrgState>, org_id: Id, toolkit: String) -> R<()> {
    s.engine.check_app(&org_id, &toolkit).await
}

/// Start connecting an app: already connected, or a sign-in link to open.
#[tauri::command]
pub async fn rust_org_app_set_up(s: State<'_, OrgState>, org_id: Id, toolkit: String) -> R<AppSetup> {
    s.engine.set_up_app(&org_id, &toolkit).await
}

/// Give or take an agent's access to an app.
#[tauri::command]
pub fn rust_org_app_grant(s: State<'_, OrgState>, connection_id: Id, agent_id: Id, toolkit: String, granted: bool) -> R<()> {
    s.store.set_app_grant(&board(), &connection_id, &agent_id, &toolkit, granted)
}

/// Set an action to off, ask or allow; `null` returns it to unreviewed.
#[tauri::command]
pub fn rust_org_action_policy(s: State<'_, OrgState>, connection_id: Id, action: String, policy: Option<ActionPolicy>) -> R<()> {
    s.store.set_action_policy(&board(), &connection_id, &action, policy)
}

/// Run one real action as the Board, to see that it works. The result isn't kept.
#[tauri::command]
pub async fn rust_org_app_test(s: State<'_, OrgState>, org_id: Id, action: String, arguments: serde_json::Value) -> R<serde_json::Value> {
    s.engine.test_app_action(&board(), &org_id, &action, arguments).await
}

/// The org's flows, by name.
#[tauri::command]
pub fn rust_org_flows(s: State<'_, OrgState>, org_id: Id) -> R<Vec<Flow>> {
    s.store.flows(&org_id)
}

/// A flow's runs, newest first. Names, statuses, timings and failures only.
#[tauri::command]
pub fn rust_org_flow_runs(s: State<'_, OrgState>, id: Id) -> R<Vec<FlowRun>> {
    s.store.flow_runs(&id)
}

/// Save a new flow. Saving runs nothing.
#[tauri::command]
pub fn rust_org_flow_create(s: State<'_, OrgState>, org_id: Id, input: FlowInput) -> R<Flow> {
    s.store.create_flow(&board(), &org_id, input)
}

/// Change a flow. Its schedule starts over from now.
#[tauri::command]
pub fn rust_org_flow_update(s: State<'_, OrgState>, id: Id, input: FlowInput) -> R<Flow> {
    s.store.update_flow(&board(), &id, input)
}

/// Delete a flow and its runs. A task it opened stays.
#[tauri::command]
pub fn rust_org_flow_delete(s: State<'_, OrgState>, id: Id) -> R<()> {
    s.store.delete_flow(&board(), &id)
}

/// Run a flow now. Failing is a normal result, not an error.
#[tauri::command]
pub async fn rust_org_flow_run(s: State<'_, OrgState>, id: Id) -> R<Flow> {
    s.engine.run_flow(&id, FlowTrigger::Manual).await
}

/// Save an hourly status check for a vendor on the Map, if Kite knows its status page.
#[tauri::command]
pub fn rust_org_flow_add_vendor(s: State<'_, OrgState>, org_id: Id, repo_path: String, node_id: String, label: String) -> R<Flow> {
    s.engine.add_vendor_check(&board(), &org_id, &repo_path, &node_id, &label)
}

/// One personal Inbox view (Mine, Unread, Recent, Blocked, All, Archived) with every tab's count.
#[tauri::command]
pub fn rust_org_inbox_tasks(s: State<'_, OrgState>, org_id: Id, view: org_core::inbox::InboxView) -> R<org_core::inbox::InboxTasksView> {
    s.store.inbox_tasks(&board(), &org_id, view)
}

/// Mark a task read or unread for the Board (opening a task marks it read). No Ledger entry.
#[tauri::command]
pub fn rust_org_inbox_set_read(s: State<'_, OrgState>, task_id: Id, read: bool) -> R<()> {
    s.store.set_task_read(&board(), &task_id, read)
}

/// Archive a task out of the Board's Inbox, or snooze it (`later_today` / `tomorrow` / `next_week`, local time).
#[tauri::command]
pub fn rust_org_inbox_archive(s: State<'_, OrgState>, task_id: Id, snooze: Option<org_core::inbox::SnoozePreset>) -> R<()> {
    let until = snooze.map(|p| org_core::inbox::snooze_until_local(p, s.store.now()));
    s.store.archive_inbox_task(&board(), &task_id, until)
}

/// Bring an archived or snoozed task back into the Board's Inbox.
#[tauri::command]
pub fn rust_org_inbox_restore(s: State<'_, OrgState>, task_id: Id) -> R<()> {
    s.store.restore_inbox_task(&board(), &task_id)
}

/// The Office building: each agent's room, state, slot, task, and who it's meeting right now.
#[tauri::command]
pub fn rust_org_office(s: State<'_, OrgState>, org_id: Id) -> R<org_core::office::OfficeView> {
    org_engine::office::view(&s.store, &org_id, chrono::Utc::now())
}

/// An agent-drawn diagram as a scene (or v1 skeletons), ready for the
/// read-only viewer. `org_id` is checked against the document's company.
#[tauri::command]
pub fn rust_org_diagram_scene(s: State<'_, OrgState>, org_id: Id, document_id: Id) -> R<org_engine::documents::DiagramScene> {
    s.engine.diagram_scene(&org_id, &document_id)
}

/// Generate or refresh a task's dependency map as a `dependencies` diagram document.
#[tauri::command]
pub fn rust_org_dependency_map(
    s: State<'_, OrgState>,
    org_id: Id,
    task_id: Id,
    summary: Option<String>,
) -> R<org_store::documents::Document> {
    s.engine.dependency_map(&board(), &org_id, &task_id, summary)
}

/// One plan item as the Inbox sends it: a title and the earlier indexes it waits for.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct PlanSceneItem {
    pub title: String,
    #[serde(rename = "dependsOn", default)]
    pub depends_on: Vec<usize>,
}

/// A transient diagram, ready to render and never persisted: the plan graph,
/// a case journey or a Map snapshot, laid out in Rust (`org_core::diagram`).
#[derive(Debug, Clone, serde::Serialize)]
pub struct ScenePreview {
    /// The diagram as a whole SVG document (`org_core::svg::render`), for an `<img>`.
    pub svg: String,
    pub nodes: usize,
    pub edges: usize,
    pub outline: String,
}

/// The Inbox's "View as diagram": compile the plan items in Rust, render in the page.
#[tauri::command]
pub fn rust_plan_scene(items: Vec<PlanSceneItem>) -> ScenePreview {
    let pairs: Vec<(String, Vec<usize>)> = items.into_iter().map(|i| (i.title, i.depends_on)).collect();
    let spec = org_core::diagram::plan_spec("Plan", &pairs);
    ScenePreview {
        svg: org_core::svg::render(&org_core::diagram::scene(&spec), &serde_json::Value::Null),
        nodes: spec.nodes.len(),
        edges: spec.edges.len(),
        outline: org_core::diagram::outline(&spec),
    }
}

/// A transient case journey (handoffs + linked tasks) for the case page.
#[tauri::command]
pub fn rust_org_case_scene(
    s: State<'_, OrgState>,
    org_id: Id,
    case_id: Id,
) -> R<ScenePreview> {
    let spec = s.engine.case_spec(&org_id, &case_id)?;
    Ok(ScenePreview {
        svg: org_core::svg::render(&org_core::diagram::scene(&spec), &serde_json::Value::Null),
        nodes: spec.nodes.len(),
        edges: spec.edges.len(),
        outline: org_core::diagram::outline(&spec),
    })
}

/// A transient snapshot of the generated Map, for the Canvas/read-only preview.
#[tauri::command]
pub fn rust_org_map_scene(
    s: State<'_, OrgState>,
    org_id: Id,
) -> R<ScenePreview> {
    let spec = s.engine.map_spec(&org_id)?;
    Ok(ScenePreview {
        svg: org_core::svg::render(&org_core::diagram::scene(&spec), &serde_json::Value::Null),
        nodes: spec.nodes.len(),
        edges: spec.edges.len(),
        outline: org_core::diagram::outline(&spec),
    })
}

/// Diagrams that show a linked record (`customData.kiteRef`).
#[tauri::command]
pub fn rust_org_diagram_links(
    s: State<'_, OrgState>,
    org_id: Id,
    entity_type: String,
    entity_id: Id,
) -> R<Vec<org_store::documents::DiagramLink>> {
    s.engine.diagram_links(&org_id, &entity_type, &entity_id)
}

/// A diagram document's picture as SVG (drawn in Rust); `None` for a text document.
#[tauri::command]
pub fn rust_org_document_preview(
    s: State<'_, OrgState>,
    org_id: Id,
    document_id: Id,
    revision: i64,
) -> R<Option<String>> {
    s.engine.document_preview(&org_id, &document_id, revision)
}

/// A document as Markdown and rich blocks, ready to draw.
#[tauri::command]
pub fn rust_org_document_blocks(s: State<'_, OrgState>, id: Id) -> R<Vec<org_core::rich::RichBlock>> {
    s.engine.document_blocks(&id)
}

/// Brain's company design: a plain description of the business → a hireable roster.
#[tauri::command]
pub async fn rust_org_design_company(s: State<'_, OrgState>, brief: String) -> R<CompanyBlueprint> {
    s.engine.design_company(&brief).await
}

/// The first run's saved position, or `null` when there's nothing to resume.
#[tauri::command]
pub fn rust_org_first_run_state(s: State<'_, OrgState>) -> R<Option<FirstRunState>> {
    s.engine.first_run_state()
}

/// Start setting up another company.
#[tauri::command]
pub fn rust_org_first_run_begin(s: State<'_, OrgState>) -> R<FirstRunState> {
    s.engine.first_run_begin(&board())
}

/// Go back a step, or on (which is also how a step is skipped).
#[tauri::command]
pub fn rust_org_first_run_move(s: State<'_, OrgState>, forward: bool) -> R<FirstRunState> {
    s.engine.first_run_move(&board(), forward)
}

/// Create the company, once.
#[tauri::command]
pub fn rust_org_first_run_create_org(s: State<'_, OrgState>, name: String, repo_path: Option<String>) -> R<FirstRunState> {
    s.engine.first_run_create_org(&board(), &name, repo_path)
}

/// Who to hire and what to do first, from what the scan found.
#[tauri::command]
pub fn rust_org_first_run_proposal(s: State<'_, OrgState>, org_id: Id) -> R<FirstRunProposal> {
    s.engine.first_run_proposal(&org_id)
}

/// Hire the team as edited: paused, with reporting lines, ownership and budgets.
#[tauri::command]
pub fn rust_org_first_run_hire(s: State<'_, OrgState>, org_id: Id, team: Vec<StarterAgent>) -> R<FirstRunState> {
    s.engine.first_run_hire(&board(), &org_id, &team)
}

/// Remember the edited team without hiring it (so Back/reload keeps the choices).
#[tauri::command]
pub fn rust_org_first_run_save_team(s: State<'_, OrgState>, org_id: Id, team: Vec<StarterAgent>) -> R<FirstRunState> {
    s.engine.first_run_save_team(&board(), &org_id, &team)
}

/// Start: the first goal goes to the lead, and only the named agents are resumed.
#[tauri::command]
pub fn rust_org_first_run_start(s: State<'_, OrgState>, org_id: Id, goal: String, start_first: Vec<String>) -> R<Task> {
    s.engine.first_run_start(&board(), &org_id, &goal, &start_first)
}

/// The first win's state for the first-run card (unavailable, proposed, running, ready, failed).
#[tauri::command]
pub fn rust_org_first_win(s: State<'_, OrgState>, org_id: Id) -> R<org_engine::first_run::FirstWinView> {
    s.engine.first_win_view(&org_id)
}

/// Start the first win: the lead audits the repo for 3 quick wins in Shadow mode.
#[tauri::command]
pub fn rust_org_first_win_start(s: State<'_, OrgState>, org_id: Id) -> R<org_engine::first_run::FirstWinView> {
    s.engine.first_run_first_win(&board(), &org_id)
}

/// The company's morning brief settings (on at 8 unless saved).
#[tauri::command]
pub fn rust_org_brief_settings(s: State<'_, OrgState>, org_id: Id) -> R<org_core::plans::BriefSettings> {
    s.store.brief_settings(&org_id)
}

/// Turn the morning brief on or off and pick its hour (0–23).
#[tauri::command]
pub fn rust_org_set_brief_settings(s: State<'_, OrgState>, org_id: Id, settings: org_core::plans::BriefSettings) -> R<org_core::plans::BriefSettings> {
    s.store.set_brief_settings(&board(), &org_id, &settings)
}

/// The last morning brief as it was sent, for the Board pack card in the Inbox.
#[tauri::command]
pub fn rust_org_last_brief(s: State<'_, OrgState>, org_id: Id) -> R<Option<org_store::plans::SentBrief>> {
    s.store.last_brief(&org_id)
}

/// The org templates, with what this company has done with each.
#[tauri::command]
pub fn rust_org_templates(s: State<'_, OrgState>, org_id: Id) -> R<Vec<TemplateView>> {
    s.engine.org_templates(&org_id)
}

/// Install a template as edited: a paused agent, its budget, and routines with schedules off.
#[tauri::command]
pub fn rust_org_template_install(s: State<'_, OrgState>, org_id: Id, template_id: String, choice: TemplateChoice) -> R<TemplateView> {
    s.engine.install_template(&board(), &org_id, &template_id, &choice)
}

/// The Board has looked at what changed in a repo since their last review.
#[tauri::command]
pub fn rust_org_review_map(s: State<'_, OrgState>, org_id: Id, repo_path: String) -> R<()> {
    s.engine.review_map(&board(), &org_id, &repo_path)
}

/// ⌘↵ on the Map: a task about the selected parts, for their owner or the lead.
#[tauri::command]
pub fn rust_org_map_task(s: State<'_, OrgState>, org_id: Id, repo_path: String, node_ids: Vec<String>, request: String) -> R<Task> {
    s.engine.map_task(&board(), &org_id, &repo_path, &node_ids, &request)
}

/// Build this: proposed parts become a goal and a plan for the Inbox.
#[tauri::command]
pub fn rust_org_build_this(s: State<'_, OrgState>, org_id: Id, repo_path: String, change: MapChange, request: String) -> R<Task> {
    s.engine.build_this(&board(), &org_id, &repo_path, change, &request)
}

/// Guard's findings that are open or dismissed, worst first.
#[tauri::command]
pub fn rust_org_findings(s: State<'_, OrgState>, org_id: Id) -> R<Vec<Finding>> {
    s.store.findings(&org_id)
}

/// Start the fix for a finding: its part's owner, else the lead.
#[tauri::command]
pub fn rust_org_fix_finding(s: State<'_, OrgState>, finding_id: Id) -> R<Task> {
    s.engine.fix_finding(&board(), &finding_id)
}

/// Accept a finding, with why.
#[tauri::command]
pub fn rust_org_dismiss_finding(app: AppHandle, s: State<'_, OrgState>, finding_id: Id, note: String) -> R<Finding> {
    let f = s.store.dismiss_finding(&board(), &finding_id, &note)?;
    changed(&app, OrgEvent::Org(f.org_id.clone()));
    Ok(f)
}

/// Undo accepting a finding.
#[tauri::command]
pub fn rust_org_reopen_finding(app: AppHandle, s: State<'_, OrgState>, finding_id: Id) -> R<Finding> {
    let f = s.store.reopen_finding(&board(), &finding_id)?;
    changed(&app, OrgEvent::Org(f.org_id.clone()));
    Ok(f)
}

/// One picture of the company: Org and System layers with ownership.
#[tauri::command]
pub fn rust_org_map_view(s: State<'_, OrgState>, org_id: Id) -> R<MapView> {
    s.engine.map_view(&org_id)
}

/// The Map's System design and Data flow tabs for one repo: each map's newest
/// build and drawn version, whether the code moved on, the services, and the
/// agents that could build.
#[tauri::command]
pub fn rust_org_map_builds(s: State<'_, OrgState>, org_id: Id, repo_path: String) -> R<org_engine::map_builds::MapBuildsView> {
    s.engine.map_builds_view(&org_id, &repo_path)
}

/// Ask a company agent to read a repo and draw its system design (`kind`
/// `system`) or one service's data flow (`service`, with its id and label).
/// Starts a hidden task on that agent; refused while the same map is building.
#[tauri::command]
pub fn rust_org_map_build_start(
    app: AppHandle,
    s: State<'_, OrgState>,
    org_id: Id,
    repo_path: String,
    agent_id: Id,
    kind: String,
    service_id: Option<String>,
    service_label: Option<String>,
) -> R<org_store::map_builds::MapBuild> {
    let kind = org_core::map_build::MapBuildKind::parse(&kind)
        .ok_or_else(|| org_core::OrgError::invalid("Unknown map kind"))?;
    let b = s.engine.build_map(&board(), &org_id, &repo_path, &agent_id, kind, service_id.as_deref(), service_label.as_deref())?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(b)
}

/// Redraw a drawn map from the agent's saved spec with the current layout
/// (a new revision; no agent run). Refused after a Canvas edit.
#[tauri::command]
pub fn rust_org_map_build_redraw(app: AppHandle, s: State<'_, OrgState>, org_id: Id, build_id: Id) -> R<org_store::map_builds::MapBuild> {
    let b = s.engine.redraw_map_build(&board(), &build_id)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(b)
}

// ─── Repo agents ─────────────────────────────────────────────────────────

/// The git repositories found in a project's folder, each with the repo agent
/// that owns it (`None` when free).
#[tauri::command]
pub fn rust_org_project_repos(s: State<'_, OrgState>, project_id: Id) -> R<org_engine::repo_agents::ProjectRepos> {
    Ok(s.engine.project_repos(&project_id)?)
}

/// Craft a repo agent for one repository of a project (hired and bound in one
/// step; optionally given its study task and resumed).
#[tauri::command]
pub fn rust_org_repo_agent_create(
    app: AppHandle,
    s: State<'_, OrgState>,
    input: org_engine::repo_agents::CreateRepoAgent,
) -> R<org_engine::repo_agents::RepoAgentView> {
    let org_id = input.org_id.clone();
    let view = s.engine.create_repo_agent(&board(), input)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(view)
}

/// An agent's repository, repo knowledge and how stale it is; `None` for an ordinary agent.
#[tauri::command]
pub fn rust_org_repo_agent(s: State<'_, OrgState>, agent_id: Id) -> R<Option<org_engine::repo_agents::RepoAgentView>> {
    Ok(s.engine.repo_agent_view(&agent_id)?)
}

/// Save a repo agent's knowledge as the Board (capped; stamped with the repo's commit).
#[tauri::command]
pub fn rust_org_repo_knowledge_save(
    app: AppHandle,
    s: State<'_, OrgState>,
    agent_id: Id,
    body: String,
) -> R<org_engine::repo_agents::RepoAgentView> {
    let view = s.engine.save_repo_knowledge(&board(), &agent_id, &body)?;
    changed(&app, OrgEvent::Agent(agent_id));
    Ok(view)
}

/// Give a repo agent its study (or re-study) task: read the repo, write the knowledge.
#[tauri::command]
pub fn rust_org_repo_agent_study(app: AppHandle, s: State<'_, OrgState>, agent_id: Id) -> R<org_core::Task> {
    let task = s.engine.study_repo(&board(), &agent_id)?;
    changed(&app, OrgEvent::Task(task.id.clone()));
    Ok(task)
}

// ─── Agent memory ────────────────────────────────────────────────────────

/// An agent's memory for its Memory tab: its folder
/// (`<app data>/org/memory/<org>/<agent>`) and each Markdown file in it
/// (repo knowledge for a repo agent, running notes for every agent). Edits made
/// to those files outside Kite are taken in first.
#[tauri::command]
pub fn rust_org_agent_memory(s: State<'_, OrgState>, agent_id: Id) -> R<org_engine::agent_memory::AgentMemory> {
    Ok(s.engine.agent_memory(&agent_id)?)
}

/// Save one of an agent's memories as the Board (capped; its file rewritten).
#[tauri::command]
pub fn rust_org_agent_memory_save(
    app: AppHandle,
    s: State<'_, OrgState>,
    agent_id: Id,
    kind: org_core::agent_memory::MemoryKind,
    body: String,
) -> R<org_engine::agent_memory::AgentMemory> {
    let view = s.engine.save_agent_memory(&board(), &agent_id, kind, &body)?;
    changed(&app, OrgEvent::Agent(agent_id));
    Ok(view)
}

/// Stop a map build: interrupts its run, or closes it if it hasn't started.
#[tauri::command]
pub async fn rust_org_map_build_stop(app: AppHandle, s: State<'_, OrgState>, org_id: Id, build_id: Id) -> R<()> {
    s.engine.stop_map_build(&board(), &build_id).await?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(())
}

/// Scan the org's repos and write each one's map into Kite's state folder.
/// Node-by-node onboarding tour from the latest Map scans.
#[tauri::command]
pub fn rust_org_map_tour(s: State<'_, OrgState>, org_id: Id) -> R<Vec<org_engine::tour::TourStop>> {
    org_engine::tour::build(&s.store, &org_id)
}

#[tauri::command]
pub async fn rust_org_map_scan(s: State<'_, OrgState>, org_id: Id) -> R<ScanReport> {
    s.engine.scan_map(&board(), &org_id).await
}

/// Give a part of the map to an agent, or clear it with `null`.
#[tauri::command]
pub fn rust_org_set_map_owner(s: State<'_, OrgState>, org_id: Id, repo_path: String, node_id: String, agent_id: Option<Id>) -> R<()> {
    s.engine.set_map_owner(&board(), &org_id, &repo_path, &node_id, agent_id.as_ref())
}

/// Goals as a tree, with task counts and where planning stands.
#[tauri::command]
pub fn rust_org_goal_rows(s: State<'_, OrgState>, org_id: Id) -> R<Vec<GoalRow>> {
    s.store.goal_rows(&org_id)
}

/// Give a goal's owner (or the lead) a task to plan it.
#[tauri::command]
pub fn rust_org_plan_goal(s: State<'_, OrgState>, goal_id: Id) -> R<Task> {
    s.engine.plan_goal(&board(), &goal_id)
}

/// Edit a plan under review. `expected_revision` is what the Board was looking at.
#[tauri::command]
pub fn rust_org_edit_plan(s: State<'_, OrgState>, approval_id: Id, items: Vec<PlanItem>, expected_revision: i64) -> R<Approval> {
    s.engine.edit_plan(&board(), &approval_id, items, expected_revision)
}

/// Approve or reject the plan revision that was read.
#[tauri::command]
pub async fn rust_org_decide_plan(s: State<'_, OrgState>, approval_id: Id, approve: bool, note: Option<String>, expected_revision: i64) -> R<Decided> {
    let decision = if approve { Decision::Approve } else { Decision::Reject };
    s.engine.decide_plan(&board(), &approval_id, decision, note.as_deref(), expected_revision).await
}

/// Ask the planner to rework a plan; it's woken with the note.
#[tauri::command]
pub fn rust_org_request_plan_changes(s: State<'_, OrgState>, approval_id: Id, note: String) -> R<Approval> {
    s.engine.request_plan_changes(&board(), &approval_id, &note)
}

/// The last day in numbers and a sentence, for Home.
/// The org's live snapshot for Brain's Assistant (M7): roster, work, inbox, spend and recent
/// Ledger rows, as Markdown the model can read. Read-only; no model is called here.
pub(crate) fn assistant_context(s: &OrgState, org_id: &Id) -> R<org_engine::assistant::OrgContext> {
    org_engine::assistant::context(&s.store, org_id)
}

#[tauri::command]
pub fn rust_org_brief(s: State<'_, OrgState>, org_id: Id) -> R<Brief> {
    s.store.brief_last_day(&org_id)
}

/// Agents whose record supports more autonomy, for the Board to accept or dismiss.
#[tauri::command]
pub fn rust_org_autonomy_suggestions(s: State<'_, OrgState>, org_id: Id) -> R<Vec<AutonomySuggestion>> {
    s.store.autonomy_suggestions(&org_id)
}

/// Don't suggest this level for this agent again.
#[tauri::command]
pub fn rust_org_dismiss_autonomy_suggestion(app: AppHandle, s: State<'_, OrgState>, agent_id: Id, to_level: u8) -> R<()> {
    s.store.dismiss_autonomy_suggestion(&board(), &agent_id, to_level)?;
    changed(&app, OrgEvent::Agent(agent_id));
    Ok(())
}

/// Run one Ask bar line: `@Name` to talk, `→ Name` for a task, otherwise ask the lead.
#[tauri::command]
pub async fn rust_org_ask(s: State<'_, OrgState>, org_id: Id, text: String) -> R<AskOutcome> {
    s.engine.ask(&board(), &org_id, &text).await
}

/// The person's conversations: every agent they can talk to, plus ended ones with history.
#[tauri::command]
pub fn rust_org_chats(s: State<'_, OrgState>, org_id: Id) -> R<Vec<ChatSummary>> {
    s.store.conversations(&board(), &org_id)
}

/// One conversation's page. Only the person's own.
#[tauri::command]
pub fn rust_org_chat_view(s: State<'_, OrgState>, agent_id: Id) -> R<ChatView> {
    s.store.conversation_view(&board(), &agent_id)
}

/// Send a message to an agent, or start a fresh session on `/new`.
#[tauri::command]
pub async fn rust_org_chat_send(s: State<'_, OrgState>, agent_id: Id, body: String) -> R<()> {
    s.engine.chat_send(&board(), &agent_id, &body).await
}

/// Create an ordinary task from a conversation, linked back to it.
#[tauri::command]
pub fn rust_org_chat_hand_off(s: State<'_, OrgState>, agent_id: Id, handoff: ChatHandoff) -> R<Task> {
    s.engine.chat_hand_off(&board(), &agent_id, handoff)
}

/// The Skills page: what agents can use, who may use each, what else is on this Mac.
#[tauri::command]
pub fn rust_org_skill_catalog(s: State<'_, OrgState>, org_id: Id) -> R<SkillCatalog> {
    s.engine.skill_catalog(&org_id)
}

/// Start a new email from a task through the company's Gmail channel (the
/// task's agent handles the replies); a repeat with the same content sends nothing new.
#[tauri::command]
pub async fn rust_org_start_email(s: State<'_, OrgState>, task_id: Id, to: String, subject: String, text: String) -> R<org_store::channels::StartedEmail> {
    let key = org_core::channels::email_key(&task_id, &to, &subject, &text);
    s.engine.start_email(&board(), &task_id, None, &to, &subject, &text, &key, None).await
}

/// The org's account pools, each with the agents bound to it.
#[tauri::command]
pub fn rust_org_account_pools(s: State<'_, OrgState>, org_id: Id) -> R<Vec<org_store::account_pools::AccountPool>> {
    s.engine.account_pools(&org_id)
}

/// Create an account pool (name, mode, threshold, member accounts with optional models).
#[tauri::command]
pub fn rust_org_create_account_pool(s: State<'_, OrgState>, org_id: Id, config: org_core::account_pools::PoolConfig) -> R<org_store::account_pools::AccountPool> {
    s.engine.create_account_pool(&board(), &org_id, config)
}

/// Replace a pool's settings.
#[tauri::command]
pub fn rust_org_update_account_pool(s: State<'_, OrgState>, pool_id: Id, config: org_core::account_pools::PoolConfig) -> R<org_store::account_pools::AccountPool> {
    s.engine.update_account_pool(&board(), &pool_id, config)
}

/// Delete a pool; its agents use their own account again.
#[tauri::command]
pub fn rust_org_delete_account_pool(s: State<'_, OrgState>, pool_id: Id) -> R<()> {
    s.engine.delete_account_pool(&board(), &pool_id)
}

/// Bind an agent to a pool (`None`: back to its own account).
#[tauri::command]
pub fn rust_org_set_agent_pool(s: State<'_, OrgState>, agent_id: Id, pool_id: Option<Id>) -> R<Option<org_store::account_pools::AccountPool>> {
    s.engine.set_agent_pool(&board(), &agent_id, pool_id.as_ref())
}

/// The org's git skill sources and the skills found in each.
#[tauri::command]
pub fn rust_org_skill_sources(s: State<'_, OrgState>, org_id: Id) -> R<Vec<org_engine::skill_sources::SkillSourceView>> {
    s.engine.skill_sources(&org_id)
}

/// Add a git repository (https, ssh, git@ or a local clone) as a skill source; clones it shallowly.
#[tauri::command]
pub async fn rust_org_add_skill_source(s: State<'_, OrgState>, org_id: Id, url: String, git_ref: Option<String>) -> R<org_engine::skill_sources::SkillSourceView> {
    s.engine.add_skill_source(&board(), &org_id, &url, git_ref.as_deref().unwrap_or("")).await
}

/// Fetch a source's branch; changed imported skills then offer an update in Skill Studio.
#[tauri::command]
pub async fn rust_org_refresh_skill_source(s: State<'_, OrgState>, source_id: Id) -> R<org_engine::skill_sources::SkillSourceView> {
    s.engine.refresh_skill_source(&board(), &source_id).await
}

/// Remove a source and its checkout (imported skills stay).
#[tauri::command]
pub fn rust_org_remove_skill_source(s: State<'_, OrgState>, source_id: Id) -> R<()> {
    s.engine.remove_skill_source(&board(), &source_id)
}

/// Copy a skill folder into the org's library. Unsafe content refuses the whole import.
#[tauri::command]
pub fn rust_org_import_skill(app: AppHandle, s: State<'_, OrgState>, org_id: Id, folder: String) -> R<LibrarySkill> {
    let skill = s.engine.import_skill(&board(), &org_id, std::path::Path::new(&folder))?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(skill)
}

/// Remove a library skill, its files and every selection of it.
#[tauri::command]
pub fn rust_org_remove_skill(app: AppHandle, s: State<'_, OrgState>, org_id: Id, skill_id: Id) -> R<()> {
    s.engine.remove_skill(&board(), &skill_id)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(())
}

/// Let an agent use every skill, or only selected ones. Applies from its next run.
#[tauri::command]
pub fn rust_org_set_agent_skill_mode(app: AppHandle, s: State<'_, OrgState>, agent_id: Id, mode: AgentSkillMode) -> R<AgentSkillPolicy> {
    let p = s.engine.set_agent_skill_mode(&board(), &agent_id, mode)?;
    changed(&app, OrgEvent::Agent(agent_id));
    Ok(p)
}

/// Turn one skill on or off for an agent. Applies from its next run.
#[tauri::command]
pub fn rust_org_set_agent_skill_enabled(app: AppHandle, s: State<'_, OrgState>, agent_id: Id, skill: String, enabled: bool) -> R<AgentSkillPolicy> {
    let p = s.engine.set_agent_skill_enabled(&board(), &agent_id, &skill, enabled)?;
    changed(&app, OrgEvent::Agent(agent_id));
    Ok(p)
}

/// Company secrets with where each is used. Never values.
#[tauri::command]
pub fn rust_org_secrets(s: State<'_, OrgState>, org_id: Id) -> R<Vec<Secret>> {
    s.store.secrets(&org_id)
}

/// Store a new company secret: the value goes to the Keychain, the name to SQLite.
#[tauri::command]
pub fn rust_org_create_secret(app: AppHandle, s: State<'_, OrgState>, org_id: Id, name: String, description: Option<String>, value: String) -> R<Secret> {
    let created = s.engine.create_secret(&board(), &org_id, &name, description.as_deref(), SecretValue::new(value)?)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(created)
}

/// Rename or re-describe a company secret.
#[tauri::command]
pub fn rust_org_update_secret(app: AppHandle, s: State<'_, OrgState>, secret_id: Id, name: String, description: Option<String>) -> R<Secret> {
    let updated = s.store.update_secret(&board(), &secret_id, &name, description.as_deref())?;
    changed(&app, OrgEvent::Org(updated.org_id.clone()));
    Ok(updated)
}

/// Replace a company secret's value; runs use it from their next start.
#[tauri::command]
pub fn rust_org_rotate_secret(app: AppHandle, s: State<'_, OrgState>, secret_id: Id, value: String) -> R<Secret> {
    let rotated = s.engine.rotate_secret(&board(), &secret_id, SecretValue::new(value)?)?;
    changed(&app, OrgEvent::Org(rotated.org_id.clone()));
    Ok(rotated)
}

/// Delete a company secret nothing uses, and its value.
#[tauri::command]
pub fn rust_org_delete_secret(app: AppHandle, s: State<'_, OrgState>, org_id: Id, secret_id: Id) -> R<()> {
    s.engine.delete_secret(&board(), &secret_id)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(())
}

/// Personal credentials this org asks for, with the Board's own state.
#[tauri::command]
pub fn rust_org_user_secret_definitions(s: State<'_, OrgState>, org_id: Id) -> R<Vec<UserSecretDefinition>> {
    s.store.user_secret_definitions(&board(), &org_id)
}

/// Declare a credential each person supplies themselves.
#[tauri::command]
pub fn rust_org_create_user_secret_definition(app: AppHandle, s: State<'_, OrgState>, org_id: Id, name: String, usage_guidance: Option<String>) -> R<Id> {
    let id = s.store.create_user_secret_definition(&board(), &org_id, &name, usage_guidance.as_deref())?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(id)
}

/// Delete a personal credential nothing uses, with its values.
#[tauri::command]
pub fn rust_org_delete_user_secret_definition(app: AppHandle, s: State<'_, OrgState>, org_id: Id, definition_id: Id) -> R<()> {
    s.engine.delete_user_secret_definition(&board(), &definition_id)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(())
}

/// Set or replace the Board's own value of a personal credential.
#[tauri::command]
pub fn rust_org_set_user_secret(app: AppHandle, s: State<'_, OrgState>, org_id: Id, definition_id: Id, value: String) -> R<()> {
    s.engine.set_user_secret(&board(), &definition_id, SecretValue::new(value)?)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(())
}

/// Remove the Board's own value of a personal credential.
#[tauri::command]
pub fn rust_org_clear_user_secret(app: AppHandle, s: State<'_, OrgState>, org_id: Id, definition_id: Id) -> R<()> {
    s.engine.clear_user_secret(&board(), &definition_id)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(())
}

/// What's bound to an agent's or project's runs.
#[tauri::command]
pub fn rust_org_secret_bindings(s: State<'_, OrgState>, target_type: BindingTarget, target_id: Id) -> R<Vec<Binding>> {
    s.store.secret_bindings(&board(), target_type, &target_id)
}

/// Put a secret in one environment variable of an agent's or project's runs.
#[tauri::command]
pub fn rust_org_bind_secret(app: AppHandle, s: State<'_, OrgState>, binding: NewBinding) -> R<Binding> {
    let org = binding.org_id.clone();
    let b = s.store.bind_secret(&board(), binding)?;
    changed(&app, OrgEvent::Org(org));
    Ok(b)
}

/// Remove a binding; the next run doesn't get that variable.
#[tauri::command]
pub fn rust_org_unbind_secret(app: AppHandle, s: State<'_, OrgState>, org_id: Id, binding_id: Id) -> R<()> {
    s.store.unbind_secret(&board(), &binding_id)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(())
}

/// An agent's API keys (metadata only).
#[tauri::command]
pub fn rust_org_agent_api_keys(s: State<'_, OrgState>, agent_id: Id) -> R<Vec<AgentApiKey>> {
    s.store.agent_api_keys(&agent_id)
}

/// Create a named API key. The reply holds the key; it can't be read again.
#[tauri::command]
pub fn rust_org_create_agent_api_key(app: AppHandle, s: State<'_, OrgState>, agent_id: Id, name: String) -> R<CreatedApiKey> {
    let created = s.engine.create_api_key(&board(), &agent_id, &name)?;
    changed(&app, OrgEvent::Agent(agent_id));
    Ok(created)
}

/// Revoke an API key for good.
#[tauri::command]
pub fn rust_org_revoke_agent_api_key(app: AppHandle, s: State<'_, OrgState>, key_id: Id) -> R<AgentApiKey> {
    let key = s.store.revoke_agent_api_key(&board(), &key_id)?;
    changed(&app, OrgEvent::Agent(key.agent_id.clone()));
    Ok(key)
}

/// The window is listening for `org:notification`: returns what was held since launch
/// (oldest first) and emits live from now on. Called once by the toaster after it
/// subscribes; a second call (a reload) returns nothing.
#[tauri::command]
pub fn rust_org_notifications_ready() -> Vec<org_core::notify::Notification> {
    let Some(sink) = SINK.get() else { return Vec::new() };
    sink.held.lock().unwrap_or_else(|p| p.into_inner()).take().unwrap_or_default()
}

/// Does this agent chat belong to an org run? (Its result is announced by `org:notification`, not the chat toast.)
#[tauri::command]
pub fn rust_org_is_run_chat(s: State<'_, OrgState>, chat_id: String) -> R<bool> {
    Ok(s.store.run_by_chat(&chat_id)?.is_some())
}

/// Search the org: text plus operators (`assignee:me`, `is:open`, `updated:>7d`…).
#[tauri::command]
pub fn rust_org_search(s: State<'_, OrgState>, query: SearchQuery) -> R<SearchResults> {
    s.store.search(&query)
}

/// The Company sidebar as the Board arranged it for this org.
#[tauri::command]
pub fn rust_org_sidebar_prefs(s: State<'_, OrgState>, org_id: Id) -> R<SidebarPrefs> {
    s.store.sidebar_prefs(&board(), &org_id)
}

/// Move a sidebar section or collapse a group; returns the new arrangement.
#[tauri::command]
pub fn rust_org_update_sidebar(app: AppHandle, s: State<'_, OrgState>, org_id: Id, change: SidebarChange) -> R<SidebarPrefs> {
    let p = s.store.update_sidebar(&board(), &org_id, &change)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(p)
}

/// Work → Tasks: the saved arrangement applied, names resolved, timeline laid out.
#[tauri::command]
pub fn rust_org_task_view(s: State<'_, OrgState>, org_id: Id, filter: TaskViewFilter) -> R<TaskView> {
    s.store.task_view(&board(), &org_id, &filter)
}

/// Save how Work → Tasks is arranged (layout, columns, sort, grouping, finished work).
#[tauri::command]
pub fn rust_org_set_task_view_prefs(app: AppHandle, s: State<'_, OrgState>, org_id: Id, prefs: TaskViewPrefs) -> R<TaskViewPrefs> {
    let p = s.store.set_task_view_prefs(&board(), &org_id, prefs)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(p)
}

/// Work → Sprints: every sprint in the company with derived progress.
#[tauri::command]
pub fn rust_org_sprints(s: State<'_, OrgState>, org_id: Id) -> R<Vec<SprintProgress>> {
    s.store.sprint_progresses(&org_id)
}

/// One sprint with its counts, spend and burndown.
#[tauri::command]
pub fn rust_org_sprint(s: State<'_, OrgState>, sprint_id: Id) -> R<SprintProgress> {
    s.store.sprint_progress(&sprint_id)
}

/// Create a planned sprint (a blank name becomes "Sprint N").
#[tauri::command]
pub fn rust_org_create_sprint(app: AppHandle, s: State<'_, OrgState>, sprint: NewSprint) -> R<Sprint> {
    let created = s.store.create_sprint(&board(), sprint)?;
    changed(&app, OrgEvent::Org(created.org_id.clone()));
    Ok(created)
}

/// Change a planned or active sprint (active sprints keep their first day).
#[tauri::command]
pub fn rust_org_update_sprint(app: AppHandle, s: State<'_, OrgState>, sprint_id: Id, patch: SprintPatch) -> R<Sprint> {
    let sprint = s.store.update_sprint(&board(), &sprint_id, patch)?;
    changed(&app, OrgEvent::Org(sprint.org_id.clone()));
    Ok(sprint)
}

/// Start a planned sprint; only one sprint per company is active.
#[tauri::command]
pub fn rust_org_start_sprint(app: AppHandle, s: State<'_, OrgState>, sprint_id: Id) -> R<Sprint> {
    let sprint = s.store.start_sprint(&board(), &sprint_id)?;
    changed(&app, OrgEvent::Org(sprint.org_id.clone()));
    Ok(sprint)
}

/// Close a running sprint, carrying unfinished work into `carryover_to` or none.
#[tauri::command]
pub fn rust_org_complete_sprint(app: AppHandle, s: State<'_, OrgState>, sprint_id: Id, carryover_to: Option<Id>) -> R<Sprint> {
    let sprint = s.store.complete_sprint(&board(), &sprint_id, carryover_to.as_ref())?;
    changed(&app, OrgEvent::Org(sprint.org_id.clone()));
    Ok(sprint)
}

/// Cancel a planned or running sprint; its tasks leave it.
#[tauri::command]
pub fn rust_org_cancel_sprint(app: AppHandle, s: State<'_, OrgState>, sprint_id: Id) -> R<Sprint> {
    let sprint = s.store.cancel_sprint(&board(), &sprint_id)?;
    changed(&app, OrgEvent::Org(sprint.org_id.clone()));
    Ok(sprint)
}

/// Delete a sprint that never ran or was cancelled; returns the tasks released.
#[tauri::command]
pub fn rust_org_delete_sprint(app: AppHandle, s: State<'_, OrgState>, sprint_id: Id) -> R<usize> {
    let org_id = s.store.sprint(&sprint_id)?.org_id;
    let released = s.store.delete_sprint(&board(), &sprint_id)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(released)
}

/// Commit tasks to a sprint (planning only; no task status changes).
#[tauri::command]
pub fn rust_org_add_tasks_to_sprint(app: AppHandle, s: State<'_, OrgState>, sprint_id: Id, task_ids: Vec<Id>) -> R<usize> {
    let org_id = s.store.sprint(&sprint_id)?.org_id;
    let added = s.store.add_tasks_to_sprint(&board(), &sprint_id, &task_ids)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(added)
}

/// Take tasks out of their sprint; refused for a closed sprint.
#[tauri::command]
pub fn rust_org_remove_tasks_from_sprint(app: AppHandle, s: State<'_, OrgState>, org_id: Id, task_ids: Vec<Id>) -> R<usize> {
    let removed = s.store.remove_tasks_from_sprint(&board(), &org_id, &task_ids)?;
    changed(&app, OrgEvent::Org(org_id));
    Ok(removed)
}

/// Ask the sprint's goal owner (or the lead) to plan it. Its approved tasks
/// land in this sprint. Returns the planning task so the app can open it.
#[tauri::command]
pub fn rust_org_plan_sprint(app: AppHandle, s: State<'_, OrgState>, sprint_id: Id) -> R<Task> {
    let task = s.engine.plan_sprint(&board(), &sprint_id)?;
    changed(&app, OrgEvent::Task(task.id.clone()));
    Ok(task)
}

/// Can agents branch from this folder? (exists, git repository, has a commit)
#[tauri::command]
pub fn rust_org_check_repo(path: String) -> R<()> {
    org_engine::git::check_repo(std::path::Path::new(&path)).map_err(OrgError::invalid)
}

/// The secret vault: the OS Keychain in release builds. A debug build uses
/// `<org dir>/dev-vault.json` instead (unless `KITE_KEYCHAIN=1`), because each
/// rebuild changes the unsigned binary's signature and macOS would ask for the
/// login password again on every start.
fn org_vault(dir: &std::path::Path) -> Arc<dyn org_engine::ports::SecretVault> {
    if cfg!(debug_assertions) && std::env::var("KITE_KEYCHAIN").as_deref() != Ok("1") {
        Arc::new(org_connect::FileVault::new(dir.join("dev-vault.json")))
    } else {
        Arc::new(org_connect::KeychainVault::default())
    }
}
