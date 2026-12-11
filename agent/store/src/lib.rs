//! # agent-store
//!
//! SQLite persistence for the agent workspace: projects, chats and turns
//! (PRD §9); usage aggregates arrive in Phase 4.
//!
//! Design choices:
//! - **One file, WAL mode.** `agent.sqlite3` under the app's data dir. WAL
//!   lets the Dashboard read while a turn is being written, and survives a
//!   crash mid-write (the durability test below kills nothing, but reopens
//!   after dropping a connection mid-session to prove committed rows stay).
//! - **Versioned migrations, hand-rolled.** `schema_version` holds one
//!   integer; [`MIGRATIONS`] is an append-only list run in order inside a
//!   transaction each. Never edit a shipped migration — add a new one.
//! - **Sync API behind a `Mutex<Connection>`.** Every query here is
//!   sub-millisecond on a local file, so callers (Tauri commands) just
//!   lock and go; no async, no pool. Revisit if a query ever gets slow.
//! - **Invariants live here, not in the UI**: the Default project always
//!   exists and can't be removed; the same folder can't be added twice;
//!   a restart resets every chat to `Idle` (no agent process survives the
//!   app, see `agent-supervisor`), and every turn still `running` becomes
//!   `interrupted`.
//! - **A turn is stored whole, as JSON** (`turns.data`), next to the few
//!   columns anything queries on (chat, seq, status). Turns are always
//!   read and written whole and render straight from that JSON; Phase 4's
//!   usage queries get their own aggregate table rather than parsing it.
//!
//! Removing a project deletes only its metadata (and, via `ON DELETE
//! CASCADE`, its chats) — never anything in its folder (PRD PR-2).

use std::fmt;
use std::path::Path;
use std::sync::Mutex;

use agent_core::{
    Account, AgentRow, AgentSettings, AuthStatus, Chat, ChatCounts, ChatScope, ChatStatus,
    DayPoint, Memory, OpenTabs, PermissionMode, Project, QuotaSnapshot, RecalledMemory, RunStatus,
    Schedule, ScheduleInput, ScheduleRun, Share, StatsPeriod, Turn, TurnStatus, UsageStats,
    UserInput, DEFAULT_ACCOUNT_ID, DEFAULT_PROJECT_NAME,
};
use chrono::{DateTime, Duration, Local, NaiveDate, Timelike, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// Append-only schema history. Index + 1 is the version it brings the DB
/// to. Each runs once, in its own transaction.
const MIGRATIONS: &[&str] = &[
    // v1 — projects + chats (PLAN 1.d / 2.a).
    "CREATE TABLE projects (
        id          TEXT PRIMARY KEY,
        name        TEXT NOT NULL,
        path        TEXT UNIQUE,
        is_default  INTEGER NOT NULL DEFAULT 0,
        created_at  TEXT NOT NULL,
        updated_at  TEXT NOT NULL
    );
    CREATE TABLE chats (
        id          TEXT PRIMARY KEY,
        project_id  TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        title       TEXT NOT NULL,
        provider    TEXT NOT NULL,
        session_id  TEXT,
        status      TEXT NOT NULL DEFAULT 'idle',
        archived    INTEGER NOT NULL DEFAULT 0,
        created_at  TEXT NOT NULL,
        updated_at  TEXT NOT NULL
    );
    CREATE INDEX chats_by_project ON chats(project_id, updated_at DESC);",
    // v2 — turns + per-chat permission mode and model (PLAN 2.b–2.e).
    "ALTER TABLE chats ADD COLUMN permission_mode TEXT NOT NULL DEFAULT 'default';
    ALTER TABLE chats ADD COLUMN model TEXT;
    CREATE TABLE turns (
        id          TEXT PRIMARY KEY,
        chat_id     TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
        seq         INTEGER NOT NULL,
        status      TEXT NOT NULL,
        data        TEXT NOT NULL,
        started_at  TEXT NOT NULL
    );
    CREATE UNIQUE INDEX turns_by_chat ON turns(chat_id, seq);",
    // v3 — key/value settings (PLAN 1.d). Values are JSON; every key is
    // read and written through a typed accessor in this file.
    "CREATE TABLE settings (
        key    TEXT PRIMARY KEY,
        value  TEXT NOT NULL
    );",
    // v4 — accounts, unread, usage rows, quota snapshots (PLAN 4.a–4.d).
    // turn_usage deliberately has no FK to turns/chats: usage history
    // survives deleting a chat or project. local_day/local_hour are fixed
    // at write time in the user's timezone, so grouping is DST-safe.
    "CREATE TABLE accounts (
        id          TEXT PRIMARY KEY,
        provider    TEXT NOT NULL,
        label       TEXT NOT NULL,
        config_dir  TEXT UNIQUE,
        is_default  INTEGER NOT NULL DEFAULT 0,
        logged_in   INTEGER NOT NULL DEFAULT 0,
        email       TEXT,
        plan        TEXT,
        checked_at  TEXT,
        created_at  TEXT NOT NULL
    );
    ALTER TABLE chats ADD COLUMN account_id TEXT NOT NULL DEFAULT 'claude-default';
    ALTER TABLE chats ADD COLUMN unread INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE turn_usage (
        turn_id             TEXT PRIMARY KEY,
        chat_id             TEXT NOT NULL,
        project_id          TEXT NOT NULL,
        account_id          TEXT NOT NULL,
        model               TEXT,
        input_tokens        INTEGER NOT NULL,
        output_tokens       INTEGER NOT NULL,
        cache_read_tokens   INTEGER NOT NULL,
        cache_write_tokens  INTEGER NOT NULL,
        duration_ms         INTEGER,
        cost_usd            REAL,
        ended_at            TEXT NOT NULL,
        local_day           TEXT NOT NULL,
        local_hour          INTEGER NOT NULL
    );
    CREATE INDEX turn_usage_by_day ON turn_usage(local_day);
    CREATE TABLE quota_snapshots (
        account_id   TEXT NOT NULL,
        window       TEXT NOT NULL,
        utilization  REAL NOT NULL,
        resets_at    INTEGER NOT NULL,
        observed_at  TEXT NOT NULL,
        PRIMARY KEY (account_id, window)
    );",
    // v5 — schedules + run history (PLAN Phase 5). Rows store the whole
    // object as JSON next to the columns the scheduler queries on. Runs
    // have no FK so history survives deleting a schedule.
    "CREATE TABLE schedules (
        id           TEXT PRIMARY KEY,
        enabled      INTEGER NOT NULL,
        next_run_at  TEXT,
        data         TEXT NOT NULL
    );
    CREATE INDEX schedules_due ON schedules(enabled, next_run_at);
    CREATE TABLE schedule_runs (
        id           TEXT PRIMARY KEY,
        schedule_id  TEXT NOT NULL,
        chat_id      TEXT,
        status       TEXT NOT NULL,
        started_at   TEXT NOT NULL,
        data         TEXT NOT NULL
    );
    CREATE INDEX schedule_runs_by_time ON schedule_runs(started_at DESC);
    CREATE INDEX schedule_runs_by_chat ON schedule_runs(chat_id, status);",
    // v6 — per-chat reasoning effort (PLAN 6.a).
    "ALTER TABLE chats ADD COLUMN effort TEXT;",
    // v7 — memories + full-text index (PLAN 6.e). FTS5 external-content
    // table kept in sync by triggers; bm25 ranks recall.
    "CREATE TABLE memories (
        id            TEXT NOT NULL UNIQUE,
        project_id    TEXT,
        text          TEXT NOT NULL,
        pinned        INTEGER NOT NULL DEFAULT 0,
        use_count     INTEGER NOT NULL DEFAULT 0,
        last_used_at  TEXT,
        created_at    TEXT NOT NULL,
        updated_at    TEXT NOT NULL
    );
    CREATE VIRTUAL TABLE memories_fts USING fts5(text, content='memories', content_rowid='rowid');
    CREATE TRIGGER memories_ai AFTER INSERT ON memories BEGIN
        INSERT INTO memories_fts(rowid, text) VALUES (new.rowid, new.text);
    END;
    CREATE TRIGGER memories_ad AFTER DELETE ON memories BEGIN
        INSERT INTO memories_fts(memories_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
    END;
    CREATE TRIGGER memories_au AFTER UPDATE OF text ON memories BEGIN
        INSERT INTO memories_fts(memories_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
        INSERT INTO memories_fts(rowid, text) VALUES (new.rowid, new.text);
    END;",
];

/// Characters of memory text recalled into one prompt at most (~300 tokens).
pub const MEMORY_BUDGET_CHARS: usize = 1200;

/// Shared column list for memory reads, matching [`memory_from_row`].
const MEMORY_COLUMNS: &str =
    "id, project_id, text, pinned, use_count, last_used_at, created_at, updated_at";

/// Schema version that introduced `turn_usage`; upgrading across it
/// backfills usage from turns saved earlier.
const USAGE_SCHEMA_VERSION: usize = 4;

/// Turn-length buckets for the Dashboard, `(label, upper bound ms)`.
const TURN_LENGTH_BUCKETS: &[(&str, i64)] = &[
    ("<10s", 10_000),
    ("10–30s", 30_000),
    ("30s–1m", 60_000),
    ("1–3m", 180_000),
    ("3–10m", 600_000),
    (">10m", i64::MAX),
];

/// Shared column list for account reads, matching [`account_from_row`].
const ACCOUNT_COLUMNS: &str =
    "id, provider, label, config_dir, is_default, logged_in, email, plan, checked_at, created_at";

/// Settings keys. One constant per key so the full set is greppable.
const SETTING_OPEN_TABS: &str = "agents.openTabs";
const SETTING_AGENT_SETTINGS: &str = "agents.settings";

/// Persisted form of [`OpenTabs`]: ids only; chats are re-read on load so
/// titles/status are never stale.
#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct StoredTabs {
    chat_ids: Vec<String>,
    active_chat_id: Option<String>,
}

/// Longest auto-generated chat title, before the ` · <date>` suffix.
const AUTO_TITLE_MAX_CHARS: usize = 32;

/// Shared column list for chat reads, matching [`chat_from_row`].
const CHAT_COLUMNS: &str =
    "id, project_id, title, provider, session_id, status, archived, created_at, updated_at, \
     permission_mode, model, account_id, unread, effort";

/// Title a chat gets until Phase 2's auto-titling names it.
pub const NEW_CHAT_TITLE: &str = "New chat";

/// Why a store call failed. `Display` text is shown to the user verbatim
/// by the app, so it says what happened in plain words.
#[derive(Debug)]
pub enum StoreError {
    /// No row with that id.
    NotFound(&'static str),
    /// The request breaks an invariant (empty name, duplicate folder,
    /// removing the Default project, …).
    Invalid(String),
    /// SQLite itself failed (disk full, corrupt file, …).
    Db(rusqlite::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::NotFound(what) => write!(f, "{what} not found"),
            StoreError::Invalid(msg) => f.write_str(msg),
            StoreError::Db(e) => write!(f, "Database error: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Db(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Handle to the agent database. Cheap to share behind an `Arc` or Tauri
/// `.manage()`; all access is serialized through one connection.
pub struct AgentStore {
    conn: Mutex<Connection>,
}

impl AgentStore {
    /// Open (creating if needed) the database at `path`, run pending
    /// migrations, ensure the Default project exists, and reset any chat
    /// left `Running`/`Waiting` by a previous run back to `Idle`.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| StoreError::Invalid(format!("Can't create {}: {e}", dir.display())))?;
        }
        let conn = Connection::open(path)?;
        // WAL: readers don't block the writer; a crash loses at most the
        // in-flight transaction. NORMAL sync is the WAL-recommended level.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn)
    }

    /// In-memory database for tests; same migrations and invariants.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        // Off by default in SQLite; needed for ON DELETE CASCADE.
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrate(&mut conn)?;
        let store = AgentStore {
            conn: Mutex::new(conn),
        };
        store.ensure_default_project()?;
        store.ensure_default_account()?;
        store.fail_interrupted_runs()?;
        store.reset_live_statuses()?;
        Ok(store)
    }

    /// Current schema version (number of migrations applied).
    pub fn schema_version(&self) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row("SELECT version FROM schema_version", [], |r| r.get(0))?)
    }

    // ─── Projects ────────────────────────────────────────────────────────

    /// All projects: the Default project first, then by name
    /// (case-insensitive) — the sidebar's order.
    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, path, is_default, created_at, updated_at FROM projects
             ORDER BY is_default DESC, name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], project_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_project(&self, id: &str) -> Result<Project> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, name, path, is_default, created_at, updated_at FROM projects WHERE id = ?1",
            [id],
            project_from_row,
        )
        .optional()?
        .ok_or(StoreError::NotFound("Project"))
    }

    /// Add a project for an existing folder. `name` defaults to the
    /// folder's basename when empty. The same folder can't be added twice
    /// (it would be two sidebars pointing at one repo).
    pub fn add_project(&self, path: &str, name: Option<&str>) -> Result<Project> {
        let folder = Path::new(path);
        if !folder.is_absolute() {
            return Err(StoreError::Invalid(
                "Project folder must be an absolute path".into(),
            ));
        }
        if !folder.is_dir() {
            return Err(StoreError::Invalid(format!("{path} is not a folder")));
        }
        let name = match name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => n.to_string(),
            None => folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string()),
        };

        let conn = self.conn.lock().unwrap();
        let existing: Option<String> = conn
            .query_row("SELECT name FROM projects WHERE path = ?1", [path], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(existing) = existing {
            return Err(StoreError::Invalid(format!(
                "That folder is already the project \"{existing}\""
            )));
        }

        let now = Utc::now();
        let project = Project {
            id: new_id(),
            name,
            path: Some(path.to_string()),
            is_default: false,
            created_at: now,
            updated_at: now,
        };
        conn.execute(
            "INSERT INTO projects (id, name, path, is_default, created_at, updated_at)
             VALUES (?1, ?2, ?3, 0, ?4, ?4)",
            params![project.id, project.name, project.path, now.to_rfc3339()],
        )?;
        Ok(project)
    }

    /// Rename any project, including Default.
    pub fn rename_project(&self, id: &str, name: &str) -> Result<Project> {
        let name = non_empty(name, "Project name")?;
        {
            let conn = self.conn.lock().unwrap();
            let changed = conn.execute(
                "UPDATE projects SET name = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, name, Utc::now().to_rfc3339()],
            )?;
            if changed == 0 {
                return Err(StoreError::NotFound("Project"));
            }
        }
        self.get_project(id)
    }

    /// Forget a project and its chats. The folder on disk is untouched.
    /// The Default project can't be removed.
    pub fn remove_project(&self, id: &str) -> Result<()> {
        if self.get_project(id)?.is_default {
            return Err(StoreError::Invalid(
                "The Default project can't be removed".into(),
            ));
        }
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM projects WHERE id = ?1", [id])?;
        Ok(())
    }

    // ─── Chats ───────────────────────────────────────────────────────────

    /// Chats in a project, most recently updated first. Archived chats are
    /// included only when asked for.
    pub fn list_chats(&self, project_id: &str, include_archived: bool) -> Result<Vec<Chat>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {CHAT_COLUMNS} FROM chats WHERE project_id = ?1 AND (?2 OR archived = 0)
                 ORDER BY updated_at DESC"
        ))?;
        let rows = stmt.query_map(params![project_id, include_archived], chat_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Chats for a sidebar filter (AG-3), most recently updated first,
    /// archived excluded.
    pub fn list_chats_in(&self, scope: &ChatScope) -> Result<Vec<Chat>> {
        let (filter, arg) = match scope {
            ChatScope::Project { project_id } => ("project_id = ?1", project_id.as_str()),
            ChatScope::Active => ("status IN ('running', 'waiting') AND ?1 = ?1", ""),
            ChatScope::All => ("?1 = ?1", ""),
        };
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {CHAT_COLUMNS} FROM chats WHERE archived = 0 AND {filter} ORDER BY updated_at DESC"
        ))?;
        let rows = stmt.query_map([arg], chat_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Chats whose title contains `query` (case-insensitive), newest first,
    /// archived excluded — the ⌘K palette's agent results.
    pub fn search_chats(&self, query: &str, limit: usize) -> Result<Vec<Chat>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        // Escape LIKE wildcards so "100%" matches literally.
        let pattern = format!(
            "%{}%",
            q.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {CHAT_COLUMNS} FROM chats
             WHERE archived = 0 AND title LIKE ?1 ESCAPE '\\' COLLATE NOCASE
             ORDER BY updated_at DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![pattern, limit as i64], chat_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Status counts across all projects (archived excluded).
    pub fn chat_counts(&self) -> Result<ChatCounts> {
        let conn = self.conn.lock().unwrap();
        let (total, running, waiting, errored, unread) = conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(status = 'running'), 0),
                    COALESCE(SUM(status = 'waiting'), 0),
                    COALESCE(SUM(status = 'error'), 0),
                    COALESCE(SUM(unread), 0)
             FROM chats WHERE archived = 0",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )?;
        let projects: i64 = conn.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))?;
        Ok(ChatCounts {
            total: total as u64,
            running: running as u64,
            waiting: waiting as u64,
            errored: errored as u64,
            unread: unread as u64,
            projects: projects as u64,
        })
    }

    pub fn get_chat(&self, id: &str) -> Result<Chat> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!("SELECT {CHAT_COLUMNS} FROM chats WHERE id = ?1"),
            [id],
            chat_from_row,
        )
        .optional()?
        .ok_or(StoreError::NotFound("Chat"))
    }

    /// Start a new, empty chat in a project ("New agent", AG-1).
    pub fn create_chat(&self, project_id: &str, provider: &str) -> Result<Chat> {
        let provider = non_empty(provider, "Provider")?;
        self.get_project(project_id)?;
        let now = Utc::now();
        let chat = Chat {
            id: new_id(),
            project_id: project_id.to_string(),
            title: NEW_CHAT_TITLE.to_string(),
            provider: provider.to_string(),
            session_id: None,
            status: ChatStatus::Idle,
            archived: false,
            permission_mode: PermissionMode::Default,
            model: None,
            effort: None,
            account_id: DEFAULT_ACCOUNT_ID.to_string(),
            unread: false,
            created_at: now,
            updated_at: now,
        };
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO chats (id, project_id, title, provider, session_id, status, archived, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, NULL, 'idle', 0, ?5, ?5)",
            params![chat.id, chat.project_id, chat.title, chat.provider, now.to_rfc3339()],
        )?;
        Ok(chat)
    }

    pub fn rename_chat(&self, id: &str, title: &str) -> Result<Chat> {
        let title = non_empty(title, "Chat title")?;
        self.update_chat(id, "title = ?2", title)?;
        self.get_chat(id)
    }

    /// Hide (or unhide) a chat from the sidebar without deleting it.
    pub fn set_chat_archived(&self, id: &str, archived: bool) -> Result<Chat> {
        self.update_chat(id, "archived = ?2", archived)?;
        self.get_chat(id)
    }

    /// Record a chat's lifecycle state (driven by the session runner from
    /// Phase 2 on).
    pub fn set_chat_status(&self, id: &str, status: ChatStatus) -> Result<Chat> {
        self.update_chat(id, "status = ?2", status.as_str())?;
        self.get_chat(id)
    }

    /// Permanently delete a chat's metadata.
    pub fn delete_chat(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if conn.execute("DELETE FROM chats WHERE id = ?1", [id])? == 0 {
            return Err(StoreError::NotFound("Chat"));
        }
        Ok(())
    }

    /// Remember the provider's session id so the next turn resumes it.
    pub fn set_chat_session(&self, id: &str, session_id: &str) -> Result<Chat> {
        self.update_chat(id, "session_id = ?2", session_id)?;
        self.get_chat(id)
    }

    pub fn set_chat_permission_mode(&self, id: &str, mode: PermissionMode) -> Result<Chat> {
        self.update_chat(id, "permission_mode = ?2", mode.as_str())?;
        self.get_chat(id)
    }

    /// `None` (or blank) = the CLI's default effort.
    pub fn set_chat_effort(&self, id: &str, effort: Option<&str>) -> Result<Chat> {
        let effort = effort.map(str::trim).filter(|e| !e.is_empty());
        self.update_chat(id, "effort = ?2", effort)?;
        self.get_chat(id)
    }

    /// `None` (or blank) means "the CLI's default model".
    pub fn set_chat_model(&self, id: &str, model: Option<&str>) -> Result<Chat> {
        let model = model.map(str::trim).filter(|m| !m.is_empty());
        self.update_chat(id, "model = ?2", model)?;
        self.get_chat(id)
    }

    /// Name a still-untitled chat after its first prompt (AG-12):
    /// "Fix the login redirect · 26 Oct". A chat the user already renamed
    /// is left alone. Returns the chat either way.
    pub fn auto_title(&self, id: &str, prompt: &str) -> Result<Chat> {
        let chat = self.get_chat(id)?;
        if chat.title != NEW_CHAT_TITLE {
            return Ok(chat);
        }
        match title_from_prompt(prompt) {
            Some(topic) => {
                self.rename_chat(id, &format!("{topic} · {}", Local::now().format("%-d %b")))
            }
            None => Ok(chat),
        }
    }

    // ─── Turns ───────────────────────────────────────────────────────────

    /// Create the next turn of a chat in `Running` state and persist it, so
    /// the prompt (and its attachment list) survives even if the app dies
    /// mid-answer.
    pub fn begin_turn(&self, chat_id: &str, input: &UserInput) -> Result<Turn> {
        let chat = self.get_chat(chat_id)?;
        let conn = self.conn.lock().unwrap();
        let seq: i64 = conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM turns WHERE chat_id = ?1",
            [chat_id],
            |r| r.get(0),
        )?;
        let turn = Turn {
            id: new_id(),
            chat_id: chat_id.to_string(),
            seq,
            prompt: input.text.clone(),
            account_id: Some(chat.account_id.clone()),
            attachments: input.attachments.clone(),
            status: TurnStatus::Running,
            blocks: Vec::new(),
            model: None,
            usage: None,
            context_window: None,
            cost_usd: None,
            duration_ms: None,
            denied_tools: Vec::new(),
            error: None,
            plan: None,
            recalled: Vec::new(),
            started_at: Utc::now(),
            ended_at: None,
        };
        conn.execute(
            "INSERT INTO turns (id, chat_id, seq, status, data, started_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![turn.id, turn.chat_id, seq, turn.status.as_str(), to_json(&turn)?, turn.started_at.to_rfc3339()],
        )?;
        // A new turn is activity: float the chat to the top of the sidebar.
        conn.execute(
            "UPDATE chats SET updated_at = ?2 WHERE id = ?1",
            params![chat_id, Utc::now().to_rfc3339()],
        )?;
        Ok(turn)
    }

    /// Overwrite a turn with its latest state (streaming progress or final).
    /// A finished turn that reported usage also gets its `turn_usage` row
    /// (idempotent), which is what every Dashboard number is computed from.
    pub fn save_turn(&self, turn: &Turn) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "UPDATE turns SET status = ?2, data = ?3 WHERE id = ?1",
            params![turn.id, turn.status.as_str(), to_json(turn)?],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound("Turn"));
        }
        record_usage(&conn, turn)?;
        Ok(())
    }

    /// A chat's turns, oldest first — the transcript.
    pub fn list_turns(&self, chat_id: &str) -> Result<Vec<Turn>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT data FROM turns WHERE chat_id = ?1 ORDER BY seq")?;
        let rows = stmt.query_map([chat_id], |r| r.get::<_, String>(0))?;
        let mut turns = Vec::new();
        for json in rows {
            turns.push(from_json(&json?)?);
        }
        Ok(turns)
    }

    // ─── Accounts (PLAN 4.a) ─────────────────────────────────────────────

    /// Default account first, then by label.
    pub fn list_accounts(&self) -> Result<Vec<Account>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {ACCOUNT_COLUMNS} FROM accounts ORDER BY is_default DESC, label COLLATE NOCASE"
        ))?;
        let rows = stmt.query_map([], account_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The cost a chat's turns reported (sum of `turn_usage.cost_usd`), if any
    /// turn reported one. Used to fill in a cost missing from a run's report.
    pub fn chat_reported_cost(&self, chat_id: &str) -> Result<Option<f64>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT SUM(cost_usd) FROM turn_usage WHERE chat_id = ?1 AND cost_usd IS NOT NULL",
            [chat_id],
            |r| r.get::<_, Option<f64>>(0),
        )?)
    }

    pub fn get_account(&self, id: &str) -> Result<Account> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!("SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE id = ?1"),
            [id],
            account_from_row,
        )
        .optional()?
        .ok_or(StoreError::NotFound("Account"))
    }

    /// Register an extra login living in `config_dir` (created by the
    /// caller). It starts logged out until `set_account_auth` says otherwise.
    pub fn add_account(&self, provider: &str, label: &str, config_dir: &str) -> Result<Account> {
        let label = non_empty(label, "Account name")?;
        let id = new_id();
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO accounts (id, provider, label, config_dir, is_default, created_at) VALUES (?1, ?2, ?3, ?4, 0, ?5)",
                params![id, provider, label, config_dir, Utc::now().to_rfc3339()],
            )?;
        }
        self.get_account(&id)
    }

    pub fn rename_account(&self, id: &str, label: &str) -> Result<Account> {
        let label = non_empty(label, "Account name")?;
        {
            let conn = self.conn.lock().unwrap();
            if conn.execute(
                "UPDATE accounts SET label = ?2 WHERE id = ?1",
                params![id, label],
            )? == 0
            {
                return Err(StoreError::NotFound("Account"));
            }
        }
        self.get_account(id)
    }

    /// Record identity read from the CLI (`auth status`).
    pub fn set_account_auth(&self, id: &str, auth: &AuthStatus) -> Result<Account> {
        {
            let conn = self.conn.lock().unwrap();
            let changed = conn.execute(
                "UPDATE accounts SET logged_in = ?2, email = ?3, plan = ?4, checked_at = ?5 WHERE id = ?1",
                params![id, auth.logged_in, auth.email, auth.plan, Utc::now().to_rfc3339()],
            )?;
            if changed == 0 {
                return Err(StoreError::NotFound("Account"));
            }
        }
        self.get_account(id)
    }

    /// Forget an extra account. Its chats move to the default account and
    /// lose their session (it lived in the removed config dir); its quota
    /// snapshots go too. Usage history is kept. The caller removes the
    /// config dir after logging the CLI out of it.
    pub fn remove_account(&self, id: &str) -> Result<()> {
        if self.get_account(id)?.is_default {
            return Err(StoreError::Invalid(
                "Your default Claude Code login can't be removed".into(),
            ));
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE chats SET account_id = ?2, session_id = NULL WHERE account_id = ?1",
            params![id, DEFAULT_ACCOUNT_ID],
        )?;
        conn.execute("DELETE FROM quota_snapshots WHERE account_id = ?1", [id])?;
        conn.execute("DELETE FROM accounts WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Choose which login a chat runs as (AC-4). Only before its first
    /// turn: the CLI session lives in one account's config dir.
    pub fn set_chat_account(&self, chat_id: &str, account_id: &str) -> Result<Chat> {
        self.get_account(account_id)?;
        let chat = self.get_chat(chat_id)?;
        if chat.account_id != account_id && chat.session_id.is_some() {
            return Err(StoreError::Invalid("This chat already has history on another account. Start a new chat to use this one.".into()));
        }
        self.update_chat(chat_id, "account_id = ?2", account_id)?;
        self.get_chat(chat_id)
    }

    /// Point an existing chat at another provider, keeping its visible history
    /// but starting a fresh CLI session: a session id belongs to the CLI that
    /// produced it. Model and effort are provider-specific too, so they're
    /// cleared for the caller to set from the agent's current setup.
    pub fn switch_chat_provider(
        &self,
        chat_id: &str,
        provider: &str,
        account_id: &str,
    ) -> Result<Chat> {
        let provider = non_empty(provider, "Provider")?;
        self.get_account(account_id)?;
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute(
            "UPDATE chats SET provider = ?2, session_id = NULL, account_id = ?3,
                 model = NULL, effort = NULL, updated_at = ?4
             WHERE id = ?1",
            params![chat_id, provider, account_id, Utc::now().to_rfc3339()],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound("Chat"));
        }
        drop(conn);
        self.get_chat(chat_id)
    }

    /// Unread answer flag (Dashboard "Unread answer"). Doesn't bump
    /// `updated_at` — reading isn't activity.
    pub fn set_chat_unread(&self, chat_id: &str, unread: bool) -> Result<Chat> {
        {
            let conn = self.conn.lock().unwrap();
            if conn.execute(
                "UPDATE chats SET unread = ?2 WHERE id = ?1",
                params![chat_id, unread],
            )? == 0
            {
                return Err(StoreError::NotFound("Chat"));
            }
        }
        self.get_chat(chat_id)
    }

    // ─── Quota (PLAN 4.d) ────────────────────────────────────────────────

    /// Save the latest utilization for an account's window; returns the
    /// previous value (for threshold nudges).
    pub fn upsert_quota(
        &self,
        account_id: &str,
        window: &str,
        utilization: f64,
        resets_at: i64,
    ) -> Result<Option<f64>> {
        let conn = self.conn.lock().unwrap();
        let previous: Option<f64> = conn
            .query_row(
                "SELECT utilization FROM quota_snapshots WHERE account_id = ?1 AND window = ?2",
                params![account_id, window],
                |r| r.get(0),
            )
            .optional()?;
        conn.execute(
            "INSERT INTO quota_snapshots (account_id, window, utilization, resets_at, observed_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(account_id, window) DO UPDATE SET utilization = excluded.utilization,
                 resets_at = excluded.resets_at, observed_at = excluded.observed_at",
            params![account_id, window, utilization, resets_at, Utc::now().to_rfc3339()],
        )?;
        Ok(previous)
    }

    pub fn list_quotas(&self) -> Result<Vec<QuotaSnapshot>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT account_id, window, utilization, resets_at, observed_at FROM quota_snapshots ORDER BY account_id, window",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(QuotaSnapshot {
                account_id: r.get(0)?,
                window: r.get(1)?,
                utilization: r.get(2)?,
                resets_at: r.get(3)?,
                observed_at: parse_time(r.get(4)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ─── Dashboard (PLAN 4.b / 4.c) ──────────────────────────────────────

    /// All usage numbers for a period (local calendar days, today
    /// included) and optionally one account. `today` is injectable for
    /// tests; callers pass `Local::now().date_naive()`.
    pub fn usage_stats(
        &self,
        period: StatsPeriod,
        account_id: Option<&str>,
        today: NaiveDate,
    ) -> Result<UsageStats> {
        let conn = self.conn.lock().unwrap();
        let first_day: Option<String> = match period {
            StatsPeriod::Week => Some((today - Duration::days(6)).format("%Y-%m-%d").to_string()),
            StatsPeriod::Month => Some((today - Duration::days(29)).format("%Y-%m-%d").to_string()),
            StatsPeriod::All => None,
        };
        // ?1 = first day (NULL = all time), ?2 = account (NULL = all).
        let filter = "(?1 IS NULL OR local_day >= ?1) AND (?2 IS NULL OR account_id = ?2)";
        let args = params![first_day, account_id];

        let (tokens_in, tokens_out, turns, chats, projects, cost_usd, avg_ms): (
            i64,
            i64,
            i64,
            i64,
            i64,
            f64,
            Option<f64>,
        ) = conn.query_row(
            &format!(
                "SELECT COALESCE(SUM(input_tokens + cache_read_tokens + cache_write_tokens), 0),
                            COALESCE(SUM(output_tokens), 0), COUNT(*), COUNT(DISTINCT chat_id),
                            COUNT(DISTINCT project_id), COALESCE(SUM(cost_usd), 0), AVG(duration_ms)
                     FROM turn_usage WHERE {filter}"
            ),
            args,
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )?;

        let tokens_expr = "input_tokens + cache_read_tokens + cache_write_tokens + output_tokens";
        let mut per_day: std::collections::HashMap<String, (u64, u64)> =
            std::collections::HashMap::new();
        {
            let mut stmt = conn.prepare(&format!(
                "SELECT local_day, SUM({tokens_expr}), COUNT(*) FROM turn_usage WHERE {filter} GROUP BY local_day"
            ))?;
            for row in stmt.query_map(args, |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })? {
                let (day, tokens, n) = row?;
                per_day.insert(day, (tokens as u64, n as u64));
            }
        }
        // Continuous day range, zeros included (charts need the gaps).
        let start = match &first_day {
            Some(d) => NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap_or(today),
            None => per_day
                .keys()
                .filter_map(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
                .min()
                .unwrap_or(today)
                .max(today - Duration::days(365)),
        };
        let mut daily = Vec::new();
        let mut day = start;
        while day <= today {
            let key = day.format("%Y-%m-%d").to_string();
            let (tokens, n) = per_day.get(&key).copied().unwrap_or((0, 0));
            daily.push(DayPoint {
                day: key,
                tokens,
                turns: n,
            });
            day += Duration::days(1);
        }

        let mut hourly = vec![0u64; 24];
        {
            let mut stmt = conn.prepare(&format!(
                "SELECT local_hour, COUNT(*) FROM turn_usage WHERE {filter} GROUP BY local_hour"
            ))?;
            for row in stmt.query_map(args, |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
                let (h, n) = row?;
                if (0..24).contains(&h) {
                    hourly[h as usize] = n as u64;
                }
            }
        }
        let peak_hour = hourly
            .iter()
            .enumerate()
            .filter(|(_, n)| **n > 0)
            .max_by_key(|(h, n)| (**n, std::cmp::Reverse(*h)))
            .map(|(h, _)| h as u8);

        let shares = |sql: &str| -> Result<Vec<Share>> {
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map(args, |r| {
                Ok(Share {
                    name: r.get(0)?,
                    tokens: r.get::<_, i64>(1)? as u64,
                    turns: r.get::<_, i64>(2)? as u64,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        let by_model = shares(&format!(
            "SELECT COALESCE(model, 'Unknown'), SUM({tokens_expr}) AS t, COUNT(*) FROM turn_usage
             WHERE {filter} GROUP BY COALESCE(model, 'Unknown') ORDER BY t DESC"
        ))?;
        let by_project = shares(&format!(
            "SELECT COALESCE(p.name, 'Removed project'), SUM({tokens_expr}) AS t, COUNT(*) FROM turn_usage u
             LEFT JOIN projects p ON p.id = u.project_id
             WHERE {} GROUP BY u.project_id ORDER BY t DESC",
            filter.replace("local_day", "u.local_day").replace("account_id", "u.account_id")
        ))?;

        let mut turn_length: Vec<Share> = TURN_LENGTH_BUCKETS
            .iter()
            .map(|(label, _)| Share {
                name: label.to_string(),
                tokens: 0,
                turns: 0,
            })
            .collect();
        {
            let mut stmt = conn.prepare(&format!(
                "SELECT duration_ms FROM turn_usage WHERE {filter} AND duration_ms IS NOT NULL"
            ))?;
            for ms in stmt.query_map(args, |r| r.get::<_, i64>(0))? {
                let ms = ms?;
                let i = TURN_LENGTH_BUCKETS
                    .iter()
                    .position(|(_, upper)| ms < *upper)
                    .unwrap_or(TURN_LENGTH_BUCKETS.len() - 1);
                turn_length[i].turns += 1;
            }
        }

        Ok(UsageStats {
            tokens_in: tokens_in as u64,
            tokens_out: tokens_out as u64,
            turns: turns as u64,
            chats: chats as u64,
            projects: projects as u64,
            cost_usd,
            daily,
            hourly,
            peak_hour,
            by_model,
            by_project,
            turn_length,
            avg_turn_ms: avg_ms.map(|v| v.round() as u64),
        })
    }

    /// The Dashboard's agents table: recent non-archived chats with their
    /// project, last turn time/model and context use.
    pub fn agent_rows(&self, limit: usize) -> Result<Vec<AgentRow>> {
        let chats = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(&format!(
                "SELECT {CHAT_COLUMNS} FROM chats WHERE archived = 0 ORDER BY updated_at DESC LIMIT ?1"
            ))?;
            let rows = stmt.query_map([limit as i64], chat_from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut out = Vec::with_capacity(chats.len());
        for chat in chats {
            let project_name = self
                .get_project(&chat.project_id)
                .map(|p| p.name)
                .unwrap_or_default();
            let last: Option<Turn> = {
                let conn = self.conn.lock().unwrap();
                conn.query_row(
                    "SELECT data FROM turns WHERE chat_id = ?1 ORDER BY seq DESC LIMIT 1",
                    [&chat.id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .and_then(|json| serde_json::from_str(&json).ok())
            };
            let (last_turn_at, model, context_used) = match &last {
                Some(t) => (
                    Some(t.ended_at.unwrap_or(t.started_at)),
                    t.model.clone(),
                    match (t.usage, t.context_window) {
                        (Some(u), Some(w)) if w > 0 => {
                            Some((u.total_input() as f64 / w as f64).min(1.0))
                        }
                        _ => None,
                    },
                ),
                None => (None, None, None),
            };
            out.push(AgentRow {
                chat,
                project_name,
                last_turn_at,
                model,
                context_used,
            });
        }
        Ok(out)
    }

    // ─── Schedules (PLAN Phase 5) ────────────────────────────────────────

    /// Save a new schedule; its first run is the next occurrence after now.
    pub fn create_schedule(&self, input: &ScheduleInput) -> Result<Schedule> {
        self.check_schedule_input(input)?;
        let now = Utc::now();
        let schedule = Schedule {
            id: new_id(),
            title: input.title.trim().to_string(),
            prompt: input.prompt.trim().to_string(),
            project_id: input.project_id.clone(),
            account_id: input.account_id.clone(),
            model: input.model.clone(),
            permission_mode: input.permission_mode,
            recurrence: input.recurrence.clone(),
            enabled: true,
            next_run_at: input.recurrence.next_after(now, now),
            last_run_at: None,
            created_at: now,
            updated_at: now,
        };
        if schedule.next_run_at.is_none() {
            return Err(StoreError::Invalid("That time has already passed".into()));
        }
        self.write_schedule(&schedule)?;
        Ok(schedule)
    }

    /// Replace a schedule's settings. A changed recurrence re-plans the
    /// next run from now; otherwise the planned time is kept.
    pub fn update_schedule(&self, id: &str, input: &ScheduleInput) -> Result<Schedule> {
        self.check_schedule_input(input)?;
        let mut s = self.get_schedule(id)?;
        let now = Utc::now();
        if s.recurrence != input.recurrence {
            s.next_run_at = input.recurrence.next_after(now, now);
        }
        s.title = input.title.trim().to_string();
        s.prompt = input.prompt.trim().to_string();
        s.project_id = input.project_id.clone();
        s.account_id = input.account_id.clone();
        s.model = input.model.clone();
        s.permission_mode = input.permission_mode;
        s.recurrence = input.recurrence.clone();
        s.updated_at = now;
        self.write_schedule(&s)?;
        Ok(s)
    }

    /// Turn on/off. Re-enabling a schedule whose next time passed while it
    /// was off plans the next *future* occurrence (no burst of catch-ups).
    pub fn set_schedule_enabled(&self, id: &str, enabled: bool) -> Result<Schedule> {
        let mut s = self.get_schedule(id)?;
        let now = Utc::now();
        if enabled && s.next_run_at.map_or(true, |t| t <= now) {
            s.next_run_at = s
                .recurrence
                .next_after(now, s.last_run_at.unwrap_or(s.created_at));
        }
        s.enabled = enabled;
        s.updated_at = now;
        self.write_schedule(&s)?;
        Ok(s)
    }

    pub fn delete_schedule(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if conn.execute("DELETE FROM schedules WHERE id = ?1", [id])? == 0 {
            return Err(StoreError::NotFound("Schedule"));
        }
        Ok(())
    }

    pub fn get_schedule(&self, id: &str) -> Result<Schedule> {
        let conn = self.conn.lock().unwrap();
        let json: Option<String> = conn
            .query_row("SELECT data FROM schedules WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        json.map(|j| json_to(&j))
            .transpose()?
            .ok_or(StoreError::NotFound("Schedule"))
    }

    /// All schedules: enabled first, then soonest next run.
    pub fn list_schedules(&self) -> Result<Vec<Schedule>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT data FROM schedules ORDER BY enabled DESC, next_run_at IS NULL, next_run_at",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|j| json_to(&j?)).collect()
    }

    /// Enabled schedules whose next run is at or before `now`.
    pub fn due_schedules(&self, now: DateTime<Utc>) -> Result<Vec<Schedule>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT data FROM schedules WHERE enabled = 1 AND next_run_at IS NOT NULL AND next_run_at <= ?1 ORDER BY next_run_at")?;
        let rows = stmt.query_map([now.to_rfc3339()], |r| r.get::<_, String>(0))?;
        rows.map(|j| json_to(&j?)).collect()
    }

    /// Move a schedule past the occurrence `scheduled_for` to its next one
    /// that's also after `now` — counted from the planned time, not from
    /// when the run happened, so runs don't drift; occurrences that fell
    /// entirely in the past aren't replayed. A finished `Once` gets no next.
    pub fn advance_schedule(
        &self,
        id: &str,
        scheduled_for: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<Schedule> {
        let mut s = self.get_schedule(id)?;
        s.last_run_at = Some(scheduled_for);
        s.next_run_at = s
            .recurrence
            .next_after(scheduled_for.max(now), scheduled_for);
        self.write_schedule(&s)?;
        Ok(s)
    }

    /// Record a run starting (or a skipped occurrence, with `status`).
    pub fn begin_run(
        &self,
        schedule: &Schedule,
        scheduled_for: DateTime<Utc>,
        status: RunStatus,
        note: Option<String>,
        manual: bool,
    ) -> Result<ScheduleRun> {
        let now = Utc::now();
        let run = ScheduleRun {
            id: new_id(),
            schedule_id: schedule.id.clone(),
            schedule_title: schedule.title.clone(),
            chat_id: None,
            status,
            scheduled_for,
            started_at: now,
            finished_at: (status != RunStatus::Running).then_some(now),
            note,
            manual,
        };
        self.write_run(&run)?;
        Ok(run)
    }

    /// Attach the chat a run created.
    pub fn set_run_chat(&self, run_id: &str, chat_id: &str) -> Result<ScheduleRun> {
        let mut run = self.get_run(run_id)?;
        run.chat_id = Some(chat_id.to_string());
        self.write_run(&run)?;
        Ok(run)
    }

    /// Close a run.
    pub fn finish_run(
        &self,
        run_id: &str,
        status: RunStatus,
        note: Option<String>,
    ) -> Result<ScheduleRun> {
        let mut run = self.get_run(run_id)?;
        run.status = status;
        run.note = note;
        run.finished_at = Some(Utc::now());
        self.write_run(&run)?;
        Ok(run)
    }

    /// The running schedule run that owns a chat, if any (a scheduled
    /// chat's turn just ended → this is the run to close).
    pub fn running_run_for_chat(&self, chat_id: &str) -> Result<Option<ScheduleRun>> {
        let conn = self.conn.lock().unwrap();
        let json: Option<String> = conn
            .query_row(
                "SELECT data FROM schedule_runs WHERE chat_id = ?1 AND status = 'running'",
                [chat_id],
                |r| r.get(0),
            )
            .optional()?;
        json.map(|j| json_to(&j)).transpose()
    }

    pub fn running_runs(&self) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM schedule_runs WHERE status = 'running'",
            [],
            |r| r.get::<_, i64>(0),
        )? as u64)
    }

    /// Answers the CLIs are still writing, in any chat (company runs and team runs).
    pub fn running_turns(&self) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM turns WHERE status = 'running'",
            [],
            |r| r.get::<_, i64>(0),
        )? as u64)
    }

    /// Run history, newest first; one schedule or all.
    pub fn list_runs(&self, schedule_id: Option<&str>, limit: usize) -> Result<Vec<ScheduleRun>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT data FROM schedule_runs WHERE (?1 IS NULL OR schedule_id = ?1) ORDER BY started_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![schedule_id, limit as i64], |r| {
            r.get::<_, String>(0)
        })?;
        rows.map(|j| json_to(&j?)).collect()
    }

    fn get_run(&self, id: &str) -> Result<ScheduleRun> {
        let conn = self.conn.lock().unwrap();
        let json: Option<String> = conn
            .query_row("SELECT data FROM schedule_runs WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        json.map(|j| json_to(&j))
            .transpose()?
            .ok_or(StoreError::NotFound("Run"))
    }

    fn write_schedule(&self, s: &Schedule) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO schedules (id, enabled, next_run_at, data) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET enabled = excluded.enabled, next_run_at = excluded.next_run_at, data = excluded.data",
            params![s.id, s.enabled, s.next_run_at.map(|t| t.to_rfc3339()), json_from(s)?],
        )?;
        Ok(())
    }

    fn write_run(&self, r: &ScheduleRun) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO schedule_runs (id, schedule_id, chat_id, status, started_at, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET chat_id = excluded.chat_id, status = excluded.status, data = excluded.data",
            params![r.id, r.schedule_id, r.chat_id, r.status.as_str(), r.started_at.to_rfc3339(), json_from(r)?],
        )?;
        Ok(())
    }

    fn check_schedule_input(&self, input: &ScheduleInput) -> Result<()> {
        non_empty(&input.title, "Title")?;
        non_empty(&input.prompt, "Prompt")?;
        self.get_project(&input.project_id)?;
        self.get_account(&input.account_id)?;
        input.recurrence.validate().map_err(StoreError::Invalid)
    }

    /// Runs still `running` from a previous launch can't finish (their
    /// agent died with the app): mark them failed.
    fn fail_interrupted_runs(&self) -> Result<()> {
        let ids: Vec<String> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare("SELECT id FROM schedule_runs WHERE status = 'running'")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in ids {
            self.finish_run(
                &id,
                RunStatus::Failed,
                Some("Kite closed before this run finished".into()),
            )?;
        }
        Ok(())
    }

    // ─── Memory (PLAN 6.e) ───────────────────────────────────────────────

    /// Remember `text` for one project (`Some`) or every project (`None`).
    /// Saving the same text again in the same scope returns the existing one.
    pub fn add_memory(&self, project_id: Option<&str>, text: &str) -> Result<Memory> {
        let text = non_empty(text, "Memory")?.to_string();
        if let Some(pid) = project_id {
            self.get_project(pid)?;
        }
        {
            let conn = self.conn.lock().unwrap();
            let existing: Option<String> = conn
                .query_row(
                    "SELECT id FROM memories WHERE text = ?1 AND project_id IS ?2",
                    params![text, project_id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = existing {
                drop(conn);
                return self.get_memory(&id);
            }
            let now = Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO memories (id, project_id, text, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![new_id(), project_id, text, now],
            )?;
        }
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            &format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE rowid = last_insert_rowid()"),
            [],
            memory_from_row,
        )?)
    }

    pub fn get_memory(&self, id: &str) -> Result<Memory> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            &format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE id = ?1"),
            [id],
            memory_from_row,
        )
        .optional()?
        .ok_or(StoreError::NotFound("Memory"))
    }

    pub fn update_memory(&self, id: &str, text: &str, pinned: bool) -> Result<Memory> {
        let text = non_empty(text, "Memory")?;
        {
            let conn = self.conn.lock().unwrap();
            let changed = conn.execute(
                "UPDATE memories SET text = ?2, pinned = ?3, updated_at = ?4 WHERE id = ?1",
                params![id, text, pinned, Utc::now().to_rfc3339()],
            )?;
            if changed == 0 {
                return Err(StoreError::NotFound("Memory"));
            }
        }
        self.get_memory(id)
    }

    pub fn delete_memory(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        if conn.execute("DELETE FROM memories WHERE id = ?1", [id])? == 0 {
            return Err(StoreError::NotFound("Memory"));
        }
        Ok(())
    }

    /// The review list: pinned first, then most recently updated. With a
    /// `query`, only full-text matches (best first).
    pub fn list_memories(&self, query: Option<&str>) -> Result<Vec<Memory>> {
        let conn = self.conn.lock().unwrap();
        match query.and_then(search_query) {
            Some(q) => {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {} FROM memories_fts f JOIN memories m ON m.rowid = f.rowid
                     WHERE memories_fts MATCH ?1 ORDER BY m.pinned DESC, bm25(memories_fts)",
                    MEMORY_COLUMNS
                        .split(", ")
                        .map(|c| format!("m.{c}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))?;
                let rows = stmt.query_map([q], memory_from_row)?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
            None => {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {MEMORY_COLUMNS} FROM memories ORDER BY pinned DESC, updated_at DESC"
                ))?;
                let rows = stmt.query_map([], memory_from_row)?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            }
        }
    }

    /// Memories to give the agent with `prompt` in `project_id`, within
    /// `budget` characters: pinned ones first, then the best full-text
    /// matches (bm25 × recency, so stale notes fade unless they match
    /// strongly). Project-specific and global memories both qualify.
    /// Marks the recalled ones used.
    pub fn recall_memories(
        &self,
        project_id: &str,
        prompt: &str,
        budget: usize,
    ) -> Result<Vec<RecalledMemory>> {
        let terms = query_terms(prompt);
        let conn = self.conn.lock().unwrap();
        let scope = "(m.project_id IS NULL OR m.project_id = ?1)";
        let cols = MEMORY_COLUMNS
            .split(", ")
            .map(|c| format!("m.{c}"))
            .collect::<Vec<_>>()
            .join(", ");

        let mut picked: Vec<(Memory, String)> = Vec::new();
        {
            let mut stmt = conn.prepare(&format!("SELECT {cols} FROM memories m WHERE m.pinned = 1 AND {scope} ORDER BY m.updated_at DESC"))?;
            for m in stmt.query_map([project_id], memory_from_row)? {
                picked.push((m?, "Pinned".to_string()));
            }
        }
        if let Some(q) = fts_query(prompt) {
            let mut stmt = conn.prepare(&format!(
                "SELECT {cols}, bm25(memories_fts) FROM memories_fts f JOIN memories m ON m.rowid = f.rowid
                 WHERE memories_fts MATCH ?2 AND m.pinned = 0 AND {scope} LIMIT 20"
            ))?;
            let now = Utc::now();
            let mut scored: Vec<(f64, Memory)> = stmt
                .query_map(params![project_id, q], |r| {
                    Ok((memory_from_row(r)?, r.get::<_, f64>(8)?))
                })?
                .filter_map(|x| x.ok())
                .map(|(m, bm25)| {
                    let age_days = (now - m.last_used_at.unwrap_or(m.updated_at))
                        .num_hours()
                        .max(0) as f64
                        / 24.0;
                    (-bm25 * (-age_days / 90.0).exp(), m)
                })
                .collect();
            scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
            for (_, m) in scored {
                let lower = m.text.to_lowercase();
                let hits: Vec<String> = terms
                    .iter()
                    .filter(|t| lower.contains(t.as_str()))
                    .take(3)
                    .map(|t| format!("“{t}”"))
                    .collect();
                let reason = if hits.is_empty() {
                    "Related".to_string()
                } else {
                    format!("Matched {}", hits.join(", "))
                };
                picked.push((m, reason));
            }
        }

        let mut used = 0usize;
        let mut out = Vec::new();
        for (m, reason) in picked {
            if used + m.text.len() > budget && !out.is_empty() {
                continue;
            }
            used += m.text.len();
            out.push(RecalledMemory {
                id: m.id,
                text: m.text,
                reason,
            });
        }
        let now = Utc::now().to_rfc3339();
        for r in &out {
            conn.execute(
                "UPDATE memories SET use_count = use_count + 1, last_used_at = ?2 WHERE id = ?1",
                params![r.id, now],
            )?;
        }
        Ok(out)
    }

    // ─── Tabs (settings) ─────────────────────────────────────────────────

    /// The Agents page's open tabs, cleaned up: deleted or archived chats
    /// drop out, duplicates collapse, and a missing active tab falls back
    /// to the first one.
    pub fn open_tabs(&self) -> Result<OpenTabs> {
        let stored: StoredTabs = self.get_setting(SETTING_OPEN_TABS)?.unwrap_or_default();
        let mut chats: Vec<Chat> = Vec::new();
        for id in stored.chat_ids {
            if chats.iter().any(|c| c.id == id) {
                continue;
            }
            match self.get_chat(&id) {
                Ok(chat) if !chat.archived => chats.push(chat),
                Ok(_) | Err(StoreError::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        let active_chat_id = stored
            .active_chat_id
            .filter(|a| chats.iter().any(|c| &c.id == a))
            .or_else(|| chats.first().map(|c| c.id.clone()));
        Ok(OpenTabs {
            chats,
            active_chat_id,
        })
    }

    /// Remember which chats are open (in order) and which is focused, then
    /// return the cleaned-up result (same rules as [`open_tabs`](Self::open_tabs)).
    pub fn set_open_tabs(
        &self,
        chat_ids: &[String],
        active_chat_id: Option<&str>,
    ) -> Result<OpenTabs> {
        let stored = StoredTabs {
            chat_ids: chat_ids.to_vec(),
            active_chat_id: active_chat_id.map(String::from),
        };
        self.set_setting(SETTING_OPEN_TABS, &stored)?;
        self.open_tabs()
    }

    /// Skills/commands the CLI last reported for an account (the `/`
    /// picker's built-ins). Empty until the account has run a turn.
    pub fn cli_commands(&self, account_id: &str) -> Result<Vec<String>> {
        Ok(self
            .get_setting(&format!("agents.cliCommands.{account_id}"))?
            .unwrap_or_default())
    }

    pub fn set_cli_commands(&self, account_id: &str, commands: &[String]) -> Result<()> {
        self.set_setting(&format!("agents.cliCommands.{account_id}"), &commands)
    }

    /// Settings → Agents preferences (defaults when never saved).
    pub fn agent_settings(&self) -> Result<AgentSettings> {
        Ok(self
            .get_setting(SETTING_AGENT_SETTINGS)?
            .unwrap_or_default())
    }

    pub fn set_agent_settings(&self, settings: &AgentSettings) -> Result<AgentSettings> {
        self.set_setting(SETTING_AGENT_SETTINGS, settings)?;
        self.agent_settings()
    }

    fn get_setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let conn = self.conn.lock().unwrap();
        let raw: Option<String> = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        // A value this build can't read (older/newer shape) counts as unset
        // rather than breaking the feature that owns it.
        Ok(raw.and_then(|r| serde_json::from_str(&r).ok()))
    }

    fn set_setting<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let json = serde_json::to_string(value)
            .map_err(|e| StoreError::Invalid(format!("Couldn't save setting: {e}")))?;
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, json],
        )?;
        Ok(())
    }

    // ─── Internals ───────────────────────────────────────────────────────

    /// One-column chat update that also bumps `updated_at`. `set` is a
    /// fixed SQL fragment from this file (never user input) using `?2`.
    fn update_chat(&self, id: &str, set: &str, value: impl rusqlite::ToSql) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let sql = format!("UPDATE chats SET {set}, updated_at = ?3 WHERE id = ?1");
        if conn.execute(&sql, params![id, value, Utc::now().to_rfc3339()])? == 0 {
            return Err(StoreError::NotFound("Chat"));
        }
        Ok(())
    }

    /// The user's own Claude Code login is always an account.
    fn ensure_default_account(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, label, config_dir, is_default, created_at)
             VALUES (?1, 'claude', 'Claude Code', NULL, 1, ?2)",
            params![DEFAULT_ACCOUNT_ID, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// PRD PR-1: there is always a Default project.
    fn ensure_default_project(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE is_default = 1)",
            [],
            |r| r.get(0),
        )?;
        if !exists {
            let now = Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO projects (id, name, path, is_default, created_at, updated_at)
                 VALUES (?1, ?2, NULL, 1, ?3, ?3)",
                params![new_id(), DEFAULT_PROJECT_NAME, now],
            )?;
        }
        Ok(())
    }

    /// Agent processes die with the app, so a chat persisted as
    /// running/waiting is stale on the next launch.
    fn reset_live_statuses(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE chats SET status = 'idle' WHERE status IN ('running', 'waiting')",
            [],
        )?;
        let stale: Vec<String> = conn
            .prepare("SELECT data FROM turns WHERE status = 'running'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for json in stale {
            let mut turn: Turn = from_json(&json)?;
            turn.status = TurnStatus::Interrupted;
            turn.error = Some("Kite closed before this answer finished".into());
            conn.execute(
                "UPDATE turns SET status = ?2, data = ?3 WHERE id = ?1",
                params![turn.id, turn.status.as_str(), to_json(&turn)?],
            )?;
        }
        Ok(())
    }
}

/// Bring the schema up to `MIGRATIONS.len()`. Each step runs in its own
/// transaction together with its version bump, so a crash mid-migration
/// leaves the DB at the previous version, never half-applied.
fn migrate(conn: &mut Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)")?;
    let current: Option<i64> = conn
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .optional()?;
    if current.is_none() {
        conn.execute("INSERT INTO schema_version (version) VALUES (0)", [])?;
    }
    let current = current.unwrap_or(0) as usize;
    if current > MIGRATIONS.len() {
        return Err(StoreError::Invalid(format!(
            "This database was created by a newer version of Kite (schema v{current}); please update the app"
        )));
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        if i + 1 == USAGE_SCHEMA_VERSION {
            backfill_usage(&tx)?;
        }
        tx.execute("UPDATE schema_version SET version = ?1", [(i + 1) as i64])?;
        tx.commit()?;
    }
    Ok(())
}

/// Create `turn_usage` rows for finished turns saved before v4.
fn backfill_usage(conn: &Connection) -> Result<()> {
    let jsons: Vec<String> = conn
        .prepare("SELECT data FROM turns WHERE status != 'running'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for json in jsons {
        if let Ok(turn) = serde_json::from_str::<Turn>(&json) {
            record_usage(conn, &turn)?;
        }
    }
    Ok(())
}

/// Upsert the usage row for a finished turn with usage; no-op otherwise.
fn record_usage(conn: &Connection, turn: &Turn) -> Result<()> {
    let (Some(usage), Some(ended)) = (turn.usage, turn.ended_at) else {
        return Ok(());
    };
    if turn.status == TurnStatus::Running {
        return Ok(());
    }
    let project_id: Option<String> = conn
        .query_row(
            "SELECT project_id FROM chats WHERE id = ?1",
            [&turn.chat_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(project_id) = project_id else {
        return Ok(());
    };
    let local = ended.with_timezone(&Local);
    conn.execute(
        "INSERT OR REPLACE INTO turn_usage (turn_id, chat_id, project_id, account_id, model, input_tokens, output_tokens,
             cache_read_tokens, cache_write_tokens, duration_ms, cost_usd, ended_at, local_day, local_hour)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            turn.id,
            turn.chat_id,
            project_id,
            turn.account_id.as_deref().unwrap_or(DEFAULT_ACCOUNT_ID),
            turn.model,
            usage.input_tokens as i64,
            usage.output_tokens as i64,
            usage.cache_read_tokens as i64,
            usage.cache_write_tokens as i64,
            turn.duration_ms.map(|d| d as i64),
            turn.cost_usd,
            ended.to_rfc3339(),
            local.format("%Y-%m-%d").to_string(),
            local.hour() as i64,
        ],
    )?;
    Ok(())
}

fn memory_from_row(r: &Row) -> rusqlite::Result<Memory> {
    Ok(Memory {
        id: r.get(0)?,
        project_id: r.get(1)?,
        text: r.get(2)?,
        pinned: r.get(3)?,
        use_count: r.get::<_, i64>(4)? as u64,
        last_used_at: r.get::<_, Option<String>>(5)?.map(parse_time),
        created_at: parse_time(r.get(6)?),
        updated_at: parse_time(r.get(7)?),
    })
}

/// Meaningful words of a prompt for matching: alphanumeric, > 3 chars,
/// lowercased, not stopwords, deduplicated, at most 12.
fn query_terms(text: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "this", "that", "with", "from", "what", "when", "where", "which", "your", "have", "will",
        "would", "could", "should", "please", "about", "into", "then", "them", "they", "their",
        "there", "these", "those", "make", "need", "want",
    ];
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| !c.is_alphanumeric()) {
        let w = w.to_lowercase();
        if w.len() > 3 && !STOP.contains(&w.as_str()) && !out.contains(&w) {
            out.push(w);
        }
        if out.len() == 12 {
            break;
        }
    }
    out
}

/// FTS5 query for the review search box: every word of 2+ chars as a
/// quoted prefix, AND-ed, so typing narrows results ("fly" finds "Fly.io").
fn search_query(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(|w| format!("\"{}\"*", w.to_lowercase()))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// FTS5 query: the terms, quoted (no FTS syntax injection), OR-ed.
fn fts_query(text: &str) -> Option<String> {
    let terms = query_terms(text);
    (!terms.is_empty()).then(|| {
        terms
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(" OR ")
    })
}

fn account_from_row(r: &Row) -> rusqlite::Result<Account> {
    Ok(Account {
        id: r.get(0)?,
        provider: r.get(1)?,
        label: r.get(2)?,
        config_dir: r.get(3)?,
        is_default: r.get(4)?,
        logged_in: r.get(5)?,
        email: r.get(6)?,
        plan: r.get(7)?,
        checked_at: r.get::<_, Option<String>>(8)?.map(parse_time),
        created_at: parse_time(r.get(9)?),
    })
}

fn project_from_row(r: &Row) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get(0)?,
        name: r.get(1)?,
        path: r.get(2)?,
        is_default: r.get(3)?,
        created_at: parse_time(r.get(4)?),
        updated_at: parse_time(r.get(5)?),
    })
}

fn chat_from_row(r: &Row) -> rusqlite::Result<Chat> {
    let status: String = r.get(5)?;
    Ok(Chat {
        id: r.get(0)?,
        project_id: r.get(1)?,
        title: r.get(2)?,
        provider: r.get(3)?,
        session_id: r.get(4)?,
        status: ChatStatus::parse(&status),
        archived: r.get(6)?,
        created_at: parse_time(r.get(7)?),
        updated_at: parse_time(r.get(8)?),
        permission_mode: PermissionMode::parse(&r.get::<_, String>(9)?),
        model: r.get(10)?,
        account_id: r.get(11)?,
        unread: r.get(12)?,
        effort: r.get(13)?,
    })
}

/// Timestamps are written by this file as RFC 3339; anything unparseable
/// (hand-edited DB) reads as the epoch instead of failing the whole list.
fn parse_time(s: String) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&s)
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or_default()
}

fn json_from<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| StoreError::Invalid(format!("Couldn't save: {e}")))
}

fn json_to<T: DeserializeOwned>(json: &str) -> Result<T> {
    serde_json::from_str(json)
        .map_err(|e| StoreError::Invalid(format!("Couldn't read saved data: {e}")))
}

fn to_json(turn: &Turn) -> Result<String> {
    serde_json::to_string(turn).map_err(|e| StoreError::Invalid(format!("Couldn't save turn: {e}")))
}

fn from_json(json: &str) -> Result<Turn> {
    serde_json::from_str(json)
        .map_err(|e| StoreError::Invalid(format!("Couldn't read a saved turn: {e}")))
}

/// Topic for an auto-title: the prompt's first line, cut at a word
/// boundary to [`AUTO_TITLE_MAX_CHARS`], trailing punctuation dropped,
/// first letter capitalized. `None` for a blank prompt.
pub fn title_from_prompt(prompt: &str) -> Option<String> {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut topic = String::new();
    for word in line.split_whitespace() {
        let candidate = if topic.is_empty() {
            word.to_string()
        } else {
            format!("{topic} {word}")
        };
        if candidate.chars().count() > AUTO_TITLE_MAX_CHARS {
            if topic.is_empty() {
                topic = word.chars().take(AUTO_TITLE_MAX_CHARS).collect();
            }
            break;
        }
        topic = candidate;
    }
    let topic = topic.trim_end_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace());
    let mut chars = topic.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn non_empty<'a>(value: &'a str, what: &str) -> Result<&'a str> {
    let v = value.trim();
    if v.is_empty() {
        Err(StoreError::Invalid(format!("{what} can't be empty")))
    } else {
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("agent-store-test-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fresh_db_has_exactly_one_default_project_and_latest_schema() {
        let store = AgentStore::open_in_memory().unwrap();
        let projects = store.list_projects().unwrap();
        assert_eq!(projects.len(), 1);
        assert!(projects[0].is_default);
        assert_eq!(projects[0].name, DEFAULT_PROJECT_NAME);
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn reopening_does_not_duplicate_default_or_rerun_migrations() {
        let dir = temp_dir();
        let db = dir.join("agent.sqlite3");
        drop(AgentStore::open(&db).unwrap());
        let store = AgentStore::open(&db).unwrap();
        assert_eq!(store.list_projects().unwrap().len(), 1);
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn project_crud_and_invariants() {
        let store = AgentStore::open_in_memory().unwrap();
        let dir = temp_dir();
        let path = dir.to_str().unwrap();

        let p = store.add_project(path, None).unwrap();
        assert_eq!(p.name, dir.file_name().unwrap().to_string_lossy());
        assert!(
            store.add_project(path, Some("again")).is_err(),
            "same folder twice"
        );
        assert!(store.add_project("relative/dir", None).is_err());
        assert!(store
            .add_project(dir.join("missing").to_str().unwrap(), None)
            .is_err());

        assert_eq!(
            store.rename_project(&p.id, "  Repo  ").unwrap().name,
            "Repo"
        );
        assert!(store.rename_project(&p.id, "   ").is_err());

        // Default sorts first regardless of name.
        let names: Vec<_> = store
            .list_projects()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(
            names,
            vec![DEFAULT_PROJECT_NAME.to_string(), "Repo".to_string()]
        );

        let default_id = store.list_projects().unwrap()[0].id.clone();
        assert!(store.remove_project(&default_id).is_err());
        store.remove_project(&p.id).unwrap();
        assert!(
            dir.exists(),
            "removing a project must never touch its folder"
        );
        assert!(matches!(
            store.get_project(&p.id),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn chat_crud_cascade_and_archive_filter() {
        let store = AgentStore::open_in_memory().unwrap();
        let dir = temp_dir();
        let project = store.add_project(dir.to_str().unwrap(), Some("P")).unwrap();

        let a = store.create_chat(&project.id, "claude").unwrap();
        let b = store.create_chat(&project.id, "claude").unwrap();
        assert_eq!(a.title, NEW_CHAT_TITLE);
        assert!(store.create_chat("nope", "claude").is_err());

        store.rename_chat(&a.id, "Fix login").unwrap();
        // Most recently updated first.
        assert_eq!(store.list_chats(&project.id, false).unwrap()[0].id, a.id);

        store.set_chat_archived(&b.id, true).unwrap();
        assert_eq!(store.list_chats(&project.id, false).unwrap().len(), 1);
        assert_eq!(store.list_chats(&project.id, true).unwrap().len(), 2);

        store.delete_chat(&a.id).unwrap();
        assert!(store.delete_chat(&a.id).is_err());

        store.remove_project(&project.id).unwrap();
        assert!(
            matches!(store.get_chat(&b.id), Err(StoreError::NotFound(_))),
            "chats cascade with project"
        );
    }

    #[test]
    fn restart_resets_running_chats_and_keeps_committed_rows() {
        let dir = temp_dir();
        let db = dir.join("agent.sqlite3");
        let chat_id = {
            let store = AgentStore::open(&db).unwrap();
            let default_id = store.list_projects().unwrap()[0].id.clone();
            let chat = store.create_chat(&default_id, "claude").unwrap();
            store
                .set_chat_status(&chat.id, ChatStatus::Running)
                .unwrap();
            chat.id
            // store dropped here without any explicit close/flush
        };
        let store = AgentStore::open(&db).unwrap();
        let chat = store.get_chat(&chat_id).unwrap();
        assert_eq!(chat.status, ChatStatus::Idle);
    }

    #[test]
    fn turns_round_trip_in_order_and_cascade_with_chat() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let chat = store.create_chat(&pid, "claude").unwrap();

        let mut t1 = store
            .begin_turn(&chat.id, &UserInput::plain("first"))
            .unwrap();
        let t2 = store
            .begin_turn(&chat.id, &UserInput::plain("second"))
            .unwrap();
        assert_eq!((t1.seq, t2.seq), (1, 2));

        t1.status = TurnStatus::Done;
        t1.blocks
            .push(agent_core::Block::Text { text: "hi".into() });
        store.save_turn(&t1).unwrap();

        let turns = store.list_turns(&chat.id).unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0], t1);
        assert_eq!(turns[1].prompt, "second");

        store.delete_chat(&chat.id).unwrap();
        assert!(store.list_turns(&chat.id).unwrap().is_empty());
    }

    #[test]
    fn restart_interrupts_running_turns() {
        let dir = temp_dir();
        let db = dir.join("agent.sqlite3");
        let (chat_id, turn_id) = {
            let store = AgentStore::open(&db).unwrap();
            let pid = store.list_projects().unwrap()[0].id.clone();
            let chat = store.create_chat(&pid, "claude").unwrap();
            (
                chat.id.clone(),
                store
                    .begin_turn(&chat.id, &UserInput::plain("long task"))
                    .unwrap()
                    .id,
            )
        };
        let store = AgentStore::open(&db).unwrap();
        let turn = store
            .list_turns(&chat_id)
            .unwrap()
            .into_iter()
            .find(|t| t.id == turn_id)
            .unwrap();
        assert_eq!(turn.status, TurnStatus::Interrupted);
        assert!(turn.error.is_some());
    }

    #[test]
    fn chat_settings_and_auto_title() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let chat = store.create_chat(&pid, "claude").unwrap();
        assert_eq!(chat.permission_mode, PermissionMode::Default);

        let chat = store
            .set_chat_permission_mode(&chat.id, PermissionMode::AcceptEdits)
            .unwrap();
        assert_eq!(chat.permission_mode, PermissionMode::AcceptEdits);
        assert_eq!(
            store
                .set_chat_model(&chat.id, Some(" opus "))
                .unwrap()
                .model
                .as_deref(),
            Some("opus")
        );
        assert_eq!(
            store.set_chat_model(&chat.id, Some("")).unwrap().model,
            None
        );
        assert_eq!(
            store
                .set_chat_effort(&chat.id, Some("high"))
                .unwrap()
                .effort
                .as_deref(),
            Some("high")
        );
        assert_eq!(store.set_chat_effort(&chat.id, None).unwrap().effort, None);
        assert_eq!(
            store
                .set_chat_session(&chat.id, "s-1")
                .unwrap()
                .session_id
                .as_deref(),
            Some("s-1")
        );

        let titled = store
            .auto_title(&chat.id, "fix the login redirect, please!")
            .unwrap();
        assert!(
            titled
                .title
                .starts_with("Fix the login redirect, please · "),
            "{}",
            titled.title
        );
        // Already titled: untouched.
        assert_eq!(
            store.auto_title(&chat.id, "something else").unwrap().title,
            titled.title
        );
    }

    #[test]
    fn title_heuristic_cuts_on_words() {
        assert_eq!(
            title_from_prompt("\n  research techy news and write 2 tweets about it today")
                .as_deref(),
            Some("Research techy news and write 2")
        );
        assert_eq!(title_from_prompt("   "), None);
        assert_eq!(title_from_prompt("a").as_deref(), Some("A"));
        assert_eq!(title_from_prompt(&"x".repeat(50)).unwrap().len(), 32);
    }

    #[test]
    fn scopes_and_counts() {
        let store = AgentStore::open_in_memory().unwrap();
        let default_id = store.list_projects().unwrap()[0].id.clone();
        let dir = temp_dir();
        let other = store
            .add_project(dir.to_str().unwrap(), Some("Other"))
            .unwrap();

        let a = store.create_chat(&default_id, "claude").unwrap();
        let b = store.create_chat(&other.id, "claude").unwrap();
        let c = store.create_chat(&other.id, "claude").unwrap();
        store.set_chat_status(&b.id, ChatStatus::Running).unwrap();
        store.set_chat_status(&c.id, ChatStatus::Error).unwrap();
        let archived = store.create_chat(&default_id, "claude").unwrap();
        store
            .set_chat_status(&archived.id, ChatStatus::Running)
            .unwrap();
        store.set_chat_archived(&archived.id, true).unwrap();

        let ids = |scope: ChatScope| -> Vec<String> {
            let mut v: Vec<_> = store
                .list_chats_in(&scope)
                .unwrap()
                .into_iter()
                .map(|c| c.id)
                .collect();
            v.sort();
            v
        };
        let mut all = vec![a.id.clone(), b.id.clone(), c.id.clone()];
        all.sort();
        assert_eq!(ids(ChatScope::All), all);
        assert_eq!(ids(ChatScope::Active), vec![b.id.clone()]);
        assert_eq!(
            ids(ChatScope::Project {
                project_id: default_id
            }),
            vec![a.id.clone()]
        );

        let counts = store.chat_counts().unwrap();
        assert_eq!(
            (
                counts.total,
                counts.running,
                counts.errored,
                counts.projects
            ),
            (3, 1, 1, 2)
        );
        assert_eq!(counts.active(), 1);
    }

    #[test]
    fn open_tabs_round_trip_and_self_heal() {
        let dir = temp_dir();
        let db = dir.join("agent.sqlite3");
        let (a, b) = {
            let store = AgentStore::open(&db).unwrap();
            assert_eq!(store.open_tabs().unwrap(), OpenTabs::default());
            let pid = store.list_projects().unwrap()[0].id.clone();
            let a = store.create_chat(&pid, "claude").unwrap().id;
            let b = store.create_chat(&pid, "claude").unwrap().id;
            let tabs = store
                .set_open_tabs(&[a.clone(), b.clone(), a.clone(), "gone".into()], Some(&b))
                .unwrap();
            let order: Vec<_> = tabs.chats.iter().map(|c| c.id.clone()).collect();
            assert_eq!(
                order,
                vec![a.clone(), b.clone()],
                "dupes and unknown ids dropped, order kept"
            );
            assert_eq!(tabs.active_chat_id.as_deref(), Some(b.as_str()));
            (a, b)
        };
        // Survives a restart; a deleted active tab falls back to the first.
        let store = AgentStore::open(&db).unwrap();
        store.delete_chat(&b).unwrap();
        let tabs = store.open_tabs().unwrap();
        assert_eq!(tabs.chats.len(), 1);
        assert_eq!(tabs.active_chat_id.as_deref(), Some(a.as_str()));
        // Archived chats don't come back as tabs.
        store.set_chat_archived(&a, true).unwrap();
        assert_eq!(store.open_tabs().unwrap(), OpenTabs::default());
    }

    #[test]
    fn settings_default_then_persist() {
        let store = AgentStore::open_in_memory().unwrap();
        assert_eq!(store.agent_settings().unwrap(), AgentSettings::default());
        assert!(
            store.agent_settings().unwrap().keep_awake
                && !store.agent_settings().unwrap().notifications
        );
        let saved = store
            .set_agent_settings(&AgentSettings {
                send_right_away: true,
                copy_on_select: false,
                ..AgentSettings::default()
            })
            .unwrap();
        assert!(saved.send_right_away && !saved.copy_on_select);
    }

    #[test]
    fn search_chats_by_title_escaping_wildcards() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let a = store.create_chat(&pid, "claude").unwrap();
        store.rename_chat(&a.id, "Fix LOGIN redirect").unwrap();
        let b = store.create_chat(&pid, "claude").unwrap();
        store.rename_chat(&b.id, "Coverage to 100%").unwrap();
        let c = store.create_chat(&pid, "claude").unwrap();
        store.rename_chat(&c.id, "Coverage to 1000").unwrap();

        let titles = |q: &str| {
            store
                .search_chats(q, 10)
                .unwrap()
                .into_iter()
                .map(|c| c.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(titles("login"), vec!["Fix LOGIN redirect"]);
        assert_eq!(titles("100%"), vec!["Coverage to 100%"], "% is literal");
        assert_eq!(titles("  "), Vec::<String>::new());
        assert_eq!(
            store.search_chats("coverage", 1).unwrap().len(),
            1,
            "limit applies"
        );
    }

    #[test]
    fn turns_keep_attachments() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let chat = store.create_chat(&pid, "claude").unwrap();
        let input = UserInput {
            text: "look".into(),
            attachments: vec!["/tmp/a.png".into()],
        };
        store.begin_turn(&chat.id, &input).unwrap();
        assert_eq!(
            store.list_turns(&chat.id).unwrap()[0].attachments,
            vec!["/tmp/a.png".to_string()]
        );
    }

    /// A finished turn with usage, ended `days_ago` at `hour` local time.
    fn finished_turn(
        store: &AgentStore,
        chat_id: &str,
        days_ago: i64,
        hour: u32,
        model: &str,
        out_tokens: u64,
        ms: u64,
    ) -> Turn {
        use chrono::TimeZone;
        let mut t = store.begin_turn(chat_id, &UserInput::plain("p")).unwrap();
        let day = Local::now().date_naive() - Duration::days(days_ago);
        let ended = Local
            .from_local_datetime(&day.and_hms_opt(hour, 30, 0).unwrap())
            .single()
            .unwrap()
            .with_timezone(&Utc);
        t.status = TurnStatus::Done;
        t.ended_at = Some(ended);
        t.duration_ms = Some(ms);
        t.model = Some(model.into());
        t.context_window = Some(1000);
        t.usage = Some(agent_core::Usage {
            input_tokens: 10,
            output_tokens: out_tokens,
            cache_read_tokens: 80,
            cache_write_tokens: 10,
        });
        store.save_turn(&t).unwrap();
        t
    }

    #[test]
    fn default_account_exists_and_accounts_round_trip() {
        let store = AgentStore::open_in_memory().unwrap();
        let accounts = store.list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert!(accounts[0].is_default && accounts[0].config_dir.is_none());
        assert!(store.remove_account(DEFAULT_ACCOUNT_ID).is_err());

        let work = store
            .add_account("claude", "Work", "/data/accounts/w")
            .unwrap();
        assert!(!work.logged_in);
        let work = store
            .set_account_auth(
                &work.id,
                &AuthStatus {
                    logged_in: true,
                    email: Some("w@x.dev".into()),
                    plan: Some("max".into()),
                },
            )
            .unwrap();
        assert_eq!((work.logged_in, work.plan.as_deref()), (true, Some("max")));
        assert!(work.checked_at.is_some());
        assert_eq!(store.rename_account(&work.id, "Job").unwrap().label, "Job");
        assert!(
            store
                .add_account("claude", "Dup", "/data/accounts/w")
                .is_err(),
            "one account per config dir"
        );
    }

    #[test]
    fn switching_chat_provider_keeps_history_and_clears_the_old_session() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let chat = store.create_chat(&pid, "claude").unwrap();
        store
            .begin_turn(&chat.id, &UserInput::plain("old question"))
            .unwrap();
        store.set_chat_session(&chat.id, "claude-session").unwrap();
        store.set_chat_model(&chat.id, Some("sonnet")).unwrap();
        store.set_chat_effort(&chat.id, Some("high")).unwrap();
        let oc = store
            .add_account("opencode", "OpenCode", "/a/opencode")
            .unwrap();

        let chat = store
            .switch_chat_provider(&chat.id, "opencode", &oc.id)
            .unwrap();
        assert_eq!(
            (
                chat.provider.as_str(),
                chat.session_id.as_deref(),
                chat.account_id.as_str()
            ),
            ("opencode", None, oc.id.as_str())
        );
        assert_eq!(
            (chat.model, chat.effort),
            (None, None),
            "model and effort are provider-specific"
        );
        assert_eq!(
            store.list_turns(&chat.id).unwrap().len(),
            1,
            "visible history stays"
        );
    }

    #[test]
    fn chat_account_locks_after_first_session_and_falls_back_on_removal() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let work = store.add_account("claude", "Work", "/a/w").unwrap();
        let chat = store.create_chat(&pid, "claude").unwrap();
        assert_eq!(chat.account_id, DEFAULT_ACCOUNT_ID);

        let chat = store.set_chat_account(&chat.id, &work.id).unwrap();
        assert_eq!(chat.account_id, work.id);
        store.set_chat_session(&chat.id, "s1").unwrap();
        assert!(
            store
                .set_chat_account(&chat.id, DEFAULT_ACCOUNT_ID)
                .is_err(),
            "locked once it has a session"
        );
        assert!(
            store.set_chat_account(&chat.id, &work.id).is_ok(),
            "re-setting the same account is fine"
        );

        store.upsert_quota(&work.id, "five_hour", 0.5, 1).unwrap();
        store.remove_account(&work.id).unwrap();
        let chat = store.get_chat(&chat.id).unwrap();
        assert_eq!(
            (chat.account_id.as_str(), chat.session_id),
            (DEFAULT_ACCOUNT_ID, None)
        );
        assert!(store.list_quotas().unwrap().is_empty());
    }

    #[test]
    fn unread_and_quota_snapshots() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let chat = store.create_chat(&pid, "claude").unwrap();
        let before = store.get_chat(&chat.id).unwrap().updated_at;
        assert!(store.set_chat_unread(&chat.id, true).unwrap().unread);
        assert_eq!(store.chat_counts().unwrap().unread, 1);
        assert_eq!(
            store.get_chat(&chat.id).unwrap().updated_at,
            before,
            "reading isn't activity"
        );

        assert_eq!(
            store
                .upsert_quota(DEFAULT_ACCOUNT_ID, "five_hour", 0.25, 100)
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .upsert_quota(DEFAULT_ACCOUNT_ID, "five_hour", 0.85, 200)
                .unwrap(),
            Some(0.25)
        );
        let q = store.list_quotas().unwrap();
        assert_eq!((q.len(), q[0].utilization, q[0].resets_at), (1, 0.85, 200));
    }

    #[test]
    fn usage_stats_sum_turns_fill_days_and_bucket() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let dir = temp_dir();
        let other = store
            .add_project(dir.to_str().unwrap(), Some("Repo"))
            .unwrap();
        let a = store.create_chat(&pid, "claude").unwrap();
        let b = store.create_chat(&other.id, "claude").unwrap();
        let work = store.add_account("claude", "Work", "/a/w").unwrap();
        store.set_chat_account(&b.id, &work.id).unwrap();

        finished_turn(&store, &a.id, 0, 9, "opus", 50, 5_000);
        finished_turn(&store, &a.id, 0, 9, "opus", 50, 45_000);
        finished_turn(&store, &b.id, 2, 22, "haiku", 20, 700_000);
        finished_turn(&store, &b.id, 40, 9, "haiku", 999, 1_000); // outside week and month
        let running = store
            .begin_turn(&a.id, &UserInput::plain("still going"))
            .unwrap();
        store.save_turn(&running).unwrap(); // running turns never count

        let today = Local::now().date_naive();
        let week = store.usage_stats(StatsPeriod::Week, None, today).unwrap();
        assert_eq!(week.turns, 3);
        assert_eq!(week.tokens_out, 120);
        assert_eq!(week.tokens_in, 3 * 100);
        assert_eq!((week.chats, week.projects), (2, 2));
        assert_eq!(week.daily.len(), 7);
        assert_eq!(week.daily.last().unwrap().turns, 2, "today last");
        assert_eq!(
            week.daily.iter().map(|d| d.turns).sum::<u64>(),
            week.turns,
            "days sum to the total"
        );
        assert_eq!(
            week.daily.iter().map(|d| d.tokens).sum::<u64>(),
            week.tokens_in + week.tokens_out
        );
        assert_eq!(
            (week.hourly[9], week.hourly[22], week.peak_hour),
            (2, 1, Some(9))
        );
        assert_eq!(week.by_model[0].name, "opus");
        assert_eq!(week.by_project.len(), 2);
        let buckets: Vec<u64> = week.turn_length.iter().map(|b| b.turns).collect();
        assert_eq!(buckets, vec![1, 0, 1, 0, 0, 1]);
        assert_eq!(week.avg_turn_ms, Some((5_000 + 45_000 + 700_000) / 3));

        let work_only = store
            .usage_stats(StatsPeriod::Week, Some(&work.id), today)
            .unwrap();
        assert_eq!(work_only.turns, 1);
        assert_eq!(
            store
                .usage_stats(StatsPeriod::Month, None, today)
                .unwrap()
                .daily
                .len(),
            30
        );
        let all = store.usage_stats(StatsPeriod::All, None, today).unwrap();
        assert_eq!(all.turns, 4);
        assert_eq!(
            all.daily.len(),
            41,
            "from the first active day through today"
        );

        // Usage history survives deleting the project.
        store.remove_project(&other.id).unwrap();
        let after = store.usage_stats(StatsPeriod::All, None, today).unwrap();
        assert_eq!(after.turns, 4);
        assert!(after.by_project.iter().any(|p| p.name == "Removed project"));
    }

    #[test]
    fn agent_rows_report_context_use() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let chat = store.create_chat(&pid, "claude").unwrap();
        store.create_chat(&pid, "claude").unwrap();
        finished_turn(&store, &chat.id, 0, 10, "opus", 5, 1000);
        let rows = store.agent_rows(10).unwrap();
        assert_eq!(rows.len(), 2);
        let row = rows.iter().find(|r| r.chat.id == chat.id).unwrap();
        assert_eq!(row.project_name, DEFAULT_PROJECT_NAME);
        assert_eq!(row.context_used, Some(0.1)); // 100 input tokens of a 1000 window
        assert_eq!(row.model.as_deref(), Some("opus"));
    }

    #[test]
    fn upgrading_to_v4_backfills_usage_from_old_turns() {
        let dir = temp_dir();
        let db = dir.join("agent.sqlite3");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL); INSERT INTO schema_version VALUES (3);").unwrap();
            for m in &MIGRATIONS[..3] {
                conn.execute_batch(m).unwrap();
            }
            conn.execute_batch(
                "INSERT INTO projects VALUES ('p', 'Default', NULL, 1, '2026-10-26T00:00:00Z', '2026-10-26T00:00:00Z');
                 INSERT INTO chats (id, project_id, title, provider, status, archived, created_at, updated_at)
                   VALUES ('c', 'p', 'Old', 'claude', 'idle', 0, '2026-10-26T00:00:00Z', '2026-10-26T00:00:00Z');",
            )
            .unwrap();
            // A v3-era turn JSON (no accountId field).
            let json = r#"{"id":"t","chatId":"c","seq":1,"prompt":"x","attachments":[],"status":"done","blocks":[],
                "model":"opus","usage":{"inputTokens":1,"outputTokens":2,"cacheReadTokens":3,"cacheWriteTokens":4},
                "contextWindow":1000,"costUsd":0.1,"durationMs":500,"deniedTools":[],"error":null,
                "startedAt":"2026-10-25T10:00:00Z","endedAt":"2026-10-25T10:00:01Z"}"#;
            conn.execute(
                "INSERT INTO turns VALUES ('t', 'c', 1, 'done', ?1, '2026-10-25T10:00:00Z')",
                [json],
            )
            .unwrap();
        }
        let store = AgentStore::open(&db).unwrap();
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len() as i64);
        let today = NaiveDate::from_ymd_opt(2026, 10, 26).unwrap();
        let all = store.usage_stats(StatsPeriod::All, None, today).unwrap();
        assert_eq!((all.turns, all.tokens_in, all.tokens_out), (1, 8, 2));
        assert_eq!(store.get_chat("c").unwrap().account_id, DEFAULT_ACCOUNT_ID);
    }

    fn schedule_input(store: &AgentStore, recurrence: agent_core::Recurrence) -> ScheduleInput {
        ScheduleInput {
            title: " Morning news ".into(),
            prompt: "Summarize tech news".into(),
            project_id: store.list_projects().unwrap()[0].id.clone(),
            account_id: DEFAULT_ACCOUNT_ID.into(),
            model: Some("haiku".into()),
            permission_mode: PermissionMode::Default,
            recurrence,
        }
    }

    #[test]
    fn schedules_validate_plan_and_list() {
        use agent_core::Recurrence;
        let store = AgentStore::open_in_memory().unwrap();
        let s = store
            .create_schedule(&schedule_input(&store, Recurrence::EveryHours { hours: 6 }))
            .unwrap();
        assert_eq!(s.title, "Morning news");
        assert!(s.next_run_at.unwrap() > Utc::now());

        let mut bad = schedule_input(
            &store,
            Recurrence::Daily {
                hour: 25,
                minute: 0,
            },
        );
        assert!(store.create_schedule(&bad).is_err(), "invalid time");
        bad.recurrence = Recurrence::Once {
            at: Utc::now() - Duration::minutes(1),
        };
        assert!(store.create_schedule(&bad).is_err(), "once in the past");
        bad.recurrence = Recurrence::Daily { hour: 9, minute: 0 };
        bad.project_id = "missing".into();
        assert!(store.create_schedule(&bad).is_err(), "unknown project");

        let off = store.set_schedule_enabled(&s.id, false).unwrap();
        assert!(!off.enabled);
        assert_eq!(store.list_schedules().unwrap().len(), 1);
        assert!(
            store
                .due_schedules(Utc::now() + Duration::days(1))
                .unwrap()
                .is_empty(),
            "disabled never due"
        );
    }

    #[test]
    fn advancing_counts_from_the_planned_time_and_skips_the_past() {
        use agent_core::Recurrence;
        let store = AgentStore::open_in_memory().unwrap();
        let s = store
            .create_schedule(&schedule_input(&store, Recurrence::EveryHours { hours: 6 }))
            .unwrap();
        let planned = s.next_run_at.unwrap();
        assert_eq!(
            store.due_schedules(planned).unwrap().len(),
            1,
            "due at its time"
        );

        // Ran 10 minutes late: next stays on the 6h grid (no drift).
        let next = store
            .advance_schedule(&s.id, planned, planned + Duration::minutes(10))
            .unwrap();
        assert_eq!(next.next_run_at, Some(planned + Duration::hours(6)));
        assert_eq!(next.last_run_at, Some(planned));

        // Kite was closed for 20h: the next run is the next *future* slot,
        // not a replay of the three missed ones.
        let next = store
            .advance_schedule(&s.id, planned, planned + Duration::hours(20))
            .unwrap();
        assert_eq!(next.next_run_at, Some(planned + Duration::hours(24)));

        // A Once schedule has nothing after it runs.
        let once_at = Utc::now() + Duration::hours(1);
        let once = store
            .create_schedule(&schedule_input(&store, Recurrence::Once { at: once_at }))
            .unwrap();
        assert_eq!(
            store
                .advance_schedule(&once.id, once_at, once_at)
                .unwrap()
                .next_run_at,
            None
        );
    }

    #[test]
    fn re_enabling_plans_the_next_future_time() {
        use agent_core::Recurrence;
        let store = AgentStore::open_in_memory().unwrap();
        let s = store
            .create_schedule(&schedule_input(
                &store,
                Recurrence::Daily { hour: 9, minute: 0 },
            ))
            .unwrap();
        store.set_schedule_enabled(&s.id, false).unwrap();
        // Simulate the planned time passing while it was off.
        let mut stale = store.get_schedule(&s.id).unwrap();
        stale.next_run_at = Some(Utc::now() - Duration::days(2));
        store.write_schedule(&stale).unwrap();
        let on = store.set_schedule_enabled(&s.id, true).unwrap();
        assert!(on.next_run_at.unwrap() > Utc::now());
    }

    #[test]
    fn runs_record_history_that_outlives_the_schedule() {
        use agent_core::Recurrence;
        let dir = temp_dir();
        let db = dir.join("agent.sqlite3");
        let (sid, chat_id) = {
            let store = AgentStore::open(&db).unwrap();
            let s = store
                .create_schedule(&schedule_input(&store, Recurrence::EveryHours { hours: 1 }))
                .unwrap();
            let pid = store.list_projects().unwrap()[0].id.clone();
            let chat = store.create_chat(&pid, "claude").unwrap();
            let t = s.next_run_at.unwrap();
            let run = store
                .begin_run(&s, t, RunStatus::Running, None, false)
                .unwrap();
            store.set_run_chat(&run.id, &chat.id).unwrap();
            assert_eq!(store.running_runs().unwrap(), 1);
            assert_eq!(
                store.running_run_for_chat(&chat.id).unwrap().unwrap().id,
                run.id
            );

            let skipped = store
                .begin_run(&s, t, RunStatus::Skipped, Some("Missed".into()), false)
                .unwrap();
            assert!(skipped.finished_at.is_some());
            (s.id, chat.id)
            // dropped with a run still "running" = Kite quit mid-run
        };
        let store = AgentStore::open(&db).unwrap();
        let runs = store.list_runs(Some(&sid), 10).unwrap();
        assert_eq!(runs.len(), 2);
        let crashed = runs
            .iter()
            .find(|r| r.chat_id.as_deref() == Some(chat_id.as_str()))
            .unwrap();
        assert_eq!(
            crashed.status,
            RunStatus::Failed,
            "a run can't survive a restart"
        );
        assert!(store.running_run_for_chat(&chat_id).unwrap().is_none());

        store.delete_schedule(&sid).unwrap();
        assert_eq!(
            store.list_runs(None, 10).unwrap().len(),
            2,
            "history kept after delete"
        );
        assert_eq!(
            store.list_runs(None, 10).unwrap()[0].schedule_title,
            "Morning news"
        );
    }

    #[test]
    fn memories_add_dedupe_edit_search_delete() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let m = store
            .add_memory(Some(&pid), "We deploy the backend on Railway behind nginx")
            .unwrap();
        assert_eq!(
            store
                .add_memory(Some(&pid), "We deploy the backend on Railway behind nginx")
                .unwrap()
                .id,
            m.id,
            "dedupe"
        );
        store
            .add_memory(None, "Prefer pnpm over npm in every repo")
            .unwrap();
        assert!(store.add_memory(Some("nope"), "x").is_err());

        let hits = store.list_memories(Some("railway deploy")).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(store.list_memories(None).unwrap().len(), 2);

        let edited = store
            .update_memory(&m.id, "We deploy on Fly.io now", true)
            .unwrap();
        assert!(edited.pinned);
        assert!(
            store.list_memories(Some("railway")).unwrap().is_empty(),
            "FTS index follows edits"
        );
        assert_eq!(store.list_memories(Some("fly")).unwrap().len(), 1);
        assert_eq!(
            store.list_memories(Some("railw")).unwrap().len(),
            0,
            "old text no longer indexed"
        );
        assert_eq!(
            store.list_memories(Some("pnp")).unwrap().len(),
            1,
            "prefix search"
        );
        // FTS syntax in a query is treated as plain words, never an error.
        assert!(store.list_memories(Some("\"unbalanced OR (")).is_ok());

        store.delete_memory(&m.id).unwrap();
        assert!(
            store.list_memories(Some("fly")).unwrap().is_empty(),
            "FTS index follows deletes"
        );
    }

    #[test]
    fn recall_pins_matches_scope_and_budget() {
        let store = AgentStore::open_in_memory().unwrap();
        let pid = store.list_projects().unwrap()[0].id.clone();
        let dir = temp_dir();
        let other = store
            .add_project(dir.to_str().unwrap(), Some("Other"))
            .unwrap();

        let pinned = store
            .add_memory(None, "Always answer in British English")
            .unwrap();
        store.update_memory(&pinned.id, &pinned.text, true).unwrap();
        store
            .add_memory(Some(&pid), "The staging database is Postgres 16 on Neon")
            .unwrap();
        store
            .add_memory(Some(&other.id), "Other project uses MySQL for the database")
            .unwrap();
        store
            .add_memory(None, "Unrelated note about coffee")
            .unwrap();

        let got = store
            .recall_memories(
                &pid,
                "Migrate the staging database schema",
                MEMORY_BUDGET_CHARS,
            )
            .unwrap();
        let texts: Vec<_> = got.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts[0], "Always answer in British English", "pinned first");
        assert_eq!(got[0].reason, "Pinned");
        assert!(texts.contains(&"The staging database is Postgres 16 on Neon"));
        assert!(
            !texts.iter().any(|t| t.contains("MySQL")),
            "other project's memories never leak"
        );
        assert!(
            !texts.iter().any(|t| t.contains("coffee")),
            "irrelevant ones aren't recalled"
        );
        let neon = got.iter().find(|r| r.text.contains("Neon")).unwrap();
        assert!(
            neon.reason.contains("“staging”") && neon.reason.contains("“database”"),
            "{}",
            neon.reason
        );
        assert_eq!(
            store.get_memory(&neon.id).unwrap().use_count,
            1,
            "recall marks use"
        );

        // Budget: only the pinned one fits in 40 chars.
        let tight = store.recall_memories(&pid, "staging database", 40).unwrap();
        assert_eq!(tight.len(), 1);
    }

    #[test]
    fn upgrades_a_v1_database_in_place() {
        let dir = temp_dir();
        let db = dir.join("agent.sqlite3");
        {
            // Exactly what a Phase 1 build left on disk.
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(MIGRATIONS[0]).unwrap();
            conn.execute_batch(
                "CREATE TABLE schema_version (version INTEGER NOT NULL);
                 INSERT INTO schema_version VALUES (1);
                 INSERT INTO projects VALUES ('p', 'Default', NULL, 1, '2026-10-26T00:00:00Z', '2026-10-26T00:00:00Z');
                 INSERT INTO chats (id, project_id, title, provider, status, archived, created_at, updated_at)
                   VALUES ('c', 'p', 'Old chat', 'claude', 'idle', 0, '2026-10-26T00:00:00Z', '2026-10-26T00:00:00Z');",
            )
            .unwrap();
        }
        let store = AgentStore::open(&db).unwrap();
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len() as i64);
        let chat = store.get_chat("c").unwrap();
        assert_eq!(
            (chat.title.as_str(), chat.permission_mode, chat.model),
            ("Old chat", PermissionMode::Default, None)
        );
        assert_eq!(
            store.begin_turn("c", &UserInput::plain("hi")).unwrap().seq,
            1
        );
    }

    #[test]
    fn refuses_a_database_from_a_newer_build() {
        let dir = temp_dir();
        let db = dir.join("agent.sqlite3");
        drop(AgentStore::open(&db).unwrap());
        Connection::open(&db)
            .unwrap()
            .execute("UPDATE schema_version SET version = 999", [])
            .unwrap();
        let err = AgentStore::open(&db).err().expect("must refuse");
        assert!(err.to_string().contains("newer version"), "{err}");
    }
}
