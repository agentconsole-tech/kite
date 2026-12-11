//! # org-store
//!
//! SQLite persistence for Kite's org engine (`plan/v2/08-org-port.md`
//! §8.8 step 2). One file, `<app data>/org/org.sqlite3`, in WAL mode, same
//! conventions as `agent-store`: hand-rolled append-only migrations
//! ([`schema::MIGRATIONS`]), a sync API behind a `Mutex<Connection>`, and
//! invariants enforced here rather than in the UI.
//!
//! Three rules every write follows:
//! 1. **Rules from `org-core`.** Status changes, checkout, the org tree,
//!    budgets and approvals are decided by `org-core`'s pure functions; this
//!    crate applies the result.
//! 2. **Guards in SQL.** Anything two callers could race on (checkout,
//!    status changes, the task counter) is one guarded statement inside a
//!    transaction, so the database decides who wins.
//! 3. **Ledger in the same transaction.** Every mutation calls
//!    [`ledger::record`] before committing, so a change without its Ledger
//!    entry can't exist. The `ledger` table rejects UPDATE and DELETE.
//!
//! On open, runs left `queued`/`running` by a previous app session fail with
//! a clear error and their agents go back to `idle`: no agent process
//! outlives Kite (`agent-supervisor` kills them on exit). The rule is
//! to surface interruptions, not hide them, so each one is also written to
//! the Ledger.

/// Hire, revisions, pause/resume/terminate, reporting lines, org chart.
pub mod agents;
/// Approvals: request, decide, revise, resubmit, cancel, comments.
pub mod approvals;
/// Tasks parked on a Board approval so the agent is free meanwhile (v61).
pub mod approval_waits;
/// Budgets: policies, costs, incidents, overrides, spend.
pub mod budgets;

/// Paid accounts and seats, their fees and duplicate links.
pub mod subscriptions;

/// Local plugin installation, configuration and lifecycle.
pub mod plugins;

/// Account pools: agents bound to them, task pins, the round-robin cursor (v41).
pub mod account_pools;
/// Quick AI services: company settings and the call history (v34).
pub mod ai_services;
/// Announcement dismissals (per person) and experimental flags (per Mac), v33.
pub mod announcements;
/// Database health, backups (VACUUM INTO), read-only backup checks, storage usage.
pub mod backup;
/// The Kite account that claimed the local Board (v41).
pub mod board;
/// Cases: records, links, handoffs.
pub mod cases;
/// External chat channels: channels, senders, threads, message log (v29).
pub mod channels;
/// The kite CLI's sign-in: login requests (token hashes only) and tokens (v37).
pub mod cli;
/// Agent complaints and suggestions.
pub mod commentary;
/// The conference room: messages and owed replies (v35).
pub mod conference;
/// Connected apps: the connection, app checks, grants, action policies.
pub mod connectors;
/// Standing conversations with agents.
pub mod conversations;
/// Home numbers.
pub mod dashboard;
/// Task documents (revisions, restore), annotation threads, attachments, work products, the library.
pub mod documents;
/// Execution environments and their agent/project assignments (v40).
pub mod environments;
/// Feedback votes on agent comments (v36).
pub mod feedback;
/// Guard's findings over time.
pub mod findings;
/// Where the first run is, so it survives quitting.
pub mod first_run;
/// The first run's first win (v59): its task, agent and whether to pause it again.
pub mod first_wins;
/// Flows: definitions, runs, and the tasks failing opens.
pub mod flows;
/// Tool gateways, access profiles and gateway activity (v39).
pub mod gateways;
/// Task tree holds: pause a task and its subtree, resume it (v26).
pub mod holds;
/// Personal task Inbox: views, read state, archive and snooze (v25).
pub mod inbox;
/// Intake: the queue of unowned work, who claimed it, who it was routed to, and agents' running notes (v54).
pub mod intake;
/// Questions and confirmations, with exactly-once delivery.
pub mod interactions;
/// The append-only Ledger.
pub mod ledger;
/// Anthropic Managed Agents profiles.
pub mod managed_agents;
/// The Map's latest scans and who owns which part.
pub mod map;
/// Agent-built maps: builds of a repo's system design or a service's data flow.
pub mod map_builds;
/// Repo agents (v60): an agent bound to one repository in a project, and its repo knowledge.
pub mod repo_agents;
/// Members and invites of a shared org.
pub mod members;
/// Ledger entries turned into notifications for the Board.
pub mod notify;
/// Orgs.
pub mod orgs;
/// Goal plans, autonomy suggestions and the daily brief.
pub mod plans;
/// "Always allow" rules for the policy gate.
pub mod policy;
/// Saved sidebar and task-view arrangements.
pub mod preferences;
/// Private tasks and projects in shared orgs: visibility, sharing, project members (v31).
pub mod privacy;
/// What the orchestrator starts next.
pub mod queue;
/// Recovery actions for failed runs.
pub mod recovery;
/// Routines: definitions, revisions, schedules, firings and history.
pub mod routines;
/// Runs: queue (budget admission), start, finish.
pub mod runs;
/// Each agent's track record over the last 30 days (derived, never stored).
pub mod scorecard;
/// Per-company observability and prompt-injection guard settings, with detections (v40).
pub mod runtime_settings;
mod schema;
/// Full-text search over tasks, comments, documents, projects and agents.
pub mod search;
/// Secret metadata, bindings and agent API keys (never values).
pub mod secrets;
/// Workspace services in task worktrees (v40).
pub mod services;
/// Work in a shared org: devices, hosting, claims and leases.
pub mod shared;
/// Git repositories as skill sources (v41).
pub mod skill_sources;
/// Skill Studio records (v32): numbered skill versions and bounded test runs.
pub mod skill_studio;
/// The org's skill library and each agent's skill rule.
pub mod skills;
mod sql;
/// Sprints (v57): time-boxed commitments, carry-over and progress.
pub mod sprints;
/// Status cards: saved questions and their refreshes.
pub mod status_cards;
/// Board follow-ups queued while an agent works.
pub mod steering;
/// Work → Tasks: filtered, sorted, grouped rows with names resolved.
pub mod task_views;
/// Tasks: create, list, patch, status, checkout, comments, blockers.
pub mod tasks;
/// Which org templates each company has installed.
pub mod templates;
/// Webhook triggers for routines and their one-time receipts (v41).
pub mod webhooks;
/// Liveness for tasks parked on delegated work (v46).
pub mod waits;
/// Goals and projects.
pub mod work;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use chrono::Utc;
use org_core::{Actor, OrgError, Result, Timestamp};
use rusqlite::{Connection, OptionalExtension, Transaction};

pub use schema::MIGRATIONS;

/// Source of "now". Real time by default; fixed in tests so budget windows
/// and timestamps are deterministic.
pub type Clock = Box<dyn Fn() -> Timestamp + Send + Sync>;

/// The org database. Cheap to share behind an `Arc`; writes are serialized.
pub struct OrgStore {
    conn: Mutex<Connection>,
    clock: Clock,
}

impl OrgStore {
    /// Open (and migrate) the database at `path`, then recover what a closed app left running.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| OrgError::storage(format!("Can't create {}: {e}", dir.display())))?;
        }
        let conn = Connection::open(path).map_err(sql::err)?;
        // WAL: the Dashboard reads while a run writes; a crash loses at most
        // the in-flight transaction. NORMAL is the WAL-recommended sync level.
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(sql::err)?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(sql::err)?;
        Self::init(conn, Box::new(Utc::now))
    }

    /// Open the team server's database. Unlike [`Self::open`], a restart here doesn't mean runs
    /// died: they're on people's Macs. So leased runs carry on, and only runs that never got a
    /// lease are ended.
    pub fn open_shared(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| OrgError::storage(format!("Can't create {}: {e}", dir.display())))?;
        }
        let mut conn = Connection::open(path).map_err(sql::err)?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(sql::err)?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(sql::err)?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(sql::err)?;
        migrate(&mut conn)?;
        let store = OrgStore {
            conn: Mutex::new(conn),
            clock: Box::new(Utc::now),
        };
        store.end_unleased_runs()?;
        Ok(store)
    }

    /// In-memory database for tests; same migrations and invariants.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(
            Connection::open_in_memory().map_err(sql::err)?,
            Box::new(Utc::now),
        )
    }

    /// In-memory database with a fixed or scripted clock (tests).
    pub fn open_in_memory_with_clock(clock: Clock) -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(sql::err)?, clock)
    }

    fn init(mut conn: Connection, clock: Clock) -> Result<Self> {
        // Off by default in SQLite; needed for ON DELETE CASCADE / SET NULL.
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(sql::err)?;
        migrate(&mut conn)?;
        let store = OrgStore {
            conn: Mutex::new(conn),
            clock,
        };
        store.recover_interrupted()?;
        Ok(store)
    }

    /// Now, from the store's clock.
    pub fn now(&self) -> Timestamp {
        (self.clock)()
    }

    /// Number of migrations applied.
    pub fn schema_version(&self) -> Result<usize> {
        let conn = self.lock();
        let v: i64 = conn
            .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
            .map_err(sql::err)?;
        Ok(v as usize)
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves the connection usable (each
        // write is its own transaction), so recover from poisoning.
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Run `f` in a transaction and commit if it returns Ok.
    pub(crate) fn write<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>, Timestamp) -> Result<T>,
    ) -> Result<T> {
        let now = self.now();
        let mut conn = self.lock();
        let tx = conn.transaction().map_err(sql::err)?;
        let out = f(&tx, now)?;
        tx.commit().map_err(sql::err)?;
        Ok(out)
    }

    /// Read-only access (no transaction needed for single statements).
    pub(crate) fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let conn = self.lock();
        f(&conn)
    }

    /// Record one agent tool call in the Ledger. `details` must be a small,
    /// redacted summary: never the tool's full input.
    pub fn record_tool_call(
        &self,
        actor: &Actor,
        org_id: &str,
        run_id: &str,
        tool: &str,
        outcome: &str,
        details: serde_json::Value,
    ) -> Result<()> {
        self.write(|tx, now| {
            let mut entry = ledger::Entry::new(org_id, actor, "tool.called", "tool", tool)
                .run(run_id)
                .details(serde_json::json!({ "outcome": outcome, "details": details }));
            if let Actor::Agent(id) = actor {
                entry = entry.agent(id);
            }
            ledger::record(tx, now, entry)
        })
    }

    fn recover_interrupted(&self) -> Result<()> {
        self.write(|tx, now| {
            type Interrupted = (String, String, String, Option<String>, String);
            let interrupted: Vec<Interrupted> = {
                let mut stmt = tx
                    .prepare("SELECT id, org_id, agent_id, task_id, status FROM runs WHERE status IN ('queued', 'running')")
                    .map_err(sql::err)?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            for (run_id, org_id, agent_id, task_id, status) in &interrupted {
                tx.execute(
                    "UPDATE runs SET status = 'failed', error = ?3,
                         reserved_micros = 0, finished_at = ?2 WHERE id = ?1",
                    rusqlite::params![run_id, sql::ts(now), INTERRUPTED_RUN],
                )
                .map_err(sql::err)?;
                // Its task stays assigned and in progress, so the engine picks
                // it up again; only the dead run's lock goes.
                tx.execute(
                    "UPDATE tasks SET checkout_run_id = NULL, execution_run_id = NULL, execution_locked_at = NULL
                     WHERE execution_run_id = ?1 OR checkout_run_id = ?1",
                    [run_id],
                )
                .map_err(sql::err)?;
                ledger::record(
                    tx,
                    now,
                    ledger::Entry::new(org_id, &org_core::Actor::System, "run.interrupted", "run", run_id)
                        .agent(agent_id)
                        .run(run_id),
                )?;
                // A run that had started may have done part of its work: count it
                // as a failed attempt, so the retry is bounded and backs off, and
                // a run that keeps crashing Kite ends up with the Board instead of
                // looping. A run still queued never started, so it costs nothing.
                if let (Some(task_id), "running") = (task_id.as_deref(), status.as_str()) {
                    const WHY: &str = INTERRUPTED_RUN;
                    let cause = org_core::recovery::classify(WHY);
                    let attempt = recovery::open_attempts(tx, task_id)? + 1;
                    let plan = org_core::recovery::plan(cause, attempt, false, task_id);
                    recovery::record_failure_in_tx(tx, now, task_id, agent_id, run_id, cause, WHY, None, plan, None)?;
                }
            }
            tx.execute("UPDATE agents SET status = 'idle', updated_at = ?1 WHERE status = 'running'", [sql::ts(now)])
                .map_err(sql::err)?;
            // Answers claimed by a run that never sent its prompt go to the next run.
            interactions::release_stale_claims(tx)?;
            steering::release_stale_claims(tx)?;
            Ok(())
        })
    }
}

/// The error (and recovery message) of a run that was live when Kite closed.
/// The engine looks for it on start to escalate a crash mid-tool.
pub const INTERRUPTED_RUN: &str = "Kite closed before this run finished";

/// Bring the schema up to `MIGRATIONS.len()`, one transaction per step.
fn migrate(conn: &mut Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)")
        .map_err(sql::err)?;
    let current: Option<i64> = conn
        .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
        .optional()
        .map_err(sql::err)?;
    if current.is_none() {
        conn.execute("INSERT INTO schema_version (version) VALUES (0)", [])
            .map_err(sql::err)?;
    }
    let current = current.unwrap_or(0) as usize;
    if current > MIGRATIONS.len() {
        return Err(OrgError::storage(format!(
            "This org database was created by a newer version of Kite (schema v{current}); please update the app"
        )));
    }
    for (i, step) in MIGRATIONS.iter().enumerate().skip(current) {
        let tx = conn.transaction().map_err(sql::err)?;
        tx.execute_batch(step).map_err(sql::err)?;
        tx.execute("UPDATE schema_version SET version = ?1", [(i + 1) as i64])
            .map_err(sql::err)?;
        tx.commit().map_err(sql::err)?;
    }
    Ok(())
}
