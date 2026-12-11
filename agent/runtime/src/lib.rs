//! # agent-runtime
//!
//! Runs agent turns: the piece that ties `agent-store` (what's saved),
//! `agent-providers` (how to talk to a CLI) and `agent-supervisor` (the
//! processes) together, and pushes render-ready updates to the host
//! through [`RuntimeSink`].
//!
//! ## Model: one loop per busy chat
//! [`AgentRuntime::send`] on an idle chat starts a task that runs that
//! prompt's turn, then keeps popping the chat's **queue** (prompts sent
//! while it was busy — PLAN 2.d) until it's empty, then exits. "Is this
//! chat busy" and "what's queued" live under one mutex, so a prompt can
//! never slip between "queue empty" and "loop exited" and get stranded.
//!
//! ## A turn
//! begin turn in the store (prompt saved first, so a crash keeps it) →
//! auto-title → spawn the CLI via the supervisor → write the prompt to
//! stdin → fold each stdout line into the turn ([`fold::TurnBuilder`]) →
//! push snapshots at most every [`EMIT_EVERY`], and persist whenever a
//! block is added → on exit, settle status/error and save.
//!
//! ## Stop
//! [`AgentRuntime::interrupt`] clears the queue and kills the turn's whole
//! process tree; the fold marks it `Interrupted`. If Stop lands while the
//! process is still being spawned, a flag makes the turn kill itself as
//! soon as it has a pid.

pub mod fold;
pub mod scheduler;
pub mod warm;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_core::{
    Account, AgentEvent, Chat, ChatStatus, QuotaSnapshot, RunStatus, ScheduleRun, Turn, TurnStatus,
    UserInput,
};
use agent_providers::ProviderStatus;
use agent_providers::{AgentProvider, CliEnv};
use agent_store::AgentStore;
use agent_supervisor::{ExitReason, Stream, Supervisor};
use serde::Serialize;
use tokio::io::AsyncWriteExt;

use fold::TurnBuilder;

/// Minimum gap between streaming snapshots of one turn (~30 fps). Text
/// deltas arrive far faster than a UI needs to repaint.
pub const EMIT_EVERY: Duration = Duration::from_millis(33);

/// Lines of stderr kept to explain a crashed turn.
const STDERR_TAIL_LINES: usize = 12;

/// Where the runtime reports changes. The app implements it by emitting
/// Tauri events; tests collect into a Vec.
pub trait RuntimeSink: Send + Sync + 'static {
    /// A turn changed (streaming progress or final state).
    fn turn_updated(&self, turn: &Turn);
    /// A chat's metadata changed (status, title, session).
    fn chat_updated(&self, chat: &Chat);
    /// Number of prompts waiting behind the running turn changed.
    fn queue_changed(&self, chat_id: &str, queued: usize);
    /// Usage or quota numbers changed (a turn finished, a rate-limit event
    /// arrived) — Dashboard should re-read its stats.
    fn usage_changed(&self) {}
    /// An account's quota window just crossed [`QUOTA_NUDGE_AT`] (PRD US-6).
    fn quota_alert(&self, _snapshot: &QuotaSnapshot) {}
    /// Schedules or their run history changed.
    fn schedules_changed(&self) {}
    /// A scheduled run finished (done or failed) — for notifications.
    fn schedule_finished(&self, _run: &ScheduleRun) {}
    /// Scheduled runs are paused: battery below the threshold (SC-6).
    fn scheduler_paused(&self, _battery_percent: u8) {}
}

/// Utilization at which the user is nudged that a limit is near (US-6).
pub const QUOTA_NUDGE_AT: f64 = 0.8;

/// Result of [`AgentRuntime::send`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SendOutcome {
    /// The chat was idle; a turn is starting (it arrives via the sink).
    Started,
    /// The chat was busy; the prompt waits at this 1-based position.
    Queued { position: usize },
    /// "Send right away" is on: the running turn is being stopped and this
    /// prompt runs next.
    StoppedCurrent,
}

/// Per-chat run state, guarded together (see module doc).
#[derive(Default)]
struct Busy {
    /// Supervisor child id once the CLI has been spawned.
    child: Option<u64>,
    /// The CLI's OS process id, once spawned (see [`AgentRuntime::chat_pid`]).
    pid: Option<u32>,
    /// Stop was requested before `child` was known.
    cancel: bool,
    queue: VecDeque<UserInput>,
    /// The running turn's stdin, held open for steering (steerable CLIs
    /// only) until the turn reports its result; `None` inside = closed.
    steer: Option<SteerPipe>,
}

/// A running turn's stdin, shared between the turn and [`AgentRuntime::steer`].
type SteerPipe = Arc<tokio::sync::Mutex<Option<tokio::process::ChildStdin>>>;

pub struct AgentRuntime {
    store: Arc<AgentStore>,
    supervisor: Supervisor,
    sink: Arc<dyn RuntimeSink>,
    /// Detected CLI per provider id; filled on first use.
    envs: tokio::sync::Mutex<HashMap<String, CliEnv>>,
    busy: Mutex<HashMap<String, Busy>>,
    /// Where extra accounts' CLI config dirs are created
    /// (`<root>/claude/<account id>`). `None` disables adding accounts.
    accounts_root: Option<PathBuf>,
    /// Battery reader for the scheduler's low-battery pause (swappable in tests).
    battery_probe: Mutex<Box<dyn Fn() -> Option<scheduler::Battery> + Send + Sync>>,
    /// Set while scheduled runs are paused for battery (notice sent once).
    battery_paused: std::sync::atomic::AtomicBool,
    /// The `caffeinate` child held while any agent is busy.
    keep_awake: tokio::sync::Mutex<Option<agent_supervisor::ChildHandle>>,
    /// Pre-started next-turn processes by chat id (see `warm`).
    warm: tokio::sync::Mutex<HashMap<String, warm::Warm>>,
    warm_hits: std::sync::atomic::AtomicU64,
    /// Per-chat launch extras set by the org engine (kite-mcp config and the
    /// permission-prompt tool). In memory only: they carry a run token that
    /// must not outlive the app.
    extras: Mutex<HashMap<String, ChatExtras>>,
    /// Serializes scheduler ticks, so two callers (the loop and a test/UI)
    /// can't both start the same occurrence.
    tick_gate: tokio::sync::Mutex<()>,
    /// Set once a tick loop is spawned: a second `start_*` call must not
    /// double the loop (two loops would double-start due schedules).
    housekeeping_started: std::sync::atomic::AtomicBool,
    scheduler_started: std::sync::atomic::AtomicBool,
}

/// Extra launch settings for one chat's turns (see [`AgentRuntime::set_chat_extras`]).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ChatExtras {
    pub mcp_config: Option<PathBuf>,
    pub permission_prompt_tool: Option<String>,
    /// Environment for this chat's turns only (org secrets). A chat with any
    /// is never prewarmed, so no idle process holds them after its run.
    pub env: Vec<(String, String)>,
    /// Extra folders for this chat's turns (`--add-dir`), like an org's skills.
    pub add_dirs: Vec<PathBuf>,
    /// Permission rules that block tools, like `Skill(deploy)`.
    pub disallowed_tools: Vec<String>,
    /// Run the CLI on another machine instead of this one (see [`RemoteExec`]).
    pub remote: Option<RemoteExec>,
    /// Extra CLI settings JSON (Claude `--settings`), e.g. the OS sandbox.
    pub settings: Option<String>,
    /// Places the agent must never touch, as globs (see `TurnOptions::deny_paths`).
    pub deny_paths: Vec<String>,
}

/// How a turn runs on another machine: `program args… '<command> <cli args>'`
/// (for SSH: `ssh -T … user@host -- '…'`). The CLI's own arguments are
/// rewritten through `path_map` (this Mac's paths → the remote's) and each is
/// single-quoted, so nothing in them is read by the remote shell. Local env
/// is not forwarded: whatever the remote needs is put there before the turn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteExec {
    /// The local program that reaches the machine (`ssh`).
    pub program: String,
    /// Its arguments up to and including the destination and `--`.
    pub args: Vec<String>,
    /// Shell text run before the CLI's quoted arguments, ending with the CLI
    /// itself (e.g. `cd '/work/K-1' && . ./.kite/env && exec claude`).
    pub command: String,
    /// Prefix rewrites for the CLI's arguments: `(local, remote)`.
    pub path_map: Vec<(String, String)>,
}

/// POSIX single quoting: safe for any text, including quotes and newlines.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl RemoteExec {
    /// `spec` as it runs remotely: same stdin/stdout, the CLI behind the remote command.
    pub fn wrap(&self, mut spec: agent_supervisor::SpawnSpec) -> agent_supervisor::SpawnSpec {
        let rewrite = |a: &str| {
            self.path_map
                .iter()
                .find(|(l, _)| a.starts_with(l.as_str()))
                .map(|(l, r)| format!("{r}{}", &a[l.len()..]))
                .unwrap_or_else(|| a.to_string())
        };
        let cli: Vec<String> = spec.args.iter().map(|a| shell_quote(&rewrite(a))).collect();
        let mut args = self.args.clone();
        args.push(format!("{} {}", self.command, cli.join(" ")));
        spec.program = self.program.clone();
        spec.args = args;
        // Nothing local leaks: secrets, account dirs and the like stay on this Mac.
        spec.env.clear();
        spec
    }
}

// By hand so values can't reach a log: `env` prints names only.
impl std::fmt::Debug for ChatExtras {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatExtras")
            .field("mcp_config", &self.mcp_config)
            .field("permission_prompt_tool", &self.permission_prompt_tool)
            .field("env", &self.env.iter().map(|(k, _)| k).collect::<Vec<_>>())
            .field("add_dirs", &self.add_dirs)
            .field("disallowed_tools", &self.disallowed_tools)
            .field("remote", &self.remote.as_ref().map(|r| &r.args))
            .finish()
    }
}

impl AgentRuntime {
    pub fn new(
        store: Arc<AgentStore>,
        supervisor: Supervisor,
        sink: Arc<dyn RuntimeSink>,
    ) -> Arc<Self> {
        Self::with_accounts_root(store, supervisor, sink, None)
    }

    /// Like [`new`](Self::new), with a folder for extra accounts' config dirs.
    pub fn with_accounts_root(
        store: Arc<AgentStore>,
        supervisor: Supervisor,
        sink: Arc<dyn RuntimeSink>,
        accounts_root: Option<PathBuf>,
    ) -> Arc<Self> {
        Arc::new(AgentRuntime {
            store,
            supervisor,
            sink,
            envs: tokio::sync::Mutex::new(HashMap::new()),
            busy: Mutex::new(HashMap::new()),
            accounts_root,
            battery_probe: Mutex::new(Box::new(scheduler::read_battery)),
            battery_paused: std::sync::atomic::AtomicBool::new(false),
            keep_awake: tokio::sync::Mutex::new(None),
            warm: tokio::sync::Mutex::new(HashMap::new()),
            warm_hits: std::sync::atomic::AtomicU64::new(0),
            extras: Mutex::new(HashMap::new()),
            tick_gate: tokio::sync::Mutex::new(()),
            housekeeping_started: std::sync::atomic::AtomicBool::new(false),
            scheduler_started: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// The OS process id of the CLI running the chat's current turn, if one
    /// is running. The org engine uses it to check that a tool call carrying
    /// a run's token really comes from that run's process tree.
    pub fn chat_pid(&self, chat_id: &str) -> Option<u32> {
        self.busy.lock().unwrap().get(chat_id).and_then(|b| b.pid)
    }

    /// Set (or clear with `None`) a chat's launch extras for its next turns.
    pub fn set_chat_extras(&self, chat_id: &str, extras: Option<ChatExtras>) {
        let mut map = self.extras.lock().unwrap();
        match extras {
            Some(e) => map.insert(chat_id.to_string(), e),
            None => map.remove(chat_id),
        };
    }

    pub(crate) fn chat_extras(&self, chat_id: &str) -> ChatExtras {
        self.extras
            .lock()
            .unwrap()
            .get(chat_id)
            .cloned()
            .unwrap_or_default()
    }

    // ─── Accounts (PLAN 4.a) ─────────────────────────────────────────────

    /// Create an extra (logged-out) account with its own config dir. The
    /// user then signs in via [`login_command`](Self::login_command) in a
    /// terminal sheet.
    pub fn add_account(&self, label: &str) -> Result<Account, String> {
        let root = self
            .accounts_root
            .as_ref()
            .ok_or("Adding accounts isn't available here")?;
        // Claude Code is the only provider with accounts today.
        let provider = DEFAULT_PROVIDER;
        let dir = root.join(provider).join(format!(
            "{:x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
        self.store
            .add_account(provider, label, &dir.to_string_lossy())
            .map_err(|e| e.to_string())
    }

    /// Program, args and env to run the CLI's interactive login for an
    /// account (in a PTY — it opens the browser and may ask for a code).
    pub async fn login_command(
        &self,
        account_id: &str,
    ) -> Result<(String, Vec<String>, Vec<(String, String)>), String> {
        let account = self
            .store
            .get_account(account_id)
            .map_err(|e| e.to_string())?;
        let provider = provider(&account.provider)?;
        let env = self.cli_env(provider.as_ref()).await?;
        let dir = account.config_dir.map(PathBuf::from);
        Ok((
            env.binary.display().to_string(),
            provider.login_args(),
            provider.account_env(&env, dir.as_deref()),
        ))
    }

    /// Re-read an account's identity from the CLI and store it.
    pub async fn refresh_account(&self, account_id: &str) -> Result<Account, String> {
        let account = self
            .store
            .get_account(account_id)
            .map_err(|e| e.to_string())?;
        let provider = provider(&account.provider)?;
        let env = self.cli_env(provider.as_ref()).await?;
        let dir = account.config_dir.map(PathBuf::from);
        let auth = tokio::task::spawn_blocking(move || provider.auth_status(&env, dir.as_deref()))
            .await
            .map_err(|e| e.to_string())??;
        self.store
            .set_account_auth(account_id, &auth)
            .map_err(|e| e.to_string())
    }

    /// Read a provider's sign-in state for one config dir without writing it
    /// back to an account row. An agent can run on a different harness than
    /// the account's own provider (an OpenCode agent on the default login),
    /// and that check must ask the agent's CLI, not the account's.
    pub async fn provider_auth(
        &self,
        provider_id: &str,
        config_dir: Option<&Path>,
    ) -> Result<agent_core::AuthStatus, String> {
        let provider = provider(provider_id)?;
        let env = self.cli_env(provider.as_ref()).await?;
        let dir = config_dir.map(PathBuf::from);
        tokio::task::spawn_blocking(move || provider.auth_status(&env, dir.as_deref()))
            .await
            .map_err(|e| e.to_string())?
    }

    /// Sign the CLI out of an extra account, delete its config dir, and
    /// forget it (its chats fall back to the default login).
    pub async fn remove_account(&self, account_id: &str) -> Result<(), String> {
        let account = self
            .store
            .get_account(account_id)
            .map_err(|e| e.to_string())?;
        if account.is_default {
            return Err("Your default Claude Code login can't be removed".into());
        }
        let provider = provider(&account.provider)?;
        if let (Some(dir), Ok(env)) = (
            account.config_dir.clone(),
            self.cli_env(provider.as_ref()).await,
        ) {
            let dir = PathBuf::from(dir);
            // Clears stored credentials; failing (e.g. never signed in) is fine.
            let d = dir.clone();
            let _ = tokio::task::spawn_blocking(move || provider.logout(&env, &d)).await;
            // Only ever delete a folder Kite created under its accounts root.
            if self
                .accounts_root
                .as_ref()
                .is_some_and(|root| dir.starts_with(root))
            {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
        self.store
            .remove_account(account_id)
            .map_err(|e| e.to_string())?;
        self.sink.usage_changed();
        Ok(())
    }

    /// Is Claude Code installed (and where)? Cached after the first
    /// successful detection; `refresh` re-runs it (after the user installs).
    pub async fn provider_status(&self, provider_id: &str, refresh: bool) -> ProviderStatus {
        let provider = match provider(provider_id) {
            Ok(p) => p,
            Err(e) => {
                return ProviderStatus {
                    id: provider_id.into(),
                    installed: false,
                    path: None,
                    version: None,
                    hint: Some(e),
                }
            }
        };
        let mut cache = self.envs.lock().await;
        if let (Some(env), false) = (cache.get(provider_id), refresh) {
            return ProviderStatus {
                id: provider_id.into(),
                installed: true,
                path: Some(env.binary.display().to_string()),
                version: None,
                hint: None,
            };
        }
        let p = provider.clone();
        let (status, env) = tokio::task::spawn_blocking(move || p.detect())
            .await
            .unwrap_or_else(|e| {
                (
                    ProviderStatus {
                        id: provider_id.into(),
                        installed: false,
                        path: None,
                        version: None,
                        hint: Some(e.to_string()),
                    },
                    None,
                )
            });
        match env {
            Some(env) => cache.insert(provider_id.to_string(), env),
            None => cache.remove(provider_id),
        };
        status
    }

    /// The provider's CLI location, detecting it on first use.
    pub(crate) async fn cli_env(&self, provider: &dyn AgentProvider) -> Result<CliEnv, String> {
        if let Some(env) = self.envs.lock().await.get(provider.id()).cloned() {
            return Ok(env);
        }
        let status = self.provider_status(provider.id(), true).await;
        self.envs
            .lock()
            .await
            .get(provider.id())
            .cloned()
            .ok_or_else(|| {
                status
                    .hint
                    .unwrap_or_else(|| format!("{} isn't available", provider.name()))
            })
    }

    /// Use this CLI location for a provider (tests; a user-chosen binary).
    pub fn set_cli_env(&self, provider_id: &str, env: CliEnv) {
        self.envs
            .try_lock()
            .expect("env cache free")
            .insert(provider_id.to_string(), env);
    }

    /// Send a message to a chat: start a turn now, or — if it's busy —
    /// queue it behind the running turn (or, with "Send right away" on,
    /// stop the running turn and run it next). Attachments must be
    /// existing files; duplicates are dropped.
    pub async fn send(
        self: &Arc<Self>,
        chat_id: &str,
        input: UserInput,
    ) -> Result<SendOutcome, String> {
        let input = validate(input)?;
        let chat = self.store.get_chat(chat_id).map_err(|e| e.to_string())?;
        let provider = provider(&chat.provider)?;
        let right_away = self
            .store
            .agent_settings()
            .map(|s| s.send_right_away)
            .unwrap_or(false);

        if let Some(outcome) = self.enqueue_if_busy(chat_id, &input, right_away).await {
            return Ok(outcome);
        }
        // Fail fast (no turn row) if the CLI isn't there.
        let env = self.cli_env(provider.as_ref()).await?;
        // Claim the chat in a block so the std mutex guard is gone before
        // any await (it isn't Send).
        let claimed = {
            let mut busy = self.busy.lock().unwrap();
            !busy.contains_key(chat_id)
                && busy.insert(chat_id.to_string(), Busy::default()).is_none()
        };
        if claimed {
            self.sync_keep_awake().await;
            tokio::spawn(
                self.clone()
                    .chat_loop(chat_id.to_string(), input, provider, env),
            );
            return Ok(SendOutcome::Started);
        }
        // Another send started this chat while we were detecting the CLI.
        Ok(self
            .enqueue_if_busy(chat_id, &input, right_away)
            .await
            .unwrap_or(SendOutcome::Queued { position: 1 }))
    }

    /// If the chat is busy, queue `input` (at the back, or at the front
    /// while stopping the current turn when `right_away`). `None` if idle.
    async fn enqueue_if_busy(
        &self,
        chat_id: &str,
        input: &UserInput,
        right_away: bool,
    ) -> Option<SendOutcome> {
        let (outcome, kill, queued) = {
            let mut busy = self.busy.lock().unwrap();
            let b = busy.get_mut(chat_id)?;
            if right_away {
                b.queue.push_front(input.clone());
                // Not spawned yet? The turn kills itself once it has a pid.
                b.cancel = b.child.is_none();
                (SendOutcome::StoppedCurrent, b.child, b.queue.len())
            } else {
                b.queue.push_back(input.clone());
                (
                    SendOutcome::Queued {
                        position: b.queue.len(),
                    },
                    None,
                    b.queue.len(),
                )
            }
        };
        self.sink.queue_changed(chat_id, queued);
        if let Some(id) = kill {
            self.supervisor.kill(id).await;
        }
        Some(outcome)
    }

    /// Approve the plan from the chat's latest turn (6.a): switch the chat
    /// to "Accept edits" so it can change files, and tell the agent to
    /// carry the plan out. The resumed session already has the plan.
    pub async fn approve_plan(self: &Arc<Self>, chat_id: &str) -> Result<SendOutcome, String> {
        let plan = self
            .store
            .list_turns(chat_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .last()
            .and_then(|t| t.plan)
            .ok_or("There's no plan to approve in this chat")?;
        let chat = self
            .store
            .set_chat_permission_mode(chat_id, agent_core::PermissionMode::AcceptEdits)
            .map_err(|e| e.to_string())?;
        self.sink.chat_updated(&chat);
        let prompt = format!(
            "Your plan is approved. Implement it now, following {}.",
            plan.path
        );
        self.send(chat_id, UserInput::plain(prompt)).await
    }

    // ─── Skills (PLAN 6.f) ───────────────────────────────────────────────

    /// The account's CLI config dir (`~/.claude` for the default login).
    fn config_root(&self, account_id: &str) -> Option<PathBuf> {
        match self.store.get_account(account_id).ok()?.config_dir {
            Some(dir) => Some(PathBuf::from(dir)),
            None => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")),
        }
    }

    /// Folder for a scope: global = `<config dir>/skills`, project =
    /// `<project>/.claude/skills` (the Default project has no folder).
    fn skills_dir(
        &self,
        scope: agent_skills::SkillScope,
        project_id: &str,
        account_id: &str,
    ) -> Result<PathBuf, String> {
        match scope {
            agent_skills::SkillScope::Global => self
                .config_root(account_id)
                .map(|r| agent_skills::global_dir(&r))
                .ok_or_else(|| "No home folder".into()),
            agent_skills::SkillScope::Project => {
                let project = self
                    .store
                    .get_project(project_id)
                    .map_err(|e| e.to_string())?;
                let path = project.path.ok_or(
                    "The Default project has no folder; save this skill as global instead",
                )?;
                Ok(agent_skills::project_dir(Path::new(&path)))
            }
            agent_skills::SkillScope::Builtin => Err("Built-in skills can't be edited".into()),
        }
    }

    /// Everything the `/` picker offers for a project + account: project
    /// skills, global skills, then CLI built-ins not already listed.
    pub fn list_skills(&self, project_id: &str, account_id: &str) -> Vec<agent_skills::Skill> {
        use agent_skills::SkillScope;
        let mut out = Vec::new();
        if let Ok(dir) = self.skills_dir(SkillScope::Project, project_id, account_id) {
            out.extend(agent_skills::list(&dir, SkillScope::Project));
        }
        if let Ok(dir) = self.skills_dir(SkillScope::Global, project_id, account_id) {
            out.extend(agent_skills::list(&dir, SkillScope::Global));
        }
        for name in self.store.cli_commands(account_id).unwrap_or_default() {
            if !out.iter().any(|s| s.name == name) {
                out.push(agent_skills::Skill {
                    name,
                    description: None,
                    scope: SkillScope::Builtin,
                    path: None,
                    body: String::new(),
                });
            }
        }
        out
    }

    pub fn save_skill(
        &self,
        scope: agent_skills::SkillScope,
        project_id: &str,
        account_id: &str,
        name: &str,
        description: &str,
        body: &str,
    ) -> Result<agent_skills::Skill, String> {
        let dir = self.skills_dir(scope, project_id, account_id)?;
        agent_skills::write(&dir, scope, name, description, body)
    }

    pub fn delete_skill(
        &self,
        scope: agent_skills::SkillScope,
        project_id: &str,
        account_id: &str,
        name: &str,
    ) -> Result<(), String> {
        let dir = self.skills_dir(scope, project_id, account_id)?;
        agent_skills::delete(&dir, name)
    }

    /// Up to 2 editable skills whose description matches the draft.
    pub fn suggest_skills(
        &self,
        project_id: &str,
        account_id: &str,
        text: &str,
    ) -> Vec<agent_skills::Skill> {
        let all: Vec<_> = self
            .list_skills(project_id, account_id)
            .into_iter()
            .filter(|s| s.description.is_some())
            .collect();
        agent_skills::suggest(&all, text, 2)
            .into_iter()
            .cloned()
            .collect()
    }

    /// Prompts waiting behind the running turn.
    pub fn queued(&self, chat_id: &str) -> usize {
        self.busy
            .lock()
            .unwrap()
            .get(chat_id)
            .map_or(0, |b| b.queue.len())
    }

    /// Send `text` into the running turn of `chat_id` (steering). Works only
    /// while a steerable CLI's turn is running and hasn't reported its result;
    /// otherwise `Err` says why and nothing is sent.
    pub async fn steer(&self, chat_id: &str, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Nothing to send".into());
        }
        let pipe = self
            .busy
            .lock()
            .unwrap()
            .get(chat_id)
            .and_then(|b| b.steer.clone())
            .ok_or_else(|| "No turn is running in this chat".to_string())?;
        let chat = self.store.get_chat(chat_id).map_err(|e| e.to_string())?;
        let provider = provider(&chat.provider)?;
        let mut guard = pipe.lock().await;
        let stdin = guard
            .as_mut()
            .ok_or_else(|| "The turn just finished; it goes with the next one".to_string())?;
        stdin
            .write_all(provider.input_line(&UserInput::plain(text), &[]).as_bytes())
            .await
            .map_err(|e| format!("The agent's CLI didn't take it: {e}"))?;
        stdin
            .flush()
            .await
            .map_err(|e| format!("The agent's CLI didn't take it: {e}"))
    }

    /// Stop the running turn (whole process tree) and drop the queue.
    pub async fn interrupt(&self, chat_id: &str) {
        let child = {
            let mut busy = self.busy.lock().unwrap();
            let Some(b) = busy.get_mut(chat_id) else {
                return;
            };
            b.queue.clear();
            b.cancel = true;
            b.child
        };
        self.sink.queue_changed(chat_id, 0);
        if let Some(id) = child {
            self.supervisor.kill(id).await;
        }
    }

    /// Run `input`, then everything queued behind it.
    async fn chat_loop(
        self: Arc<Self>,
        chat_id: String,
        mut input: UserInput,
        provider: Arc<dyn AgentProvider>,
        env: CliEnv,
    ) {
        loop {
            self.run_turn(&chat_id, &input, provider.as_ref(), &env)
                .await;
            let next = {
                let mut busy = self.busy.lock().unwrap();
                let b = busy
                    .get_mut(&chat_id)
                    .expect("busy entry lives until the loop exits");
                match b.queue.pop_front() {
                    Some(next) => {
                        *b = Busy {
                            queue: std::mem::take(&mut b.queue),
                            ..Busy::default()
                        };
                        Some((next, b.queue.len()))
                    }
                    None => {
                        busy.remove(&chat_id);
                        None
                    }
                }
            };
            match next {
                Some((next, remaining)) => {
                    self.sink.queue_changed(&chat_id, remaining);
                    input = next;
                }
                None => {
                    self.sync_keep_awake().await;
                    // The next message is likely: have its process ready.
                    self.prewarm(&chat_id).await;
                    return;
                }
            }
        }
    }

    /// One turn, start to finish. Never returns an error: every failure
    /// ends up *in the turn* (status `Error` + message) so the user sees it.
    async fn run_turn(
        &self,
        chat_id: &str,
        input: &UserInput,
        provider: &dyn AgentProvider,
        env: &CliEnv,
    ) {
        let started = match self.prepare(chat_id, input) {
            Ok(v) => v,
            Err(e) => {
                tracing_free_log(&format!(
                    "agent: couldn't start turn for chat {chat_id}: {e}"
                ));
                return;
            }
        };
        let (turn, chat, cwd) = started;
        let mut builder = TurnBuilder::new(turn, cwd.clone());

        let (opts, plans_dir) = match self.turn_options(provider, &chat, &input.attachments) {
            Ok(v) => v,
            Err(e) => {
                return self.settle(chat_id, builder.finish(ExitReason::Exited { code: -1 }, &e))
            }
        };
        builder = builder.with_plans_dir(plans_dir);
        // Memories relevant to this prompt (6.e): pinned + best matches.
        let recalled = if input.text.trim().is_empty() {
            Vec::new()
        } else {
            self.store
                .recall_memories(
                    &chat.project_id,
                    &input.text,
                    agent_store::MEMORY_BUDGET_CHARS,
                )
                .unwrap_or_default()
        };
        let memory_texts: Vec<String> = recalled.iter().map(|r| r.text.clone()).collect();
        builder.set_recalled(recalled);
        let mut spec = provider.turn_spec(env, &opts);
        let extras = self.chat_extras(chat_id);
        spec.env.extend(extras.env.clone());
        if let Some(remote) = &extras.remote {
            spec = remote.wrap(spec);
        }
        // A pre-started process for exactly this command skips CLI startup (never a remote one).
        let warm = if extras.remote.is_some() {
            None
        } else {
            self.take_warm(chat_id, &warm::spec_key(&spec)).await
        };
        let mut child = match warm {
            Some(c) => c,
            None => match self.supervisor.spawn(spec) {
                Ok(c) => c,
                Err(e) => {
                    return self
                        .settle(chat_id, builder.finish(ExitReason::Exited { code: -1 }, &e))
                }
            },
        };

        let cancelled = {
            let mut busy = self.busy.lock().unwrap();
            let b = busy.get_mut(chat_id).expect("busy entry");
            b.child = Some(child.id);
            b.pid = Some(child.pid);
            b.cancel
        };
        if cancelled {
            child.kill().await;
        }

        let steer_pipe: Option<SteerPipe> = match child.take_stdin() {
            Some(mut stdin) => {
                // A write error means the CLI already died; its exit explains why.
                let _ = stdin
                    .write_all(provider.input_line(input, &memory_texts).as_bytes())
                    .await;
                if provider.steerable() {
                    let pipe: SteerPipe = Arc::new(tokio::sync::Mutex::new(Some(stdin)));
                    if let Some(b) = self.busy.lock().unwrap().get_mut(chat_id) {
                        b.steer = Some(pipe.clone());
                    }
                    Some(pipe)
                } else {
                    drop(stdin);
                    None
                }
            }
            None => None,
        };

        let mut lines = child.take_lines().expect("turn_spec streams lines");
        let mut stderr_tail: VecDeque<String> = VecDeque::new();
        let mut last_emit = Instant::now() - EMIT_EVERY;
        let mut block_count = 0;
        let mut session_saved = chat.session_id.clone();

        while let Some(line) = lines.recv().await {
            if line.stream == Stream::Stderr {
                stderr_tail.push_back(line.text);
                if stderr_tail.len() > STDERR_TAIL_LINES {
                    stderr_tail.pop_front();
                }
                continue;
            }
            let mut changed = false;
            for event in provider.parse_line(&line.text) {
                // The turn's answer is in: close stdin so the CLI exits after this one turn.
                if matches!(event, AgentEvent::Result { .. }) {
                    if let Some(pipe) = &steer_pipe {
                        pipe.lock().await.take();
                    }
                }
                if let AgentEvent::RateLimit {
                    window,
                    utilization,
                    resets_at,
                } = &event
                {
                    self.record_quota(&chat.account_id, window, *utilization, *resets_at);
                }
                if let AgentEvent::Session { commands, .. } = &event {
                    if !commands.is_empty() {
                        let _ = self.store.set_cli_commands(&chat.account_id, commands);
                    }
                }
                let applied = builder.apply(event);
                changed |= applied.changed;
                if let Some(sid) = applied
                    .session_id
                    .filter(|s| Some(s) != session_saved.as_ref())
                {
                    if let Ok(chat) = self.store.set_chat_session(chat_id, &sid) {
                        self.sink.chat_updated(&chat);
                    }
                    session_saved = Some(sid);
                }
            }
            if !changed {
                continue;
            }
            let blocks_now = builder.turn().blocks.len();
            if blocks_now != block_count {
                // A block boundary: persist, so a crash keeps finished blocks.
                block_count = blocks_now;
                let _ = self.store.save_turn(builder.turn());
            }
            if last_emit.elapsed() >= EMIT_EVERY {
                last_emit = Instant::now();
                self.sink.turn_updated(builder.turn());
            }
        }

        if let Some(pipe) = &steer_pipe {
            pipe.lock().await.take();
        }
        let exit = child.wait().await;
        let tail: Vec<String> = stderr_tail.into_iter().collect();
        self.settle(chat_id, builder.finish(exit, &tail.join("\n")));
    }

    /// Create the turn row, title the chat, mark it running, announce both.
    fn prepare(&self, chat_id: &str, input: &UserInput) -> Result<(Turn, Chat, PathBuf), String> {
        let chat = self.store.get_chat(chat_id).map_err(|e| e.to_string())?;
        let cwd = self.chat_cwd(&chat)?;
        let turn = self
            .store
            .begin_turn(chat_id, input)
            .map_err(|e| e.to_string())?;
        self.store
            .auto_title(chat_id, &input.text)
            .map_err(|e| e.to_string())?;
        let chat = self
            .store
            .set_chat_status(chat_id, ChatStatus::Running)
            .map_err(|e| e.to_string())?;
        self.sink.chat_updated(&chat);
        self.sink.turn_updated(&turn);
        Ok((turn, chat, cwd))
    }

    /// Persist the final turn and return the chat to idle (or error).
    fn settle(&self, chat_id: &str, turn: Turn) {
        let _ = self.store.save_turn(&turn);
        self.sink.turn_updated(&turn);
        let status = if turn.status == TurnStatus::Error {
            ChatStatus::Error
        } else {
            ChatStatus::Idle
        };
        // A finished or failed answer is unread until the UI marks it read
        // (it does so immediately when the chat is on screen).
        if turn.status != TurnStatus::Interrupted {
            let _ = self.store.set_chat_unread(chat_id, true);
        }
        if let Ok(chat) = self.store.set_chat_status(chat_id, status) {
            self.sink.chat_updated(&chat);
        }
        // A scheduled run's chat finished its turn: close the run.
        if let Ok(Some(run)) = self.store.running_run_for_chat(chat_id) {
            let (status, note) = match turn.status {
                TurnStatus::Done => (RunStatus::Done, None),
                TurnStatus::Interrupted => (
                    RunStatus::Failed,
                    Some("Stopped before it finished".to_string()),
                ),
                _ => (RunStatus::Failed, turn.error.clone()),
            };
            if let Ok(run) = self.store.finish_run(&run.id, status, note) {
                self.sink.schedule_finished(&run);
            }
            self.sink.schedules_changed();
        }
        self.sink.usage_changed();
    }

    /// Save a quota reading and nudge once when it first crosses
    /// [`QUOTA_NUDGE_AT`] (not on every reading above it).
    fn record_quota(&self, account_id: &str, window: &str, utilization: f64, resets_at: i64) {
        let Ok(previous) = self
            .store
            .upsert_quota(account_id, window, utilization, resets_at)
        else {
            return;
        };
        if utilization >= QUOTA_NUDGE_AT && previous.map_or(true, |p| p < QUOTA_NUDGE_AT) {
            self.sink.quota_alert(&QuotaSnapshot {
                account_id: account_id.to_string(),
                window: window.to_string(),
                utilization,
                resets_at,
                observed_at: chrono::Utc::now(),
            });
        }
        self.sink.usage_changed();
    }
}

/// Provider chats get when none is named (the only one today).
pub const DEFAULT_PROVIDER: &str = "claude";

/// Look up a provider by id, with a readable error for unknown ones.
fn provider(id: &str) -> Result<Arc<dyn AgentProvider>, String> {
    agent_providers::get(id)
        .ok_or_else(|| format!("This chat uses an agent Kite doesn't support ({id})"))
}

/// Trim the text; require text or at least one attachment; attachments
/// must be existing absolute files, kept in order without duplicates.
fn validate(input: UserInput) -> Result<UserInput, String> {
    let text = input.text.trim().to_string();
    let mut attachments: Vec<String> = Vec::new();
    for path in input.attachments {
        let p = std::path::Path::new(&path);
        if !p.is_absolute() || !p.is_file() {
            return Err(format!("Can't attach {path}: not a file"));
        }
        if !attachments.contains(&path) {
            attachments.push(path);
        }
    }
    if text.is_empty() && attachments.is_empty() {
        return Err("Type a message first".into());
    }
    Ok(UserInput { text, attachments })
}

/// The workspace has no logging crate yet; stderr is captured by the app's
/// own log in dev builds. Kept as one function so swapping in `tracing`
/// later is a one-line change.
fn tracing_free_log(msg: &str) {
    eprintln!("{msg}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::Block;

    #[derive(Default)]
    struct Collect {
        turns: Mutex<Vec<Turn>>,
        chats: Mutex<Vec<Chat>>,
        queues: Mutex<Vec<(String, usize)>>,
        alerts: Mutex<Vec<QuotaSnapshot>>,
        finished_runs: Mutex<Vec<ScheduleRun>>,
        paused: Mutex<Vec<u8>>,
    }

    impl RuntimeSink for Collect {
        fn turn_updated(&self, turn: &Turn) {
            self.turns.lock().unwrap().push(turn.clone());
        }
        fn chat_updated(&self, chat: &Chat) {
            self.chats.lock().unwrap().push(chat.clone());
        }
        fn queue_changed(&self, chat_id: &str, queued: usize) {
            self.queues.lock().unwrap().push((chat_id.into(), queued));
        }
        fn quota_alert(&self, snapshot: &QuotaSnapshot) {
            self.alerts.lock().unwrap().push(snapshot.clone());
        }
        fn schedule_finished(&self, run: &ScheduleRun) {
            self.finished_runs.lock().unwrap().push(run.clone());
        }
        fn scheduler_paused(&self, battery_percent: u8) {
            self.paused.lock().unwrap().push(battery_percent);
        }
    }

    /// A fake `claude`: a shell script that ignores its args, echoes the
    /// prompt from stdin back as a recorded-shape stream, optionally
    /// sleeping first so Stop/queue can be exercised.
    fn fake_claude(dir: &std::path::Path, sleep_secs: u32) -> CliEnv {
        let script = dir.join("claude");
        // Absolute path, not $PWD: macOS /bin/sh keeps the PWD it inherits
        // from `cargo test` (the crate dir), which once leaked this probe
        // file into agent/runtime/.
        let probe = dir.join(".last-config-dir").display().to_string();
        let body = format!(
            r#"#!/bin/sh
read line
prompt=$(printf '%s' "$line" | sed -E 's/.*"text":"([^"]*)".*/\1/')
sleep {sleep_secs}
echo '{{"type":"system","subtype":"init","session_id":"sess-1","model":"fake-model"}}'
echo '{{"type":"stream_event","api_message_id":"m1","event":{{"type":"content_block_start","index":0,"content_block":{{"type":"text","text":""}}}}}}'
printf '{{"type":"stream_event","api_message_id":"m1","event":{{"type":"content_block_delta","index":0,"delta":{{"type":"text_delta","text":"echo: %s"}}}}}}\n' "$prompt"
echo '{{"type":"rate_limit_event","rate_limit_info":{{"unifiedWindows":{{"five_hour":{{"utilization":0.85,"resetsAt":1792966800}}}}}}}}'
printf '%s' "$CLAUDE_CONFIG_DIR" > '{probe}'
printf '%s' "$ORG_TEST_SECRET" > '{probe}.secret'
echo '{{"type":"result","subtype":"success","is_error":false,"duration_ms":5,"session_id":"sess-1","usage":{{"input_tokens":1,"output_tokens":2}}}}'
"#
        );
        std::fs::write(&script, body).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        CliEnv {
            binary: script,
            path_env: std::env::var("PATH").unwrap(),
        }
    }

    fn setup(sleep_secs: u32) -> (Arc<AgentRuntime>, Arc<Collect>, String) {
        let dir = std::env::temp_dir().join(format!("agent-rt-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(AgentStore::open_in_memory().unwrap());
        let project = store.add_project(dir.to_str().unwrap(), Some("P")).unwrap();
        let chat = store.create_chat(&project.id, "claude").unwrap();
        let sink = Arc::new(Collect::default());
        let (sup, _) = Supervisor::new(None);
        let rt = AgentRuntime::new(store, sup, sink.clone());
        rt.set_cli_env("claude", fake_claude(&dir, sleep_secs));
        (rt, sink, chat.id)
    }

    /// Unique per test *within* this process (a clock alone isn't: macOS
    /// timestamps are microsecond-grained, so parallel tests collided and
    /// overwrote each other's fake CLI) and across runs (pid).
    fn uuid_like() -> String {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    }

    async fn wait_idle(rt: &AgentRuntime, chat_id: &str) {
        for _ in 0..800 {
            if !rt.busy.lock().unwrap().contains_key(chat_id) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("chat never went idle");
    }

    #[tokio::test]
    async fn background_tick_loops_start_only_once() {
        let (rt, _sink, _chat_id) = setup(0);

        let housekeeping = rt.start_housekeeping();
        let duplicate = rt.start_housekeeping();
        housekeeping.abort();
        tokio::time::timeout(Duration::from_millis(100), duplicate)
            .await
            .expect("a second housekeeping start must not spawn a second loop")
            .expect("its empty task finishes cleanly");

        let scheduler = rt.start_scheduler();
        let duplicate = rt.start_scheduler();
        scheduler.abort();
        tokio::time::timeout(Duration::from_millis(100), duplicate)
            .await
            .expect("a second scheduler start must not spawn a second loop")
            .expect("its empty task finishes cleanly");
    }

    #[tokio::test]
    async fn a_turn_streams_persists_titles_and_saves_the_session() {
        let (rt, sink, chat_id) = setup(0);
        assert_eq!(
            rt.send(&chat_id, UserInput::plain("  ping  "))
                .await
                .unwrap(),
            SendOutcome::Started
        );
        wait_idle(&rt, &chat_id).await;

        let turns = rt.store.list_turns(&chat_id).unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].status, TurnStatus::Done);
        assert_eq!(
            turns[0].blocks,
            vec![Block::Text {
                text: "echo: ping".into()
            }]
        );

        let chat = rt.store.get_chat(&chat_id).unwrap();
        assert_eq!(chat.session_id.as_deref(), Some("sess-1"));
        assert_eq!(chat.status, ChatStatus::Idle);
        assert!(chat.title.starts_with("Ping · "), "{}", chat.title);
        assert_eq!(
            sink.turns.lock().unwrap().last().unwrap().status,
            TurnStatus::Done
        );
    }

    #[test]
    fn a_remote_turn_quotes_every_argument_and_rewrites_paths() {
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        let r = RemoteExec {
            program: "ssh".into(),
            args: vec!["-T".into(), "ann@box".into(), "--".into()],
            command: "cd '/w/K-1' && exec claude".into(),
            path_map: vec![("/Users/me/run.mcp.json".into(), ".kite/mcp.json".into())],
        };
        let spec = agent_supervisor::SpawnSpec {
            label: "x".into(),
            program: "/usr/local/bin/claude".into(),
            args: vec![
                "--mcp-config".into(),
                "/Users/me/run.mcp.json".into(),
                "-p".into(),
                "$(rm -rf ~)".into(),
            ],
            cwd: None,
            env: vec![("SECRET".into(), "v".into())],
            pipe_stdin: true,
            stream_lines: true,
        };
        let w = r.wrap(spec);
        assert_eq!(w.program, "ssh");
        assert_eq!(&w.args[..3], ["-T", "ann@box", "--"]);
        assert_eq!(
            w.args[3],
            "cd '/w/K-1' && exec claude '--mcp-config' '.kite/mcp.json' '-p' '$(rm -rf ~)'"
        );
        assert!(w.env.is_empty(), "local env never goes over ssh");
        assert!(w.pipe_stdin && w.stream_lines);
    }

    /// Steering: a fake CLI that waits, takes a second stdin line into the
    /// same turn, then blocks reading stdin until it's closed. The turn only
    /// ends if the runtime closes stdin at the result.
    #[tokio::test]
    async fn a_steered_message_joins_the_running_turn_and_stdin_closes_at_the_result() {
        let (rt, _sink, chat_id) = setup(0);
        let dir = std::env::temp_dir().join(format!("agent-rt-steer-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("claude");
        std::fs::write(
            &script,
            r#"#!/bin/bash
read line
p1=$(printf '%s' "$line" | sed -E 's/.*"text":"([^"]*)".*/\1/')
p2=""
if read -t 5 extra; then p2=$(printf '%s' "$extra" | sed -E 's/.*"text":"([^"]*)".*/\1/'); fi
echo '{"type":"system","subtype":"init","session_id":"sess-1","model":"fake-model"}'
echo '{"type":"stream_event","api_message_id":"m1","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}'
printf '{"type":"stream_event","api_message_id":"m1","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"%s + %s"}}}\n' "$p1" "$p2"
echo '{"type":"result","subtype":"success","is_error":false,"duration_ms":5,"session_id":"sess-1","usage":{"input_tokens":1,"output_tokens":2}}'
cat > /dev/null
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        rt.set_cli_env(
            "claude",
            CliEnv {
                binary: script,
                path_env: std::env::var("PATH").unwrap(),
            },
        );

        assert!(
            rt.steer(&chat_id, "too early").await.is_err(),
            "nothing is running"
        );
        rt.send(&chat_id, UserInput::plain("first")).await.unwrap();
        let mut sent = false;
        for _ in 0..200 {
            if rt.steer(&chat_id, "second").await.is_ok() {
                sent = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(sent, "the running turn took the message");
        wait_idle(&rt, &chat_id).await;
        let turns = rt.store.list_turns(&chat_id).unwrap();
        assert_eq!(turns.len(), 1, "one turn, not two");
        assert_eq!(
            turns[0].blocks,
            vec![Block::Text {
                text: "first + second".into()
            }]
        );
        assert!(
            rt.steer(&chat_id, "late").await.is_err(),
            "after the turn, nothing to steer"
        );
    }

    #[tokio::test]
    async fn prompts_sent_while_busy_queue_and_run_in_order() {
        let (rt, sink, chat_id) = setup(1);
        assert_eq!(
            rt.send(&chat_id, UserInput::plain("one")).await.unwrap(),
            SendOutcome::Started
        );
        assert_eq!(
            rt.send(&chat_id, UserInput::plain("two")).await.unwrap(),
            SendOutcome::Queued { position: 1 }
        );
        assert_eq!(
            rt.send(&chat_id, UserInput::plain("three")).await.unwrap(),
            SendOutcome::Queued { position: 2 }
        );
        wait_idle(&rt, &chat_id).await;

        let prompts: Vec<_> = rt
            .store
            .list_turns(&chat_id)
            .unwrap()
            .into_iter()
            .map(|t| t.prompt)
            .collect();
        assert_eq!(prompts, vec!["one", "two", "three"]);
        assert_eq!(sink.queues.lock().unwrap().last().unwrap().1, 0);
    }

    #[tokio::test]
    async fn stop_interrupts_and_drops_the_queue() {
        let (rt, _sink, chat_id) = setup(5);
        rt.send(&chat_id, UserInput::plain("slow")).await.unwrap();
        rt.send(&chat_id, UserInput::plain("never runs"))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let started = Instant::now();
        rt.interrupt(&chat_id).await;
        wait_idle(&rt, &chat_id).await;
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "stop must not wait for the turn"
        );

        let turns = rt.store.list_turns(&chat_id).unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].status, TurnStatus::Interrupted);
        assert_eq!(
            rt.store.get_chat(&chat_id).unwrap().status,
            ChatStatus::Idle
        );
    }

    #[tokio::test]
    async fn a_crashing_cli_becomes_an_error_turn() {
        let (rt, _sink, chat_id) = setup(0);
        let dir = std::env::temp_dir().join(format!("agent-rt-crash-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("claude");
        std::fs::write(
            &script,
            "#!/bin/sh\necho 'Error: Invalid API key' >&2\nexit 1\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        rt.set_cli_env(
            "claude",
            CliEnv {
                binary: script,
                path_env: std::env::var("PATH").unwrap(),
            },
        );

        rt.send(&chat_id, UserInput::plain("hi")).await.unwrap();
        wait_idle(&rt, &chat_id).await;
        let turn = &rt.store.list_turns(&chat_id).unwrap()[0];
        assert_eq!(turn.status, TurnStatus::Error);
        assert!(turn.error.as_deref().unwrap().contains("Invalid API key"));
        assert_eq!(
            rt.store.get_chat(&chat_id).unwrap().status,
            ChatStatus::Error
        );
    }

    /// Live smoke test against the real Claude Code CLI (PLAN 2.b: "live
    /// smoke test behind a flag"). Costs two tiny haiku calls on the
    /// developer's own login. Run with:
    /// `cargo test -p agent-runtime live_claude -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "uses the real claude CLI and the developer's subscription"]
    async fn live_claude_detects_streams_and_resumes() {
        let dir = std::env::temp_dir().join(format!("agent-rt-live-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(AgentStore::open_in_memory().unwrap());
        let project = store
            .add_project(dir.to_str().unwrap(), Some("Live"))
            .unwrap();
        let chat = store.create_chat(&project.id, "claude").unwrap();
        store.set_chat_model(&chat.id, Some("haiku")).unwrap();
        let sink = Arc::new(Collect::default());
        let (sup, _) = Supervisor::new(None);
        let rt = AgentRuntime::new(store.clone(), sup, sink.clone());

        let status = rt.provider_status("claude", true).await;
        println!("provider: {status:?}");
        assert!(status.installed, "claude must be installed for this test");

        rt.send(
            &chat.id,
            UserInput::plain("Remember the word PELICAN. Reply with just: ok"),
        )
        .await
        .unwrap();
        wait_idle(&rt, &chat.id).await;
        // Like a person typing the next message: give the post-turn prewarm
        // (claude --resume <session>) time to start.
        for _ in 0..200 {
            if rt.warm_count().await == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        rt.send(
            &chat.id,
            UserInput::plain("What word did I ask you to remember? Reply with just the word."),
        )
        .await
        .unwrap();
        wait_idle(&rt, &chat.id).await;

        let turns = store.list_turns(&chat.id).unwrap();
        for t in &turns {
            println!(
                "turn {} {:?} blocks={:?} usage={:?} error={:?}",
                t.seq, t.status, t.blocks, t.usage, t.error
            );
        }
        assert!(turns.iter().all(|t| t.status == TurnStatus::Done));
        let answer = match turns[1]
            .blocks
            .iter()
            .rev()
            .find(|b| matches!(b, Block::Text { .. }))
        {
            Some(Block::Text { text }) => text.to_uppercase(),
            _ => panic!("no text in second turn"),
        };
        assert!(answer.contains("PELICAN"), "resume lost context: {answer}");
        println!("warm hits: {}", rt.warm_hits());
        assert_eq!(
            rt.warm_hits(),
            1,
            "turn 2 ran on the process pre-started after turn 1"
        );
        assert!(
            sink.turns.lock().unwrap().len() > 4,
            "expected streaming snapshots"
        );
    }

    /// Live smoke test against the real OpenCode CLI. Costs two tiny calls
    /// on the developer's own sign-in. Set `KITE_LIVE_OPENCODE_MODEL` to a
    /// model id (`provider/model`) or it uses OpenCode Go's free model.
    /// `cargo test -p agent-runtime live_opencode -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "uses the real opencode CLI and its sign-in"]
    async fn live_opencode_detects_streams_and_resumes() {
        let model = std::env::var("KITE_LIVE_OPENCODE_MODEL")
            .unwrap_or_else(|_| "opencode-go/beam-free".into());
        let dir = std::env::temp_dir().join(format!("agent-rt-live-oc-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(AgentStore::open_in_memory().unwrap());
        let project = store
            .add_project(dir.to_str().unwrap(), Some("Live"))
            .unwrap();
        let chat = store.create_chat(&project.id, "opencode").unwrap();
        store.set_chat_model(&chat.id, Some(&model)).unwrap();
        let sink = Arc::new(Collect::default());
        let (sup, _) = Supervisor::new(None);
        let rt = AgentRuntime::new(store.clone(), sup, sink.clone());

        let status = rt.provider_status("opencode", true).await;
        println!("provider: {status:?}");
        assert!(status.installed, "opencode must be installed for this test");

        rt.send(
            &chat.id,
            UserInput::plain("Reply with exactly: hello from kite"),
        )
        .await
        .unwrap();
        wait_idle(&rt, &chat.id).await;
        rt.send(
            &chat.id,
            UserInput::plain("What did I ask you to reply with? Reply with just that phrase."),
        )
        .await
        .unwrap();
        wait_idle(&rt, &chat.id).await;

        let turns = store.list_turns(&chat.id).unwrap();
        for t in &turns {
            println!(
                "turn {} {:?} blocks={:?} usage={:?} error={:?}",
                t.seq, t.status, t.blocks, t.usage, t.error
            );
        }
        assert!(turns.iter().all(|t| t.status == TurnStatus::Done));
        let text = |t: &Turn| {
            t.blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<String>()
        };
        assert!(text(&turns[0]).to_lowercase().contains("hello from kite"));
        assert!(
            text(&turns[1]).to_lowercase().contains("hello from kite"),
            "resume lost context: {}",
            text(&turns[1])
        );
        assert!(
            turns.iter().all(|t| t.usage.is_some()),
            "each turn reports usage"
        );
    }

    /// Live: an attached file (outside the project) is read in the default
    /// "Ask first" mode. `cargo test -p agent-runtime live_claude -- --ignored`
    #[tokio::test]
    #[ignore = "uses the real claude CLI and the developer's subscription"]
    async fn live_claude_reads_attachments() {
        let project = std::env::temp_dir().join(format!("agent-rt-live-att-{}", uuid_like()));
        let elsewhere = std::env::temp_dir().join(format!("agent-rt-live-file-{}", uuid_like()));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let note = elsewhere.join("secret.txt");
        std::fs::write(&note, "The code word is MARMALADE.\n").unwrap();

        let store = Arc::new(AgentStore::open_in_memory().unwrap());
        let p = store
            .add_project(project.to_str().unwrap(), Some("Live"))
            .unwrap();
        let chat = store.create_chat(&p.id, "claude").unwrap();
        store.set_chat_model(&chat.id, Some("haiku")).unwrap();
        let (sup, _) = Supervisor::new(None);
        let rt = AgentRuntime::new(store.clone(), sup, Arc::new(Collect::default()));

        let input = UserInput {
            text: "What is the code word in the attached file? Reply with just the word.".into(),
            attachments: vec![note.to_string_lossy().into()],
        };
        rt.send(&chat.id, input).await.unwrap();
        wait_idle(&rt, &chat.id).await;
        let turn = &store.list_turns(&chat.id).unwrap()[0];
        println!(
            "blocks={:?} denied={:?} error={:?}",
            turn.blocks, turn.denied_tools, turn.error
        );
        let text: String = turn
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.to_uppercase().contains("MARMALADE"), "{text}");
    }

    /// Live: the default account's identity comes from `claude auth status`
    /// (no model call, free). Prints plan only, never the email.
    #[tokio::test]
    #[ignore = "uses the real claude CLI"]
    async fn live_claude_default_account_identity() {
        let store = Arc::new(AgentStore::open_in_memory().unwrap());
        let (sup, _) = Supervisor::new(None);
        let rt = AgentRuntime::new(store, sup, Arc::new(Collect::default()));
        let account = rt
            .refresh_account(agent_core::DEFAULT_ACCOUNT_ID)
            .await
            .unwrap();
        println!(
            "logged_in={} plan={:?} has_email={}",
            account.logged_in,
            account.plan,
            account.email.is_some()
        );
        assert!(account.logged_in && account.email.is_some() && account.checked_at.is_some());
    }

    #[tokio::test]
    async fn send_right_away_stops_the_current_turn_and_runs_next() {
        let (rt, _sink, chat_id) = setup(5);
        rt.store
            .set_agent_settings(&agent_core::AgentSettings {
                send_right_away: true,
                ..Default::default()
            })
            .unwrap();
        rt.send(&chat_id, UserInput::plain("slow")).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            rt.send(&chat_id, UserInput::plain("urgent")).await.unwrap(),
            SendOutcome::StoppedCurrent
        );
        wait_idle(&rt, &chat_id).await;
        let turns = rt.store.list_turns(&chat_id).unwrap();
        let summary: Vec<_> = turns
            .iter()
            .map(|t| (t.prompt.as_str(), t.status))
            .collect();
        assert_eq!(summary[0], ("slow", TurnStatus::Interrupted));
        assert_eq!(summary[1].0, "urgent");
    }

    #[tokio::test]
    async fn attachments_are_validated_deduped_and_saved() {
        let (rt, _sink, chat_id) = setup(0);
        let dir = std::env::temp_dir().join(format!("agent-rt-att-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.md");
        std::fs::write(&file, "x").unwrap();
        let f = file.to_string_lossy().to_string();

        let bad = UserInput {
            text: "x".into(),
            attachments: vec!["relative.txt".into()],
        };
        assert!(rt.send(&chat_id, bad).await.is_err());

        let input = UserInput {
            text: String::new(),
            attachments: vec![f.clone(), f.clone()],
        };
        rt.send(&chat_id, input).await.unwrap();
        wait_idle(&rt, &chat_id).await;
        assert_eq!(
            rt.store.list_turns(&chat_id).unwrap()[0].attachments,
            vec![f]
        );
    }

    #[tokio::test]
    async fn turns_record_quota_nudge_once_and_mark_unread() {
        let (rt, sink, chat_id) = setup(0);
        rt.send(&chat_id, UserInput::plain("a")).await.unwrap();
        wait_idle(&rt, &chat_id).await;
        rt.send(&chat_id, UserInput::plain("b")).await.unwrap();
        wait_idle(&rt, &chat_id).await;

        let quotas = rt.store.list_quotas().unwrap();
        assert_eq!(quotas.len(), 1);
        assert_eq!(
            (quotas[0].account_id.as_str(), quotas[0].window.as_str()),
            (agent_core::DEFAULT_ACCOUNT_ID, "five_hour")
        );
        assert_eq!(
            sink.alerts.lock().unwrap().len(),
            1,
            "nudge only when crossing, not on every reading"
        );
        assert!(rt.store.get_chat(&chat_id).unwrap().unread);
        let today = chrono::Local::now().date_naive();
        assert_eq!(
            rt.store
                .usage_stats(agent_core::StatsPeriod::Week, None, today)
                .unwrap()
                .turns,
            2
        );
    }

    #[tokio::test]
    async fn extra_accounts_run_with_their_own_config_dir() {
        let (rt0, _sink, chat_id) = setup(0);
        let root = std::env::temp_dir().join(format!("agent-rt-acct-{}", uuid_like()));
        let rt = AgentRuntime::with_accounts_root(
            rt0.store.clone(),
            rt0.supervisor.clone(),
            rt0.sink.clone(),
            Some(root.clone()),
        );
        rt.set_cli_env("claude", rt0.envs.try_lock().unwrap()["claude"].clone());

        let work = rt.add_account("Work").unwrap();
        let dir = work.config_dir.clone().unwrap();
        assert!(std::path::Path::new(&dir).is_dir() && dir.starts_with(root.to_str().unwrap()));
        rt.store.set_chat_account(&chat_id, &work.id).unwrap();

        rt.send(&chat_id, UserInput::plain("hi")).await.unwrap();
        wait_idle(&rt, &chat_id).await;
        let script_dir = rt.envs.try_lock().unwrap()["claude"]
            .binary
            .parent()
            .unwrap()
            .to_path_buf();
        let seen = std::fs::read_to_string(script_dir.join(".last-config-dir")).unwrap();
        assert_eq!(seen, dir, "turn ran with the account's CLAUDE_CONFIG_DIR");

        rt.remove_account(&work.id).await.unwrap();
        assert!(!std::path::Path::new(&dir).exists(), "config dir deleted");
        assert_eq!(
            rt.store.get_chat(&chat_id).unwrap().account_id,
            agent_core::DEFAULT_ACCOUNT_ID
        );
    }

    /// Live: a schedule's "Run now" goes end to end through real Claude
    /// Code (one tiny haiku call): fresh chat, answer, run closed as Done.
    #[tokio::test]
    #[ignore = "uses the real claude CLI and the developer's subscription"]
    async fn live_claude_scheduled_run() {
        use agent_core::{PermissionMode, Recurrence, ScheduleInput};
        let project = std::env::temp_dir().join(format!("agent-rt-live-sched-{}", uuid_like()));
        std::fs::create_dir_all(&project).unwrap();
        let store = Arc::new(AgentStore::open_in_memory().unwrap());
        let p = store
            .add_project(project.to_str().unwrap(), Some("Live"))
            .unwrap();
        let (sup, _) = Supervisor::new(None);
        let rt = AgentRuntime::new(store.clone(), sup, Arc::new(Collect::default()));
        let s = store
            .create_schedule(&ScheduleInput {
                title: "Ping".into(),
                prompt: "Reply with exactly: scheduled ok".into(),
                project_id: p.id,
                account_id: agent_core::DEFAULT_ACCOUNT_ID.into(),
                model: Some("haiku".into()),
                permission_mode: PermissionMode::Default,
                recurrence: Recurrence::Daily { hour: 3, minute: 0 },
            })
            .unwrap();
        let run = rt.run_schedule_now(&s.id).await.unwrap();
        for _ in 0..800 {
            if store.running_runs().unwrap() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let run = store
            .list_runs(Some(&s.id), 1)
            .unwrap()
            .into_iter()
            .find(|r| r.id == run.id)
            .unwrap();
        let turn = &store.list_turns(run.chat_id.as_ref().unwrap()).unwrap()[0];
        println!("run={:?} blocks={:?}", run.status, turn.blocks);
        assert_eq!(run.status, RunStatus::Done);
        assert!(
            matches!(&turn.blocks[..], [.., Block::Text { text }] if text.contains("scheduled ok"))
        );
    }

    /// Live: plan mode proposes a plan (written under ~/.claude/plans),
    /// approving it switches to Accept edits and the agent carries it out.
    #[tokio::test]
    #[ignore = "uses the real claude CLI and the developer's subscription"]
    async fn live_claude_plan_then_approve() {
        let project = std::env::temp_dir().join(format!("agent-rt-live-plan-{}", uuid_like()));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("a.txt"), "alpha\n").unwrap();
        let store = Arc::new(AgentStore::open_in_memory().unwrap());
        let p = store
            .add_project(project.to_str().unwrap(), Some("Live"))
            .unwrap();
        let chat = store.create_chat(&p.id, "claude").unwrap();
        store.set_chat_model(&chat.id, Some("haiku")).unwrap();
        store
            .set_chat_permission_mode(&chat.id, agent_core::PermissionMode::Plan)
            .unwrap();
        let (sup, _) = Supervisor::new(None);
        let rt = AgentRuntime::new(store.clone(), sup, Arc::new(Collect::default()));

        rt.send(
            &chat.id,
            UserInput::plain(
                "Plan adding a one-line README.md that says what a.txt contains. 2 steps max.",
            ),
        )
        .await
        .unwrap();
        wait_idle(&rt, &chat.id).await;
        let plan = store.list_turns(&chat.id).unwrap()[0].plan.clone();
        println!(
            "plan={:?}",
            plan.as_ref().map(|p| (&p.path, p.markdown.len()))
        );
        assert!(plan.is_some(), "plan proposal detected");
        assert!(
            !project.join("README.md").exists(),
            "plan mode changes nothing"
        );

        rt.approve_plan(&chat.id).await.unwrap();
        wait_idle(&rt, &chat.id).await;
        assert_eq!(
            store.get_chat(&chat.id).unwrap().permission_mode,
            agent_core::PermissionMode::AcceptEdits
        );
        let readme = std::fs::read_to_string(project.join("README.md")).unwrap_or_default();
        println!("README: {readme:?}");
        assert!(!readme.is_empty(), "approved plan was carried out");
    }

    /// Live: a recalled memory actually informs the real agent's answer.
    #[tokio::test]
    #[ignore = "uses the real claude CLI and the developer's subscription"]
    async fn live_claude_uses_recalled_memory() {
        let project = std::env::temp_dir().join(format!("agent-rt-live-mem-{}", uuid_like()));
        std::fs::create_dir_all(&project).unwrap();
        let store = Arc::new(AgentStore::open_in_memory().unwrap());
        let p = store
            .add_project(project.to_str().unwrap(), Some("Live"))
            .unwrap();
        store
            .add_memory(
                Some(&p.id),
                "The deploy codename for this project is OSPREY",
            )
            .unwrap();
        let chat = store.create_chat(&p.id, "claude").unwrap();
        store.set_chat_model(&chat.id, Some("haiku")).unwrap();
        let (sup, _) = Supervisor::new(None);
        let rt = AgentRuntime::new(store.clone(), sup, Arc::new(Collect::default()));
        rt.send(
            &chat.id,
            UserInput::plain("What is the deploy codename? Reply with just the word."),
        )
        .await
        .unwrap();
        wait_idle(&rt, &chat.id).await;
        let turn = &store.list_turns(&chat.id).unwrap()[0];
        let answer: String = turn
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        println!(
            "recalled={:?} answer={answer:?}",
            turn.recalled.iter().map(|r| &r.reason).collect::<Vec<_>>()
        );
        assert!(answer.to_uppercase().contains("OSPREY"));
    }

    mod schedules {
        use super::*;
        use agent_core::{PermissionMode, Recurrence, Schedule, ScheduleInput};
        use chrono::Duration as ChronoDuration;

        fn every_hour(rt: &AgentRuntime, chat_id: &str, title: &str) -> Schedule {
            let project_id = rt.store.get_chat(chat_id).unwrap().project_id;
            rt.store
                .create_schedule(&ScheduleInput {
                    title: title.into(),
                    prompt: format!("do {title}"),
                    project_id,
                    account_id: agent_core::DEFAULT_ACCOUNT_ID.into(),
                    model: Some("haiku".into()),
                    permission_mode: PermissionMode::Plan,
                    recurrence: Recurrence::EveryHours { hours: 1 },
                })
                .unwrap()
        }

        async fn wait_runs_settled(rt: &AgentRuntime) {
            for _ in 0..800 {
                if rt.store.running_runs().unwrap() == 0 && rt.busy.lock().unwrap().is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("runs never settled");
        }

        #[tokio::test]
        async fn a_due_schedule_runs_in_a_fresh_configured_chat_and_finishes() {
            let (rt, sink, chat_id) = setup(0);
            rt.set_battery_probe(|| None);
            let s = every_hour(&rt, &chat_id, "News");
            let due_at = s.next_run_at.unwrap();

            assert_eq!(
                rt.scheduler_tick(due_at - ChronoDuration::seconds(1)).await,
                scheduler::TickReport::default(),
                "not yet"
            );
            let report = rt.scheduler_tick(due_at + ChronoDuration::seconds(5)).await;
            assert_eq!(report.started, 1);
            wait_runs_settled(&rt).await;

            let run = &rt.store.list_runs(Some(&s.id), 5).unwrap()[0];
            assert_eq!(run.status, RunStatus::Done);
            assert!(!run.manual);
            let chat = rt.store.get_chat(run.chat_id.as_ref().unwrap()).unwrap();
            assert!(chat.title.starts_with("News · "), "{}", chat.title);
            assert_eq!(
                (chat.model.as_deref(), chat.permission_mode),
                (Some("haiku"), PermissionMode::Plan)
            );
            assert_eq!(rt.store.list_turns(&chat.id).unwrap()[0].prompt, "do News");
            assert_eq!(
                rt.store.get_schedule(&s.id).unwrap().next_run_at,
                Some(due_at + ChronoDuration::hours(1)),
                "advanced on the grid"
            );
            assert_eq!(sink.finished_runs.lock().unwrap().len(), 1);
        }

        #[tokio::test]
        async fn one_occurrence_is_started_once_across_overlapping_ticks() {
            let (rt, _sink, chat_id) = setup(0);
            rt.set_battery_probe(|| None);
            let s = every_hour(&rt, &chat_id, "Once");
            let at = s.next_run_at.unwrap() + ChronoDuration::seconds(5);

            let (a, b) = tokio::join!(rt.scheduler_tick(at), rt.scheduler_tick(at));
            assert_eq!(a.started + b.started, 1, "one due occurrence, one start");
            // A later tick at the same instant must not re-enqueue it either.
            assert_eq!(rt.scheduler_tick(at).await.started, 0);
            assert_eq!(rt.store.list_runs(Some(&s.id), 10).unwrap().len(), 1);
            wait_runs_settled(&rt).await;
        }

        #[tokio::test]
        async fn very_late_occurrences_are_skipped_not_run() {
            let (rt, _sink, chat_id) = setup(0);
            rt.set_battery_probe(|| None);
            let s = every_hour(&rt, &chat_id, "Late");
            let due_at = s.next_run_at.unwrap();
            let report = rt.scheduler_tick(due_at + ChronoDuration::hours(7)).await;
            assert_eq!((report.started, report.skipped), (0, 1));
            let run = &rt.store.list_runs(Some(&s.id), 5).unwrap()[0];
            assert_eq!(
                (run.status, run.chat_id.as_ref()),
                (RunStatus::Skipped, None)
            );
            assert!(run.note.as_deref().unwrap().contains("wasn't open"));
            assert!(
                rt.store.get_schedule(&s.id).unwrap().next_run_at.unwrap()
                    > due_at + ChronoDuration::hours(7)
            );
        }

        #[tokio::test]
        async fn at_most_two_run_at_once_and_low_battery_pauses() {
            let (rt, sink, chat_id) = setup(2);
            rt.set_battery_probe(|| {
                Some(scheduler::Battery {
                    percent: 7,
                    on_battery: true,
                })
            });
            let ss: Vec<_> = ["A", "B", "C"]
                .iter()
                .map(|t| every_hour(&rt, &chat_id, t))
                .collect();
            let at = ss.iter().map(|s| s.next_run_at.unwrap()).max().unwrap()
                + ChronoDuration::seconds(5);

            let paused = rt.scheduler_tick(at).await;
            assert!(paused.paused_for_battery && paused.started == 0);
            rt.scheduler_tick(at).await;
            assert_eq!(
                sink.paused.lock().unwrap().as_slice(),
                &[7],
                "warned once per low-battery spell"
            );

            rt.set_battery_probe(|| {
                Some(scheduler::Battery {
                    percent: 80,
                    on_battery: true,
                })
            });
            let report = rt.scheduler_tick(at).await;
            assert_eq!((report.started, report.waiting), (2, 1));
            assert!(rt.keeping_awake(), "caffeinate held while agents work");
            wait_runs_settled(&rt).await;
            for _ in 0..200 {
                if !rt.keeping_awake() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(!rt.keeping_awake(), "released when idle");

            assert_eq!(
                rt.scheduler_tick(at).await.started,
                1,
                "the third runs once a slot frees"
            );
            wait_runs_settled(&rt).await;
        }

        #[tokio::test]
        async fn run_now_doesnt_move_the_schedule_and_failures_are_recorded() {
            let (rt, _sink, chat_id) = setup(0);
            let s = every_hour(&rt, &chat_id, "Manual");
            let planned = s.next_run_at;
            let run = rt.run_schedule_now(&s.id).await.unwrap();
            assert!(run.manual);
            wait_runs_settled(&rt).await;
            assert_eq!(rt.store.get_schedule(&s.id).unwrap().next_run_at, planned);

            // A CLI that crashes → the run is Failed with the reason.
            let dir = std::env::temp_dir().join(format!("agent-rt-sched-crash-{}", uuid_like()));
            std::fs::create_dir_all(&dir).unwrap();
            let script = dir.join("claude");
            std::fs::write(
                &script,
                "#!/bin/sh\necho 'Error: not logged in' >&2\nexit 1\n",
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            rt.set_cli_env(
                "claude",
                CliEnv {
                    binary: script,
                    path_env: std::env::var("PATH").unwrap(),
                },
            );
            rt.run_schedule_now(&s.id).await.unwrap();
            wait_runs_settled(&rt).await;
            let latest = &rt.store.list_runs(Some(&s.id), 1).unwrap()[0];
            assert_eq!(latest.status, RunStatus::Failed);
            assert!(latest.note.as_deref().unwrap().contains("not logged in"));
        }
    }

    #[tokio::test]
    async fn skills_list_project_global_and_cli_builtins() {
        use agent_skills::SkillScope;
        let (rt, _sink, chat_id) = setup(0);
        let chat = rt.store.get_chat(&chat_id).unwrap();
        // Remember what the CLI reported (as a turn would).
        rt.store
            .set_cli_commands(&chat.account_id, &["design".into(), "release-notes".into()])
            .unwrap();
        let s = rt
            .save_skill(
                SkillScope::Project,
                &chat.project_id,
                &chat.account_id,
                "release-notes",
                "Write release notes from git history",
                "Steps",
            )
            .unwrap();
        assert!(s
            .path
            .unwrap()
            .contains("/.claude/skills/release-notes/SKILL.md"));

        let all = rt.list_skills(&chat.project_id, &chat.account_id);
        let names: Vec<_> = all.iter().map(|s| (s.name.as_str(), s.scope)).collect();
        assert!(names.contains(&("release-notes", SkillScope::Project)));
        assert!(names.contains(&("design", SkillScope::Builtin)));
        assert_eq!(
            names.iter().filter(|(n, _)| *n == "release-notes").count(),
            1,
            "file skill wins over the CLI name"
        );

        let hits = rt.suggest_skills(
            &chat.project_id,
            &chat.account_id,
            "draft release notes from the git history",
        );
        assert_eq!(hits.len(), 1);
        assert!(rt
            .delete_skill(
                SkillScope::Builtin,
                &chat.project_id,
                &chat.account_id,
                "design"
            )
            .is_err());
        rt.delete_skill(
            SkillScope::Project,
            &chat.project_id,
            &chat.account_id,
            "release-notes",
        )
        .unwrap();
    }

    mod warm_pool {
        use super::*;

        #[tokio::test]
        async fn chat_env_reaches_the_turn_and_never_a_warm_process() {
            let (rt, _sink, chat_id) = setup(0);
            let extras = ChatExtras {
                env: vec![("ORG_TEST_SECRET".into(), "dummy-secret".into())],
                ..Default::default()
            };
            assert!(
                !format!("{extras:?}").contains("dummy-secret"),
                "values stay out of Debug"
            );
            rt.set_chat_extras(&chat_id, Some(extras));
            assert!(
                !rt.prewarm(&chat_id).await,
                "no idle process holds a secret"
            );
            assert_eq!(rt.warm_count().await, 0);
            rt.send(&chat_id, UserInput::plain("ping")).await.unwrap();
            wait_idle(&rt, &chat_id).await;
            let chat = rt.store.get_chat(&chat_id).unwrap();
            let dir = rt
                .store
                .get_project(&chat.project_id)
                .unwrap()
                .path
                .unwrap();
            assert_eq!(
                std::fs::read_to_string(format!("{dir}/.last-config-dir.secret")).unwrap(),
                "dummy-secret"
            );
            assert_eq!(rt.warm_count().await, 0, "not after the turn either");
        }

        #[tokio::test]
        async fn a_matching_warm_process_serves_the_next_turn() {
            let (rt, _sink, chat_id) = setup(0);
            assert!(rt.prewarm(&chat_id).await);
            assert_eq!(rt.warm_count().await, 1);
            assert!(rt.prewarm(&chat_id).await, "already warm: no respawn");
            rt.send(&chat_id, UserInput::plain("ping")).await.unwrap();
            wait_idle(&rt, &chat_id).await;
            assert_eq!(rt.warm_hits(), 1);
            let turn = &rt.store.list_turns(&chat_id).unwrap()[0];
            assert_eq!(
                turn.blocks,
                vec![Block::Text {
                    text: "echo: ping".into()
                }]
            );
            // After the turn the next one is pre-started (now with --resume).
            for _ in 0..100 {
                if rt.warm_count().await == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert_eq!(rt.warm_count().await, 1);
        }

        #[tokio::test]
        async fn a_settings_change_makes_it_stale_and_the_turn_starts_cold() {
            let (rt, _sink, chat_id) = setup(0);
            rt.prewarm(&chat_id).await;
            rt.store.set_chat_model(&chat_id, Some("opus")).unwrap();
            rt.send(&chat_id, UserInput::plain("ping")).await.unwrap();
            wait_idle(&rt, &chat_id).await;
            assert_eq!(rt.warm_hits(), 0);
            assert_eq!(
                rt.store.list_turns(&chat_id).unwrap()[0].status,
                TurnStatus::Done
            );
        }

        #[tokio::test]
        async fn pool_is_capped_expires_and_can_be_turned_off() {
            let (rt, _sink, chat_a) = setup(0);
            let project = rt.store.get_chat(&chat_a).unwrap().project_id;
            let b = rt.store.create_chat(&project, "claude").unwrap().id;
            let c = rt.store.create_chat(&project, "claude").unwrap().id;
            for id in [&chat_a, &b, &c] {
                rt.prewarm(id).await;
            }
            assert_eq!(rt.warm_count().await, warm::MAX_WARM);
            assert_eq!(
                rt.supervisor.list().len(),
                warm::MAX_WARM,
                "evicted ones are killed, not leaked"
            );

            rt.expire_warm(Duration::ZERO).await;
            assert_eq!(rt.warm_count().await, 0);

            rt.store
                .set_agent_settings(&agent_core::AgentSettings {
                    warm_start: false,
                    ..Default::default()
                })
                .unwrap();
            assert!(!rt.prewarm(&chat_a).await);
            assert_eq!(rt.warm_count().await, 0);
        }
    }

    #[tokio::test]
    async fn relevant_memories_reach_the_agent_and_are_recorded() {
        let (rt, _sink, chat_id) = setup(0);
        let project = rt.store.get_chat(&chat_id).unwrap().project_id;
        rt.store
            .add_memory(Some(&project), "Staging runs on Neon Postgres")
            .unwrap();
        rt.send(&chat_id, UserInput::plain("check staging"))
            .await
            .unwrap();
        wait_idle(&rt, &chat_id).await;
        let turn = &rt.store.list_turns(&chat_id).unwrap()[0];
        assert_eq!(
            turn.prompt, "check staging",
            "the shown prompt is only what the user typed"
        );
        assert_eq!(turn.recalled.len(), 1);
        assert!(turn.recalled[0].reason.contains("“staging”"));
        // The fake CLI echoes the first text it got: the memory block led it.
        match &turn.blocks[0] {
            Block::Text { text } => assert!(text.starts_with("echo: Things I"), "{text}"),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn chats_run_through_their_provider_and_unknown_ones_fail_clearly() {
        let (rt, _sink, chat_id) = setup(0);
        let project = rt.store.get_chat(&chat_id).unwrap().project_id;
        let odd = rt.store.create_chat(&project, "not-a-cli").unwrap();
        let err = rt.send(&odd.id, UserInput::plain("hi")).await.unwrap_err();
        assert!(err.contains("doesn't support (not-a-cli)"), "{err}");
        assert!(
            rt.store.list_turns(&odd.id).unwrap().is_empty(),
            "no turn row for an unsupported agent"
        );
    }

    #[tokio::test]
    async fn empty_prompts_are_rejected() {
        let (rt, _sink, chat_id) = setup(0);
        assert!(rt.send(&chat_id, UserInput::plain("   ")).await.is_err());
    }
}
