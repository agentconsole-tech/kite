//! # agent-core
//!
//! The vocabulary of the agent workspace — what a *project* and a *chat*
//! are — with no idea how they're stored, displayed, or run. Same role as
//! `brain/memory`: pure data shapes every other crate agrees on, so
//! `agent-store` (SQLite) and the app's TS layer never invent their own.
//!
//! Serialized `camelCase` because these cross Tauri IPC straight into
//! React (`app/src/types/agent.ts` mirrors them field-for-field) and Kite's
//! TS types are camelCase throughout.
//!
//! Three groups of types:
//! - **Persisted shapes** — [`Project`], [`Chat`], [`Turn`] (+ [`Block`],
//!   [`Usage`]). A `Turn` is *render-ready*: the runtime folds raw provider
//!   output into it, so the UI just draws blocks (core principle: Rust
//!   computes, TS renders).
//! - **[`AgentEvent`]** — the provider-neutral stream every adapter
//!   (`agent-providers`) normalizes its CLI's output into (PRD §11, widened
//!   with block keys so token deltas can be routed to the right block).
//! - Small enums with stable wire names ([`ChatStatus`], [`TurnStatus`],
//!   [`PermissionMode`]).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Name of the project that always exists (PRD PR-1). Created by
/// `agent_store::AgentStore::open` if missing; it has no folder, so a chat
/// in it runs in the user's home directory.
pub const DEFAULT_PROJECT_NAME: &str = "Default";

/// A place agents work: usually a folder on disk (a repo), plus the
/// Default project which has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    /// Display name; defaults to the folder's basename when added from a
    /// folder picker, editable afterwards.
    pub name: String,
    /// Absolute folder the agent runs in. `None` only for the Default
    /// project. Removing a project never touches this folder (PR-2).
    pub path: Option<String>,
    /// True for exactly one row — the auto-created Default project, which
    /// can be renamed but not removed.
    pub is_default: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Lifecycle of a chat's agent session (PLAN 2.e state machine:
/// `idle → running → (waiting) → idle | error`). Persisted so the
/// Dashboard can count "Running" / "Waiting on you" across restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatStatus {
    /// No turn in progress. Every chat starts here, and every chat is
    /// reset here on app start (no session survives a restart running).
    Idle,
    /// A turn is streaming.
    Running,
    /// The agent asked a question or needs a permission decision.
    Waiting,
    /// The last turn failed; the next send clears it.
    Error,
}

impl ChatStatus {
    /// Stable lowercase name used as the SQLite column value.
    pub fn as_str(self) -> &'static str {
        match self {
            ChatStatus::Idle => "idle",
            ChatStatus::Running => "running",
            ChatStatus::Waiting => "waiting",
            ChatStatus::Error => "error",
        }
    }

    /// Inverse of [`as_str`](Self::as_str). Unknown values (a newer
    /// build's status read by an older one) degrade to `Idle` rather than
    /// failing the whole query.
    pub fn parse(s: &str) -> Self {
        match s {
            "running" => ChatStatus::Running,
            "waiting" => ChatStatus::Waiting,
            "error" => ChatStatus::Error,
            _ => ChatStatus::Idle,
        }
    }
}

/// One conversation with one agent, inside one project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    pub id: String,
    pub project_id: String,
    /// Shown in tabs and the sidebar. Auto-titled from the first prompt in
    /// Phase 2; "New chat" until then.
    pub title: String,
    /// Provider id (`"claude"`, later `"codex"`, …). Plain string, not an
    /// enum, so adding a provider never needs a migration.
    pub provider: String,
    /// The provider's own session id, captured from its stream, used to
    /// resume after a restart (AG-13). `None` until the first turn.
    pub session_id: Option<String>,
    pub status: ChatStatus,
    /// Archived chats are hidden from the sidebar but kept on disk.
    pub archived: bool,
    /// What the agent may do without asking (chosen in the composer).
    pub permission_mode: PermissionMode,
    /// Model alias/id passed to the CLI (`--model`); `None` = CLI default.
    pub model: Option<String>,
    /// Reasoning effort (`--effort`: low…max); `None` = CLI default.
    pub effort: Option<String>,
    /// Which login this chat runs as. Fixed once the chat has a session
    /// (a session lives in one account's config dir).
    pub account_id: String,
    /// The latest turn finished while the chat wasn't open (AG: "Unread
    /// answer"). Cleared by `mark_chat_read`.
    pub unread: bool,
    pub created_at: DateTime<Utc>,
    /// Bumped on rename and (Phase 2) on every turn; the sidebar sorts by it.
    pub updated_at: DateTime<Utc>,
}

/// Id of the built-in account: the user's own Claude Code login
/// (`~/.claude`, no `CLAUDE_CONFIG_DIR`). Always exists, can't be removed.
pub const DEFAULT_ACCOUNT_ID: &str = "claude-default";

/// One provider login (PRD §8.4). Extra accounts each get their own CLI
/// config dir under Kite's app data; identity fields are read only from the
/// CLI's own `auth status` output, never entered by hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub provider: String,
    /// User-editable name ("Work", "Personal").
    pub label: String,
    /// `CLAUDE_CONFIG_DIR` for this account; `None` = the default login.
    pub config_dir: Option<String>,
    pub is_default: bool,
    pub logged_in: bool,
    pub email: Option<String>,
    /// Subscription type as reported by the CLI (`pro`, `max`, …).
    pub plan: Option<String>,
    /// When identity was last read from the CLI.
    pub checked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// Identity as reported by a provider CLI (`claude auth status --json`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    pub logged_in: bool,
    pub email: Option<String>,
    pub plan: Option<String>,
}

/// Latest known quota use for one account and window (`five_hour`,
/// `seven_day`), from the CLI's own rate-limit events (PLAN 4.d). Only as
/// fresh as the last turn that ran on that account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaSnapshot {
    pub account_id: String,
    pub window: String,
    /// 0.0–1.0.
    pub utilization: f64,
    /// Unix seconds.
    pub resets_at: i64,
    pub observed_at: DateTime<Utc>,
}

/// Dashboard period filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StatsPeriod {
    Week,
    Month,
    All,
}

/// One day of activity (local calendar day, `YYYY-MM-DD`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayPoint {
    pub day: String,
    pub tokens: u64,
    pub turns: u64,
}

/// A named slice (model, project, turn-length bucket).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Share {
    pub name: String,
    pub tokens: u64,
    pub turns: u64,
}

/// Everything the Dashboard's usage sections show, for one period and
/// (optionally) one account. Computed entirely in agent-store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageStats {
    /// Fresh + cached input.
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub turns: u64,
    pub chats: u64,
    pub projects: u64,
    pub cost_usd: f64,
    /// One entry per day in the period, zeros included, oldest first.
    pub daily: Vec<DayPoint>,
    /// Turns per local hour of day, index 0–23.
    pub hourly: Vec<u64>,
    /// Busiest hour, if any turns.
    pub peak_hour: Option<u8>,
    /// Largest first.
    pub by_model: Vec<Share>,
    /// Largest first.
    pub by_project: Vec<Share>,
    /// Fixed buckets in order (`<10s`, `10–30s`, …); `tokens` unused (0).
    pub turn_length: Vec<Share>,
    pub avg_turn_ms: Option<u64>,
}

/// One row of the Dashboard's agents table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRow {
    pub chat: Chat,
    pub project_name: String,
    pub last_turn_at: Option<DateTime<Utc>>,
    pub model: Option<String>,
    /// Share of the model's context window the last turn used (0–1).
    pub context_used: Option<f64>,
}

// ─── Scheduler (PLAN Phase 5) ───────────────────────────────────────────────

/// When a schedule fires. Calendar variants are **local wall-clock** times
/// ("every weekday at 09:00" means 09:00 where the user is, across DST);
/// [`next_after`](Recurrence::next_after) converts to UTC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Recurrence {
    /// Exactly once, at this instant.
    Once {
        at: DateTime<Utc>,
    },
    Daily {
        hour: u32,
        minute: u32,
    },
    /// Monday–Friday.
    Weekdays {
        hour: u32,
        minute: u32,
    },
    Weekly {
        weekday: chrono::Weekday,
        hour: u32,
        minute: u32,
    },
    /// Every `hours` hours, counted from the previous scheduled time (or
    /// creation), so runs don't drift with how late each one started.
    EveryHours {
        hours: u32,
    },
}

impl Recurrence {
    /// The first fire time strictly after `after`. `anchor` is the
    /// previous scheduled time (for `EveryHours`; ignored otherwise).
    /// `None` when there is no future occurrence (a past `Once`).
    ///
    /// DST: a local time that doesn't exist that day (spring-forward gap)
    /// fires just after the gap, shifted by it (02:30 → 03:30), like cron;
    /// skipping the day instead made a weekly job silently miss a whole
    /// week (caught by running the tests under `TZ=America/New_York`). A
    /// time that exists twice (fall-back) uses the earlier instant, so a
    /// job never fires twice.
    pub fn next_after(&self, after: DateTime<Utc>, anchor: DateTime<Utc>) -> Option<DateTime<Utc>> {
        use chrono::{Datelike, Local, TimeZone};
        let (hour, minute) = match self {
            Recurrence::Once { at } => return (*at > after).then_some(*at),
            Recurrence::EveryHours { hours } => {
                let step = chrono::Duration::hours((*hours).max(1) as i64);
                let mut t = anchor;
                while t <= after {
                    t += step;
                }
                return Some(t);
            }
            Recurrence::Daily { hour, minute }
            | Recurrence::Weekdays { hour, minute }
            | Recurrence::Weekly { hour, minute, .. } => (*hour, *minute),
        };
        let mut day = after.with_timezone(&Local).date_naive();
        // 8 days covers every weekly pattern; a few extra absorb DST gaps.
        for _ in 0..16 {
            let day_ok = match self {
                Recurrence::Weekdays { .. } => {
                    !matches!(day.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun)
                }
                Recurrence::Weekly { weekday, .. } => day.weekday() == *weekday,
                _ => true,
            };
            if day_ok {
                if let Some(naive) = day.and_hms_opt(hour, minute, 0) {
                    // In a gap, step forward 15 min at a time (gaps are
                    // ≤ 1h in practice; 3h bounds the search).
                    let local = (0..=12)
                        .map(|i| naive + chrono::Duration::minutes(15 * i))
                        .find_map(|n| Local.from_local_datetime(&n).earliest());
                    if let Some(local) = local {
                        let t = local.with_timezone(&Utc);
                        if t > after {
                            return Some(t);
                        }
                    }
                }
            }
            day = day.succ_opt()?;
        }
        None
    }

    /// Hours/minutes must be on the clock; intervals at least an hour.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Recurrence::Daily { hour, minute }
            | Recurrence::Weekdays { hour, minute }
            | Recurrence::Weekly { hour, minute, .. }
                if *hour > 23 || *minute > 59 =>
            {
                Err("Pick a time between 00:00 and 23:59".into())
            }
            Recurrence::EveryHours { hours } if *hours == 0 || *hours > 24 * 7 => {
                Err("Repeat every 1 to 168 hours".into())
            }
            _ => Ok(()),
        }
    }
}

/// A saved "run this prompt in this project on this schedule" (PRD §7.3).
/// Each run starts a fresh chat, so runs never share context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub project_id: String,
    pub account_id: String,
    pub model: Option<String>,
    pub permission_mode: PermissionMode,
    pub recurrence: Recurrence,
    pub enabled: bool,
    /// Next fire time; `None` once a `Once` schedule has run.
    pub next_run_at: Option<DateTime<Utc>>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// What the create/edit form sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleInput {
    pub title: String,
    pub prompt: String,
    pub project_id: String,
    pub account_id: String,
    pub model: Option<String>,
    pub permission_mode: PermissionMode,
    pub recurrence: Recurrence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStatus {
    Running,
    Done,
    Failed,
    /// Not run: missed by more than the catch-up window, or paused (battery).
    Skipped,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Running => "running",
            RunStatus::Done => "done",
            RunStatus::Failed => "failed",
            RunStatus::Skipped => "skipped",
        }
    }
}

/// One firing of a schedule (the History tab, SC-4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRun {
    pub id: String,
    pub schedule_id: String,
    /// Copied at run time so history still reads well after a rename/delete.
    pub schedule_title: String,
    /// The chat the run created (open it to see the answer).
    pub chat_id: Option<String>,
    pub status: RunStatus,
    /// The occurrence this run is for (may be earlier than `started_at`).
    pub scheduled_for: DateTime<Utc>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Why it failed or was skipped.
    pub note: Option<String>,
    /// True for "Run now" (doesn't move the schedule).
    pub manual: bool,
}

/// What the user sends: text plus attached files (PRD §11 `UserInput`).
/// Each provider decides how attachments reach its CLI.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInput {
    pub text: String,
    /// Absolute file paths.
    #[serde(default)]
    pub attachments: Vec<String>,
}

impl UserInput {
    /// Text only, no attachments.
    pub fn plain(text: impl Into<String>) -> Self {
        UserInput {
            text: text.into(),
            attachments: Vec::new(),
        }
    }
}

/// User preferences for the agent workspace (Settings → Agents).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentSettings {
    /// Sending while an agent works stops the current turn and runs the new
    /// message next, instead of queueing it (PRD AG-5). Off by default.
    pub send_right_away: bool,
    /// Selecting text in the terminal copies it. On by default.
    pub copy_on_select: bool,
    /// Hold off idle sleep while any agent works (PRD "Caffeinate"). On.
    pub keep_awake: bool,
    /// System notifications for finished agents / schedule results when
    /// Kite isn't focused (NO-1/NO-2). Off by default — calm by default.
    pub notifications: bool,
    /// Pre-start a chat's next turn process for faster replies (6.d). On.
    pub warm_start: bool,
}

impl Default for AgentSettings {
    fn default() -> Self {
        AgentSettings {
            send_right_away: false,
            copy_on_select: true,
            keep_awake: true,
            notifications: false,
            warm_start: true,
        }
    }
}

/// Which chats a sidebar list shows (PRD AG-3: `Current | Active | All`).
/// Archived chats are never included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChatScope {
    /// Chats in one project.
    #[serde(rename_all = "camelCase")]
    Project { project_id: String },
    /// Chats doing something right now (running or waiting), any project.
    Active,
    /// Every chat in every project.
    All,
}

/// Counts for the sidebar filter badge and the Dashboard status tiles.
/// Archived chats excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatCounts {
    pub total: u64,
    pub running: u64,
    pub waiting: u64,
    pub errored: u64,
    /// Chats whose latest answer hasn't been looked at.
    pub unread: u64,
    pub projects: u64,
}

impl ChatCounts {
    /// What the `Active (n)` filter shows.
    pub fn active(&self) -> u64 {
        self.running + self.waiting
    }
}

/// The Agents page's open tabs, restored on launch (PRD AG-2). Always
/// consistent: every chat exists and isn't archived, no duplicates, and
/// `active_chat_id` is one of `chats` (or `None` when empty).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTabs {
    pub chats: Vec<Chat>,
    pub active_chat_id: Option<String>,
}

/// How much the agent may do without asking. Maps 1:1 onto Claude Code's
/// `--permission-mode`. In non-interactive runs nobody can answer a
/// prompt, so anything needing approval is *denied* (and reported in the
/// turn) rather than waiting forever. `bypassPermissions` is deliberately
/// not offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    /// Read and search freely; edits and shell commands are denied.
    #[default]
    Default,
    /// Also edit files in the project without asking.
    AcceptEdits,
    /// Plan only: explore and propose, change nothing.
    Plan,
}

impl PermissionMode {
    /// Wire/DB name, identical to the CLI flag value.
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionMode::Default => "default",
            PermissionMode::AcceptEdits => "acceptEdits",
            PermissionMode::Plan => "plan",
        }
    }

    /// The value for Claude Code's `--permission-mode`. Our "Ask first" is
    /// the CLI's `manual` (2.1.310 no longer lists `default` among its
    /// choices; it still accepts it, but `manual` is the documented name).
    pub fn cli_value(self) -> &'static str {
        match self {
            PermissionMode::Default => "manual",
            other => other.as_str(),
        }
    }

    /// Inverse of [`as_str`](Self::as_str); unknown values fall back to the
    /// safest mode.
    pub fn parse(s: &str) -> Self {
        match s {
            "acceptEdits" => PermissionMode::AcceptEdits,
            "plan" => PermissionMode::Plan,
            _ => PermissionMode::Default,
        }
    }
}

/// Lifecycle of one prompt → answer exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnStatus {
    /// Streaming now.
    Running,
    /// Finished normally.
    Done,
    /// Stopped by the user, or cut off by an app restart.
    Interrupted,
    /// The CLI reported an error or exited without a result.
    Error,
}

impl TurnStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TurnStatus::Running => "running",
            TurnStatus::Done => "done",
            TurnStatus::Interrupted => "interrupted",
            TurnStatus::Error => "error",
        }
    }
}

/// Token counts for a turn, as the provider reported them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
}

impl Usage {
    /// Everything the model read this turn (fresh + cached input).
    pub fn total_input(&self) -> u64 {
        self.input_tokens + self.cache_read_tokens + self.cache_write_tokens
    }
}

/// One piece of an assistant answer, in display order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Block {
    /// Markdown text.
    Text { text: String },
    /// The model thought. Claude Code redacts the content, so only an
    /// estimated size is known.
    #[serde(rename_all = "camelCase")]
    Thinking { est_tokens: u64 },
    /// A tool call and (once finished) its result.
    #[serde(rename_all = "camelCase")]
    Tool {
        id: String,
        /// Raw tool name (`Read`, `Bash`, …).
        name: String,
        /// One-line human label ("Read src/main.rs", "Ran `npm test`").
        summary: String,
        /// Full detail behind the summary (whole command, full path), if any.
        detail: Option<String>,
        /// Tool output, truncated for display.
        output: Option<String>,
        is_error: bool,
        /// True once a result arrived.
        done: bool,
    },
}

/// One prompt and everything the agent did in response. Render-ready.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub id: String,
    pub chat_id: String,
    /// 1-based position within the chat.
    pub seq: i64,
    pub prompt: String,
    /// Account the turn ran as (for per-account usage). `default` so older
    /// saved turns still load.
    #[serde(default)]
    pub account_id: Option<String>,
    /// Absolute paths of files attached to the prompt. `default` so turns
    /// saved before attachments existed still load.
    #[serde(default)]
    pub attachments: Vec<String>,
    pub status: TurnStatus,
    pub blocks: Vec<Block>,
    pub model: Option<String>,
    pub usage: Option<Usage>,
    /// Model's context window, for "context used" bars.
    pub context_window: Option<u64>,
    pub cost_usd: Option<f64>,
    pub duration_ms: Option<u64>,
    /// Tools the agent wanted but wasn't allowed to use (permission mode).
    pub denied_tools: Vec<String>,
    /// User-readable failure, when `status` is `Error`.
    pub error: Option<String>,
    /// A plan the agent proposed this turn (plan mode), for approval.
    #[serde(default)]
    pub plan: Option<PlanProposal>,
    /// Memories given to the agent with this prompt, and why (6.e).
    #[serde(default)]
    pub recalled: Vec<RecalledMemory>,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}

/// A plan written in plan mode (PLAN 6.a). Claude Code 2.1.310 doesn't
/// call an ExitPlanMode tool in `-p` runs: it writes the plan to
/// `<config dir>/plans/<slug>.md`, so that file is the proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanProposal {
    pub path: String,
    pub markdown: String,
}

/// Something the user asked agents to remember (PLAN 6.e).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub id: String,
    /// `None` = every project.
    pub project_id: Option<String>,
    pub text: String,
    /// Always given to the agent (within budget), not only when relevant.
    pub pinned: bool,
    pub use_count: u64,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A memory recalled for a turn, with the reason shown in "why recalled".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecalledMemory {
    pub id: String,
    pub text: String,
    /// "Pinned" or "Matched “deploy”, “railway”".
    pub reason: String,
}

/// A model choice for the composer's picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    /// Value passed to the CLI (alias or full id).
    pub id: String,
    pub label: String,
    /// Short hint ("newest", "fastest").
    pub note: Option<String>,
}

/// What a provider lets the user pick (6.a "Model · Effort").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOptions {
    pub provider: String,
    pub models: Vec<ModelOption>,
    /// Effort levels, lowest first; empty if the CLI has no effort control.
    pub efforts: Vec<String>,
}

/// What kind of block a provider is starting.
#[derive(Debug, Clone, PartialEq)]
pub enum BlockKind {
    Text,
    Thinking,
    Tool { id: String, name: String },
}

/// Provider-neutral stream event. Adapters translate their CLI's output
/// into these; `agent-runtime` folds them into a [`Turn`]. `key`s are
/// opaque per-block identifiers chosen by the adapter (unique within a
/// turn) so deltas can find their block.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// The CLI started (or resumed) a session. `commands` = the skills and
    /// slash commands it reports as available (for the `/` picker).
    Session {
        session_id: String,
        model: Option<String>,
        commands: Vec<String>,
    },
    /// A new block began streaming.
    BlockStart { key: String, kind: BlockKind },
    /// Text appended to a streaming text block.
    TextDelta { key: String, text: String },
    /// Thinking progressed (size estimate only).
    ThinkingDelta { key: String, est_tokens: u64 },
    /// A tool call's complete input is known.
    ToolInput {
        id: String,
        name: String,
        input: Value,
    },
    /// A tool finished.
    ToolResult {
        id: String,
        output: String,
        is_error: bool,
    },
    /// A complete assistant text block. Only used when the same message
    /// was *not* streamed (fallback), to avoid duplicating text.
    AssistantText { message_id: String, text: String },
    /// Subscription quota snapshot (feeds the Dashboard in Phase 4).
    RateLimit {
        window: String,
        utilization: f64,
        resets_at: i64,
    },
    /// The turn's final summary.
    Result {
        is_error: bool,
        text: Option<String>,
        duration_ms: Option<u64>,
        usage: Option<Usage>,
        cost_usd: Option<f64>,
        model: Option<String>,
        context_window: Option<u64>,
        denied_tools: Vec<String>,
        session_id: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_status_round_trips_and_degrades_unknown_to_idle() {
        for s in [
            ChatStatus::Idle,
            ChatStatus::Running,
            ChatStatus::Waiting,
            ChatStatus::Error,
        ] {
            assert_eq!(ChatStatus::parse(s.as_str()), s);
        }
        assert_eq!(ChatStatus::parse("from-the-future"), ChatStatus::Idle);
    }

    #[test]
    fn serializes_camel_case_for_the_ts_layer() {
        let p = Project {
            id: "p1".into(),
            name: "Default".into(),
            path: None,
            is_default: true,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("\"isDefault\":true"), "{json}");
        assert!(json.contains("\"createdAt\""), "{json}");
    }

    #[test]
    fn permission_mode_wire_names_match_the_cli() {
        for m in [
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::Plan,
        ] {
            assert_eq!(PermissionMode::parse(m.as_str()), m);
            assert_eq!(serde_json::to_value(m).unwrap(), m.as_str());
        }
        assert_eq!(
            PermissionMode::parse("bypassPermissions"),
            PermissionMode::Default
        );
    }

    mod recurrence {
        use super::super::*;
        use chrono::{Local, TimeZone, Weekday};

        fn local(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
            Local
                .with_ymd_and_hms(y, m, d, h, min, 0)
                .earliest()
                .unwrap()
                .with_timezone(&Utc)
        }

        #[test]
        fn daily_is_strictly_after_and_local() {
            let r = Recurrence::Daily { hour: 9, minute: 0 };
            let t = local(2026, 10, 26, 8, 0);
            assert_eq!(r.next_after(t, t), Some(local(2026, 10, 26, 9, 0)));
            let at_nine = local(2026, 10, 26, 9, 0);
            assert_eq!(
                r.next_after(at_nine, at_nine),
                Some(local(2026, 10, 27, 9, 0)),
                "strictly after"
            );
        }

        #[test]
        fn weekdays_skip_the_weekend_and_weekly_finds_its_day() {
            // 2026-10-30 is a Friday.
            let fri_evening = local(2026, 10, 30, 18, 0);
            let wd = Recurrence::Weekdays {
                hour: 9,
                minute: 30,
            };
            assert_eq!(
                wd.next_after(fri_evening, fri_evening),
                Some(local(2026, 11, 2, 9, 30)),
                "Monday"
            );
            let wk = Recurrence::Weekly {
                weekday: Weekday::Wed,
                hour: 2,
                minute: 2,
            };
            assert_eq!(
                wk.next_after(fri_evening, fri_evening),
                Some(local(2026, 11, 4, 2, 2))
            );
        }

        #[test]
        fn every_hours_counts_from_the_anchor_without_drift() {
            let anchor = Utc.with_ymd_and_hms(2026, 10, 26, 0, 0, 0).unwrap();
            let r = Recurrence::EveryHours { hours: 6 };
            let late = anchor + chrono::Duration::minutes(7 * 60 + 13);
            assert_eq!(
                r.next_after(late, anchor),
                Some(anchor + chrono::Duration::hours(12))
            );
        }

        #[test]
        fn once_has_no_future_after_it_passes() {
            let at = Utc.with_ymd_and_hms(2026, 10, 26, 12, 0, 0).unwrap();
            let r = Recurrence::Once { at };
            assert_eq!(
                r.next_after(at - chrono::Duration::seconds(1), at),
                Some(at)
            );
            assert_eq!(r.next_after(at, at), None);
        }

        #[test]
        fn never_returns_a_time_at_or_before_after() {
            // Property-style sweep across a year of hours: whatever the DST
            // transitions in the local zone, the next time is in the future
            // and within 8 days for calendar rules.
            let rules = [
                Recurrence::Daily {
                    hour: 2,
                    minute: 30,
                },
                Recurrence::Weekdays { hour: 1, minute: 0 },
                Recurrence::Weekly {
                    weekday: Weekday::Sun,
                    hour: 2,
                    minute: 30,
                },
            ];
            let mut t = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
            let end = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
            while t < end {
                for r in &rules {
                    let next = r
                        .next_after(t, t)
                        .expect("calendar rules always have a next time");
                    assert!(
                        next > t && next - t <= chrono::Duration::days(8),
                        "{r:?} at {t}: {next}"
                    );
                }
                t += chrono::Duration::hours(5);
            }
        }

        #[test]
        fn spring_forward_gap_runs_after_the_gap_not_a_week_later() {
            // Only meaningful where 2026-03-08 02:30 doesn't exist; run the
            // suite under TZ=America/New_York to exercise it (see docs).
            let r = Recurrence::Weekly {
                weekday: Weekday::Sun,
                hour: 2,
                minute: 30,
            };
            let before = Utc.with_ymd_and_hms(2026, 3, 1, 9, 0, 0).unwrap();
            let next = r.next_after(before, before).unwrap();
            assert!(next - before <= chrono::Duration::days(8), "{next}");
        }

        #[test]
        fn validates_clock_values() {
            assert!(Recurrence::Daily {
                hour: 24,
                minute: 0
            }
            .validate()
            .is_err());
            assert!(Recurrence::EveryHours { hours: 0 }.validate().is_err());
            assert!(Recurrence::Weekly {
                weekday: Weekday::Mon,
                hour: 23,
                minute: 59
            }
            .validate()
            .is_ok());
        }

        #[test]
        fn wire_shape() {
            let r = Recurrence::Weekly {
                weekday: Weekday::Mon,
                hour: 9,
                minute: 0,
            };
            assert_eq!(
                serde_json::to_string(&r).unwrap(),
                r#"{"kind":"weekly","weekday":"Mon","hour":9,"minute":0}"#
            );
        }
    }

    #[test]
    fn blocks_are_tagged_by_kind() {
        let b = Block::Thinking { est_tokens: 5 };
        assert_eq!(
            serde_json::to_string(&b).unwrap(),
            r#"{"kind":"thinking","estTokens":5}"#
        );
    }
}
