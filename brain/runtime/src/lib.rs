//! # brain-runtime
//!
//! Everything Brain does except speech-to-text, as a plain Rust library
//! with no HTTP and no Tauri — the same shape as `../agent`'s crates. The
//! Kite app owns one [`Brain`] (`app/src-tauri/src/brain.rs`) and calls its
//! methods from one-line Tauri commands; voice lives in `../voice` as its
//! own tiny server so the Moonshine model and ONNX Runtime stay out of the app.
//!
//! It owns no memory logic and no LLM logic itself — that's `memory`,
//! `pipeline` and `llm`. This crate is the wiring: the SQLite stores, the
//! chat flow ([`Brain::send`]: reminder → normal reply), the user's goals
//! ([`Brain::goals`]), and three background loops ([`Brain::start_loops`]):
//! reminders (10s), goal wakeups (15 min) and memory consolidation (5 min).
//! Whatever a loop posts is also announced on [`Brain::subscribe`], so the
//! app pushes it to the UI instead of the UI polling. Scheduled and repeating work is not
//! here — that's the agent Scheduler (`agent-runtime`). Neither are
//! people you stay in touch with — that's the root `people` crate.
//!
//! The LLM is `llm::AgentClient`: whichever agent CLI is installed (Claude
//! Code today), with its own sign-in. If none is installed, Brain still
//! opens (history is readable) and every LLM step
//! fails with a plain "install an agent CLI" error instead of crashing
//! the app.

mod chat;
mod goal_store;
mod goals;
mod loops;
mod models;
mod reminder_store;
mod semantic_store;
mod sqlite_support;
mod store;

use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;
use llm::{AgentClient, ChatMessage, LlmClient};
use memory::{EpisodicStore, InMemoryProceduralStore};
use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

pub use chat::Reply;
pub use goals::{GoalStatusView, GoalView};
pub use models::{ModelChoice, ModelSettings};
/// Types the commands return, so the app needn't depend on `memory`.
pub use memory::Episode;

use goal_store::SqliteGoalStore;
use models::{Clients, SettingsStore};
use reminder_store::SqliteReminderStore;
use semantic_store::SqliteSemanticStore;
use store::SqliteEpisodicStore;

pub struct Brain {
    store: SqliteEpisodicStore,
    /// The detected agent CLI, the template each model's client is cloned
    /// from; `None` when none is installed (or in tests).
    base: Option<AgentClient>,
    /// The reply and background clients in use ([`Brain::set_models`] swaps them).
    clients: RwLock<Clients>,
    /// `settings` table: the saved model choices.
    settings: SettingsStore,
    /// Name of the agent CLI in use ("Claude Code"), `None` if none found.
    agent: Option<&'static str>,
    /// SQLite-backed, so pending reminders survive a restart.
    reminders: SqliteReminderStore,
    /// Facts about the user, filled by the consolidation loop.
    semantic: SqliteSemanticStore,
    /// The user's goals: learned by consolidation, edited in the Goals
    /// panel, read by the goal wakeup loop and the chat system prompt.
    goal: SqliteGoalStore,
    /// Noticed habits; in-memory for now.
    procedural: InMemoryProceduralStore,
    /// Backs [`Brain::stats`]; reused so per-process CPU% has a previous
    /// refresh to diff against.
    sysinfo: Mutex<System>,
    pid: Pid,
    /// Messages Brain posted on its own; see [`Brain::subscribe`].
    events: tokio::sync::broadcast::Sender<Proactive>,
    /// Set once [`Brain::start_loops`] has spawned the background loops, so a
    /// second call can't double them (and double every reminder).
    loops_started: std::sync::atomic::AtomicBool,
}

/// Why Brain spoke first.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProactiveKind {
    /// A reminder the user asked for came due.
    Reminder,
    /// One of the user's goals had gone quiet.
    Goal,
}

/// A message a background loop just saved to the thread, with no user
/// message before it. `text` is what was saved, so it can double as a
/// system notification body.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Proactive {
    pub kind: ProactiveKind,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct ModelStats {
    pub loaded: bool,
    pub size_mb: f64,
}

/// CPU/RAM of the process Brain runs in (the Kite app) plus the LLM's
/// state. Whisper's numbers come from the voice server, not from here.
#[derive(Debug, Serialize)]
pub struct Stats {
    pub cpu_percent: f32,
    pub memory_mb: f64,
    pub num_cpus: usize,
    /// `loaded` = an agent CLI was found; `size_mb` is always 0 (no local
    /// model file).
    pub llm: ModelStats,
}

impl Brain {
    /// Opens (creating if needed) `<data_dir>/brain.sqlite3` and wires the
    /// stores to `llm`. Blocking (SQLite open); cheap. `llm = None` means no
    /// agent CLI is installed — see the crate doc. Replies and background
    /// calls use the saved models (`models.rs`), defaulting to `llm`'s own
    /// model for replies and the provider's fastest one for background work.
    pub fn open(data_dir: &Path, llm: Option<AgentClient>) -> anyhow::Result<Arc<Self>> {
        let agent = llm.as_ref().map(|c| c.provider_name());
        Self::build(data_dir, llm, agent, None)
    }

    /// [`Brain::open`] with any `LlmClient` (tests use a fixed-response one),
    /// used for both replies and background calls; models can't be changed.
    pub fn open_with(data_dir: &Path, llm: Box<dyn LlmClient>, agent: Option<&'static str>) -> anyhow::Result<Arc<Self>> {
        Self::build(data_dir, None, agent, Some(Arc::from(llm)))
    }

    fn build(data_dir: &Path, base: Option<AgentClient>, agent: Option<&'static str>, fixed: Option<Arc<dyn LlmClient>>) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(data_dir)?;
        let db = data_dir.join("brain.sqlite3");
        let settings = SettingsStore::open(&db)?;
        let clients = match (&base, fixed) {
            (_, Some(fixed)) => Clients { reply: fixed.clone(), quick: fixed },
            (Some(base), None) => {
                let (reply, quick) = models::resolve(&settings, base)?;
                models::clients_for(base, &reply, &quick)
            }
            (None, None) => {
                let none: Arc<dyn LlmClient> = Arc::new(NoAgent);
                Clients { reply: none.clone(), quick: none }
            }
        };
        Ok(Arc::new(Self {
            store: SqliteEpisodicStore::open(&db)?,
            base,
            clients: RwLock::new(clients),
            settings,
            agent,
            reminders: SqliteReminderStore::open(&db)?,
            semantic: SqliteSemanticStore::open(&db)?,
            goal: SqliteGoalStore::open(&db)?,
            procedural: InMemoryProceduralStore::new(),
            sysinfo: Mutex::new(System::new_all()),
            pid: sysinfo::get_current_pid().map_err(|e| anyhow::anyhow!("own pid: {e}"))?,
            events: tokio::sync::broadcast::channel(16).0,
            loops_started: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    /// A feed of messages Brain posts on its own (fired reminders, goal
    /// nudges), each sent once, after it's saved. Lagging receivers drop
    /// the oldest; the thread in SQLite is the source of truth.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Proactive> {
        self.events.subscribe()
    }

    /// Name of the agent CLI in use, if any.
    pub fn agent(&self) -> Option<&'static str> {
        self.agent
    }

    /// The whole chat thread, oldest first.
    pub async fn messages(&self) -> anyhow::Result<Vec<Episode>> {
        self.store.all().await
    }

    /// Deletes the whole chat thread (hard delete, no undo).
    pub async fn reset(&self) -> anyhow::Result<()> {
        self.store.reset().await
    }

    pub fn stats(&self) -> Stats {
        let mut sys = self.sysinfo.lock().expect("sysinfo mutex poisoned");
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        let (cpu_percent, memory_mb) = match sys.process(self.pid) {
            Some(p) => (p.cpu_usage(), p.memory() as f64 / (1024.0 * 1024.0)),
            None => (0.0, 0.0),
        };
        Stats {
            cpu_percent,
            memory_mb,
            num_cpus: sys.cpus().len(),
            llm: ModelStats { loaded: self.agent.is_some(), size_mb: 0.0 },
        }
    }
}

/// Stand-in LLM when no agent CLI is installed: every call fails with an
/// actionable message, so chat shows an error instead of the app crashing.
struct NoAgent;

#[async_trait]
impl LlmClient for NoAgent {
    async fn chat(&self, _messages: &[ChatMessage]) -> anyhow::Result<String> {
        anyhow::bail!("no agent CLI found — install Claude Code (npm install -g @anthropic-ai/claude-code), sign in with `claude`, then restart Kite")
    }
}
