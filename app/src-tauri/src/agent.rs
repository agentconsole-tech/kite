//! Tauri bindings for the `agent` crates (`../../agent`) — the engines
//! behind the Dashboard / Agents / Connectors sections.
//!
//! Same rule as `org.rs`: every command is a one-line delegate, no
//! logic lives here. The only extra job is lifecycle — [`init`] opens the
//! store and supervisor under the app data dir at startup, and
//! [`shutdown`] kills every agent child process tree on exit.
//!
//! Streaming: `agent-runtime` reports through [`TauriSink`], which emits
//! `agent:turn` (a whole render-ready `Turn`, ≤ ~30/s while streaming),
//! `agent:chat` (a `Chat` whose status/title/session changed) and
//! `agent:queue` (`{ chatId, queued }`). Terminals emit `agent:term-output`
//! (`{ id, data }`) and `agent:term-exit` (`{ id, code }`), id = chat id.

use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{
    Account, AgentRow, AgentSettings, Chat, ChatCounts, ChatScope, OpenTabs, PermissionMode, Project, QuotaSnapshot,
    Recurrence, Schedule, ScheduleInput, ScheduleRun, StatsPeriod, Turn, UsageStats, UserInput,
};
use agent_providers::ProviderStatus;
use agent_core::ProviderOptions;
use agent_runtime::{AgentRuntime, RuntimeSink, SendOutcome};
use agent_store::AgentStore;
use agent_supervisor::{ResourceUsage, Supervisor};
use agent_terminal::{OpenedTerminal, ShellSpec, TerminalManager, TerminalSink};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

/// Everything the agent commands share, `.manage()`d once in [`init`].
pub struct AgentState {
    pub(crate) store: Arc<AgentStore>,
    pub(crate) supervisor: Supervisor,
    pub(crate) runtime: Arc<AgentRuntime>,
    terminals: TerminalManager,
    db_path: PathBuf,
    /// Leftover child process trees from a crashed previous run that the
    /// supervisor killed on this launch — surfaced by `rust_agent_ping`.
    orphans_cleaned: usize,
}

/// Open `<app data>/agent/agent.sqlite3` and the supervisor (cleaning up
/// orphans recorded in `<app data>/agent/children.json`).
pub fn init(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let dir = app.path().app_data_dir()?.join("agent");
    let db_path = dir.join("agent.sqlite3");
    let store = Arc::new(AgentStore::open(&db_path)?);
    let (supervisor, orphans_cleaned) = Supervisor::new(Some(dir.join("children.json")));
    let runtime = AgentRuntime::with_accounts_root(
        store.clone(),
        supervisor.clone(),
        Arc::new(TauriSink(app.clone())),
        Some(dir.join("accounts")),
    );
    let terminals = TerminalManager::new(supervisor.clone(), Arc::new(TauriSink(app.clone())));
    // Housekeeping only (idle warm processes). Schedules no longer fire:
    // the Scheduler page was removed and Company → Routines replaces it.
    let housekeeping = runtime.clone();
    tauri::async_runtime::spawn(async move {
        let _ = housekeeping.start_housekeeping().await;
    });
    app.manage(AgentState { store, supervisor, runtime, terminals, db_path, orphans_cleaned });
    Ok(())
}

/// Forwards runtime updates to the webview.
struct TauriSink(AppHandle);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct QueuePayload<'a> {
    chat_id: &'a str,
    queued: usize,
}

impl RuntimeSink for TauriSink {
    fn turn_updated(&self, turn: &Turn) {
        let _ = self.0.emit("agent:turn", turn);
        // Finished turns of org runs move their task (see org.rs).
        crate::org::on_turn(turn);
    }
    fn chat_updated(&self, chat: &Chat) {
        let _ = self.0.emit("agent:chat", chat);
    }
    fn queue_changed(&self, chat_id: &str, queued: usize) {
        let _ = self.0.emit("agent:queue", QueuePayload { chat_id, queued });
    }
    fn usage_changed(&self) {
        let _ = self.0.emit("agent:usage", ());
    }
    fn quota_alert(&self, snapshot: &QuotaSnapshot) {
        let _ = self.0.emit("agent:quota-alert", snapshot);
    }
    fn schedules_changed(&self) {
        let _ = self.0.emit("agent:schedules", ());
    }
    fn schedule_finished(&self, run: &ScheduleRun) {
        let _ = self.0.emit("agent:schedule-finished", run);
    }
    fn scheduler_paused(&self, battery_percent: u8) {
        let _ = self.0.emit("agent:scheduler-paused", battery_percent);
    }
}

#[derive(Clone, Serialize)]
struct TermOutput<'a> {
    id: &'a str,
    data: &'a str,
}

#[derive(Clone, Serialize)]
struct TermExit<'a> {
    id: &'a str,
    code: Option<u32>,
}

impl TerminalSink for TauriSink {
    fn output(&self, id: &str, data: &str) {
        let _ = self.0.emit("agent:term-output", TermOutput { id, data });
    }
    fn exited(&self, id: &str, code: Option<u32>) {
        let _ = self.0.emit("agent:term-exit", TermExit { id, code });
    }
}

/// Kill every agent child process tree. Called from the app's exit event.
pub fn shutdown(app: &AppHandle) {
    if let Some(state) = app.try_state::<AgentState>() {
        state.supervisor.kill_all_blocking();
    }
}

// ─── Health ──────────────────────────────────────────────────────────────────

/// Round-trip check for the agent workspace (PLAN 1.c's `system.ping`).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPing {
    schema_version: i64,
    db_path: String,
    live_children: usize,
    orphans_cleaned: usize,
}

#[tauri::command]
pub fn rust_agent_ping(state: State<'_, AgentState>) -> Result<AgentPing, String> {
    Ok(AgentPing {
        schema_version: state.store.schema_version().map_err(|e| e.to_string())?,
        db_path: state.db_path.display().to_string(),
        live_children: state.supervisor.list().len(),
        orphans_cleaned: state.orphans_cleaned,
    })
}

// ─── Projects ────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn rust_agent_list_projects(state: State<'_, AgentState>) -> Result<Vec<Project>, String> {
    state.store.list_projects().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_add_project(
    state: State<'_, AgentState>,
    path: String,
    name: Option<String>,
) -> Result<Project, String> {
    state.store.add_project(&path, name.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_rename_project(state: State<'_, AgentState>, id: String, name: String) -> Result<Project, String> {
    state.store.rename_project(&id, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_remove_project(state: State<'_, AgentState>, id: String) -> Result<(), String> {
    state.store.remove_project(&id).map_err(|e| e.to_string())
}

// ─── Chats ───────────────────────────────────────────────────────────────────

#[tauri::command]
/// Sidebar list for a filter: `{kind:'project', projectId}` | `{kind:'active'}` | `{kind:'all'}`.
pub fn rust_agent_list_chats(state: State<'_, AgentState>, scope: ChatScope) -> Result<Vec<Chat>, String> {
    state.store.list_chats_in(&scope).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_get_chat(state: State<'_, AgentState>, chat_id: String) -> Result<Chat, String> {
    state.store.get_chat(&chat_id).map_err(|e| e.to_string())
}

/// Chats whose title matches — the ⌘K palette's agent results.
#[tauri::command]
pub fn rust_agent_search_chats(state: State<'_, AgentState>, query: String, limit: Option<usize>) -> Result<Vec<Chat>, String> {
    state.store.search_chats(&query, limit.unwrap_or(8)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_get_settings(state: State<'_, AgentState>) -> Result<AgentSettings, String> {
    state.store.agent_settings().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_set_settings(state: State<'_, AgentState>, settings: AgentSettings) -> Result<AgentSettings, String> {
    state.store.set_agent_settings(&settings).map_err(|e| e.to_string())
}

/// Status counts for the sidebar's `Active (n)` and the Dashboard tiles.
#[tauri::command]
pub fn rust_agent_chat_counts(state: State<'_, AgentState>) -> Result<ChatCounts, String> {
    state.store.chat_counts().map_err(|e| e.to_string())
}

/// Open tabs, restored on launch (cleaned up in agent-store).
#[tauri::command]
pub fn rust_agent_get_tabs(state: State<'_, AgentState>) -> Result<OpenTabs, String> {
    state.store.open_tabs().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_set_tabs(
    state: State<'_, AgentState>,
    chat_ids: Vec<String>,
    active_chat_id: Option<String>,
) -> Result<OpenTabs, String> {
    state.store.set_open_tabs(&chat_ids, active_chat_id.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_create_chat(
    state: State<'_, AgentState>,
    project_id: String,
    provider: Option<String>,
) -> Result<Chat, String> {
    state
        .store
        .create_chat(&project_id, provider.as_deref().unwrap_or(agent_runtime::DEFAULT_PROVIDER))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_rename_chat(state: State<'_, AgentState>, id: String, title: String) -> Result<Chat, String> {
    state.store.rename_chat(&id, &title).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_archive_chat(state: State<'_, AgentState>, id: String, archived: bool) -> Result<Chat, String> {
    state.store.set_chat_archived(&id, archived).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_delete_chat(state: State<'_, AgentState>, id: String) -> Result<(), String> {
    state.store.delete_chat(&id).map_err(|e| e.to_string())
}

// ─── Turns ───────────────────────────────────────────────────────────────────

/// One agent CLI Kite has an adapter for, as a picker sees it. No detection:
/// the registry is in-memory, so this is instant.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    id: &'static str,
    name: &'static str,
    /// False for an adapter that hasn't been run against its real CLI yet.
    verified: bool,
}

/// Every provider Kite knows, in picker order. Used by harness selectors.
#[tauri::command]
pub fn rust_agent_providers() -> Vec<ProviderInfo> {
    agent_providers::registry()
        .into_iter()
        .map(|p| ProviderInfo { id: p.id(), name: p.name(), verified: p.verified() })
        .collect()
}

/// Is a provider's CLI installed (default Claude Code)? `refresh` re-detects.
#[tauri::command]
pub async fn rust_agent_provider_status(
    state: State<'_, AgentState>,
    provider: Option<String>,
    refresh: Option<bool>,
) -> Result<ProviderStatus, String> {
    let id = provider.unwrap_or_else(|| agent_runtime::DEFAULT_PROVIDER.to_string());
    Ok(state.runtime.provider_status(&id, refresh.unwrap_or(false)).await)
}

#[tauri::command]
pub fn rust_agent_list_turns(state: State<'_, AgentState>, chat_id: String) -> Result<Vec<Turn>, String> {
    state.store.list_turns(&chat_id).map_err(|e| e.to_string())
}

/// Start a turn, queue it, or (Send right away) stop the current one and
/// run it next. `input = { text, attachments: [absolute paths] }`.
#[tauri::command]
pub async fn rust_agent_send(state: State<'_, AgentState>, chat_id: String, input: UserInput) -> Result<SendOutcome, String> {
    state.runtime.send(&chat_id, input).await
}

/// Stop the running turn and drop the queue.
#[tauri::command]
pub async fn rust_agent_interrupt(state: State<'_, AgentState>, chat_id: String) -> Result<(), String> {
    state.runtime.interrupt(&chat_id).await;
    Ok(())
}

#[tauri::command]
pub fn rust_agent_queued(state: State<'_, AgentState>, chat_id: String) -> usize {
    state.runtime.queued(&chat_id)
}

#[tauri::command]
pub fn rust_agent_set_permission_mode(state: State<'_, AgentState>, chat_id: String, mode: PermissionMode) -> Result<Chat, String> {
    state.store.set_chat_permission_mode(&chat_id, mode).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_set_model(state: State<'_, AgentState>, chat_id: String, model: Option<String>) -> Result<Chat, String> {
    state.store.set_chat_model(&chat_id, model.as_deref()).map_err(|e| e.to_string())
}

// ─── Terminal pane ───────────────────────────────────────────────────────────

/// Open (or reattach to) the terminal for a chat, running the user's login
/// shell in the chat's project folder (home for the Default project).
#[tauri::command]
pub fn rust_agent_term_open(state: State<'_, AgentState>, chat_id: String, cols: u16, rows: u16) -> Result<OpenedTerminal, String> {
    let chat = state.store.get_chat(&chat_id).map_err(|e| e.to_string())?;
    let project = state.store.get_project(&chat.project_id).map_err(|e| e.to_string())?;
    let cwd = project
        .path
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/"));
    state.terminals.open(&chat_id, &cwd, &ShellSpec::login(), cols, rows)
}

#[tauri::command]
pub fn rust_agent_term_write(state: State<'_, AgentState>, chat_id: String, data: String) -> Result<(), String> {
    state.terminals.write(&chat_id, &data)
}

#[tauri::command]
pub fn rust_agent_term_resize(state: State<'_, AgentState>, chat_id: String, cols: u16, rows: u16) -> Result<(), String> {
    state.terminals.resize(&chat_id, cols, rows)
}

/// Kill the chat's shell (and anything it started). No-op if none.
#[tauri::command]
pub async fn rust_agent_term_close(state: State<'_, AgentState>, chat_id: String) -> Result<(), String> {
    state.terminals.close(&chat_id).await;
    Ok(())
}

// ─── Accounts (PLAN 4.a) ─────────────────────────────────────────────────────

#[tauri::command]
pub fn rust_agent_list_accounts(state: State<'_, AgentState>) -> Result<Vec<Account>, String> {
    state.store.list_accounts().map_err(|e| e.to_string())
}

/// New, signed-out account; follow with `rust_agent_account_login_open`.
#[tauri::command]
pub fn rust_agent_add_account(state: State<'_, AgentState>, label: String) -> Result<Account, String> {
    state.runtime.add_account(&label)
}

#[tauri::command]
pub fn rust_agent_rename_account(state: State<'_, AgentState>, id: String, label: String) -> Result<Account, String> {
    state.store.rename_account(&id, &label).map_err(|e| e.to_string())
}

/// Re-read email / plan / signed-in state from `claude auth status`.
#[tauri::command]
pub async fn rust_agent_refresh_account(state: State<'_, AgentState>, id: String) -> Result<Account, String> {
    state.runtime.refresh_account(&id).await
}

#[tauri::command]
pub async fn rust_agent_remove_account(state: State<'_, AgentState>, id: String) -> Result<(), String> {
    state.runtime.remove_account(&id).await
}

/// Open a terminal sheet running `claude auth login` for an account. The
/// terminal id is `login:<accountId>` (use term_write/resize/close with it).
#[tauri::command]
pub async fn rust_agent_account_login_open(
    state: State<'_, AgentState>,
    account_id: String,
    cols: u16,
    rows: u16,
) -> Result<OpenedTerminal, String> {
    let (program, args, env) = state.runtime.login_command(&account_id).await?;
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    state.terminals.open(&format!("login:{account_id}"), &home, &ShellSpec { program, args, env }, cols, rows)
}

#[tauri::command]
pub fn rust_agent_set_chat_account(state: State<'_, AgentState>, chat_id: String, account_id: String) -> Result<Chat, String> {
    state.store.set_chat_account(&chat_id, &account_id).map_err(|e| e.to_string())
}

// ─── Dashboard (PLAN 4.b–4.f) ────────────────────────────────────────────────

/// The user looked at this chat's answer.
#[tauri::command]
pub fn rust_agent_mark_read(state: State<'_, AgentState>, chat_id: String) -> Result<Chat, String> {
    state.store.set_chat_unread(&chat_id, false).map_err(|e| e.to_string())
}

/// `period`: "week" | "month" | "all"; `accountId` null = all accounts.
#[tauri::command]
pub fn rust_agent_usage_stats(
    state: State<'_, AgentState>,
    period: StatsPeriod,
    account_id: Option<String>,
) -> Result<UsageStats, String> {
    let today = chrono::Local::now().date_naive();
    state.store.usage_stats(period, account_id.as_deref(), today).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_quotas(state: State<'_, AgentState>) -> Result<Vec<QuotaSnapshot>, String> {
    state.store.list_quotas().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_agent_rows(state: State<'_, AgentState>, limit: Option<usize>) -> Result<Vec<AgentRow>, String> {
    state.store.agent_rows(limit.unwrap_or(20)).map_err(|e| e.to_string())
}

/// Memory chip + background tasks chip (PLAN 4.e). `ps` runs off the main thread.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resources {
    usage: ResourceUsage,
    tasks: Vec<agent_supervisor::ChildInfo>,
}

#[tauri::command]
pub async fn rust_agent_resources(state: State<'_, AgentState>) -> Result<Resources, String> {
    let sup = state.supervisor.clone();
    let usage = tauri::async_runtime::spawn_blocking(move || sup.resource_usage()).await.map_err(|e| e.to_string())?;
    Ok(Resources { usage, tasks: state.supervisor.list() })
}

// ─── Scheduler (PLAN Phase 5) ────────────────────────────────────────────────

#[tauri::command]
pub fn rust_agent_list_schedules(state: State<'_, AgentState>) -> Result<Vec<Schedule>, String> {
    state.store.list_schedules().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_create_schedule(state: State<'_, AgentState>, input: ScheduleInput) -> Result<Schedule, String> {
    let s = state.store.create_schedule(&input).map_err(|e| e.to_string())?;
    Ok(s)
}

#[tauri::command]
pub fn rust_agent_update_schedule(state: State<'_, AgentState>, id: String, input: ScheduleInput) -> Result<Schedule, String> {
    state.store.update_schedule(&id, &input).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_set_schedule_enabled(state: State<'_, AgentState>, id: String, enabled: bool) -> Result<Schedule, String> {
    state.store.set_schedule_enabled(&id, enabled).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_delete_schedule(state: State<'_, AgentState>, id: String) -> Result<(), String> {
    state.store.delete_schedule(&id).map_err(|e| e.to_string())
}

/// Run once now without moving the schedule (History shows it as manual).
#[tauri::command]
pub async fn rust_agent_run_schedule_now(state: State<'_, AgentState>, id: String) -> Result<ScheduleRun, String> {
    state.runtime.run_schedule_now(&id).await
}

/// Run history, newest first; `scheduleId` null = all schedules.
#[tauri::command]
pub fn rust_agent_list_runs(state: State<'_, AgentState>, schedule_id: Option<String>, limit: Option<usize>) -> Result<Vec<ScheduleRun>, String> {
    state.store.list_runs(schedule_id.as_deref(), limit.unwrap_or(100)).map_err(|e| e.to_string())
}

/// The next few fire times for a recurrence (the form's live preview).
/// Computed here so DST / local-time rules live in one place.
#[tauri::command]
pub fn rust_agent_preview_schedule(recurrence: Recurrence, count: Option<usize>) -> Result<Vec<chrono::DateTime<chrono::Utc>>, String> {
    recurrence.validate()?;
    let now = chrono::Utc::now();
    let mut out = Vec::new();
    let mut after = now;
    for _ in 0..count.unwrap_or(3) {
        match recurrence.next_after(after, out.last().copied().unwrap_or(now)) {
            Some(t) => {
                out.push(t);
                after = t;
            }
            None => break,
        }
    }
    Ok(out)
}

// ─── Model · effort · plan (PLAN 6.a) ────────────────────────────────────────

/// Models and effort levels a provider offers (the composer's pickers).
#[tauri::command]
pub async fn rust_agent_provider_options(provider: Option<String>) -> Result<ProviderOptions, String> {
    let id = provider.unwrap_or_else(|| agent_runtime::DEFAULT_PROVIDER.to_string());
    // OpenCode reads its model catalog from the CLI; keep that off the UI thread.
    tauri::async_runtime::spawn_blocking(move || {
        agent_providers::get(&id).map(|p| p.options()).ok_or_else(|| format!("Unknown provider: {id}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `effort` null = the CLI default.
#[tauri::command]
pub fn rust_agent_set_effort(state: State<'_, AgentState>, chat_id: String, effort: Option<String>) -> Result<Chat, String> {
    state.store.set_chat_effort(&chat_id, effort.as_deref()).map_err(|e| e.to_string())
}

/// Approve the latest plan: switch to Accept edits and have the agent build it.
#[tauri::command]
pub async fn rust_agent_approve_plan(state: State<'_, AgentState>, chat_id: String) -> Result<SendOutcome, String> {
    state.runtime.approve_plan(&chat_id).await
}

// ─── Skills (PLAN 6.f) ───────────────────────────────────────────────────────
// Native Claude Code skills: global `<config dir>/skills`, project
// `<project>/.claude/skills`, plus the CLI's own reported built-ins.

#[tauri::command]
pub fn rust_agent_list_skills(
    state: State<'_, AgentState>,
    project_id: String,
    account_id: Option<String>,
) -> Result<Vec<agent_skills::Skill>, String> {
    let account = account_id.unwrap_or_else(|| agent_core::DEFAULT_ACCOUNT_ID.to_string());
    Ok(state.runtime.list_skills(&project_id, &account))
}

#[tauri::command]
pub fn rust_agent_save_skill(
    state: State<'_, AgentState>,
    scope: agent_skills::SkillScope,
    project_id: String,
    account_id: Option<String>,
    name: String,
    description: String,
    body: String,
) -> Result<agent_skills::Skill, String> {
    let account = account_id.unwrap_or_else(|| agent_core::DEFAULT_ACCOUNT_ID.to_string());
    state.runtime.save_skill(scope, &project_id, &account, &name, &description, &body)
}

#[tauri::command]
pub fn rust_agent_delete_skill(
    state: State<'_, AgentState>,
    scope: agent_skills::SkillScope,
    project_id: String,
    account_id: Option<String>,
    name: String,
) -> Result<(), String> {
    let account = account_id.unwrap_or_else(|| agent_core::DEFAULT_ACCOUNT_ID.to_string());
    state.runtime.delete_skill(scope, &project_id, &account, &name)
}

/// Suggestion chips for the composer draft (≤ 2 matching skills).
#[tauri::command]
pub fn rust_agent_suggest_skills(state: State<'_, AgentState>, chat_id: String, text: String) -> Result<Vec<agent_skills::Skill>, String> {
    let chat = state.store.get_chat(&chat_id).map_err(|e| e.to_string())?;
    Ok(state.runtime.suggest_skills(&chat.project_id, &chat.account_id, &text))
}

/// Pre-start the chat's next turn process (6.d warm pool) — called when a
/// chat gets focus. Returns whether a warm process is ready.
#[tauri::command]
pub async fn rust_agent_prewarm(state: State<'_, AgentState>, chat_id: String) -> Result<bool, String> {
    Ok(state.runtime.prewarm(&chat_id).await)
}

// ─── Memory (PLAN 6.e) ───────────────────────────────────────────────────────

/// Review list; with `query`, full-text prefix search.
#[tauri::command]
pub fn rust_agent_list_memories(state: State<'_, AgentState>, query: Option<String>) -> Result<Vec<agent_core::Memory>, String> {
    state.store.list_memories(query.as_deref()).map_err(|e| e.to_string())
}

/// `projectId` null = remember for every project.
#[tauri::command]
pub fn rust_agent_add_memory(state: State<'_, AgentState>, project_id: Option<String>, text: String) -> Result<agent_core::Memory, String> {
    state.store.add_memory(project_id.as_deref(), &text).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_update_memory(state: State<'_, AgentState>, id: String, text: String, pinned: bool) -> Result<agent_core::Memory, String> {
    state.store.update_memory(&id, &text, pinned).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rust_agent_delete_memory(state: State<'_, AgentState>, id: String) -> Result<(), String> {
    state.store.delete_memory(&id).map_err(|e| e.to_string())
}
