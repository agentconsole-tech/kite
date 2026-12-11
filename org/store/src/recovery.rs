//! Recovery actions (`issue_recovery_actions`; features
//! `recovery/diagnosis`, `recovery/bounded-continuation`,
//! `recovery/source-action`, `recovery/exhaustion`, `recovery/unknown-outcome`).
//! The rules are `org_core::recovery`; this module keeps one open action per
//! task and applies them:
//!
//! - `retrying` / `waiting_quota`: the same agent continues once
//!   `next_attempt_at` passes (`ready_work` waits for it). The agent is put
//!   back to `idle`, so a transient failure doesn't need the Board.
//! - `needs_board`: the Board owns it (Inbox). The source task keeps its
//!   assignee; nothing substitutes. The Board retries, reassigns or resolves.
//! - A successful run on the task resolves it as `recovered`.

use chrono::Duration;
use org_core::recovery::{Cause, Plan};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::load_task;
use crate::OrgStore;

/// One task's recovery after a failed run.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryAction {
    pub id: Id,
    pub org_id: Id,
    pub task_id: Id,
    pub agent_id: Id,
    pub last_run_id: Option<Id>,
    pub cause: Cause,
    /// Plain-language diagnosis for the Board.
    pub explanation: String,
    /// The run's own error (evidence).
    pub message: String,
    /// Tool that was mid-flight when the run died (outcome uncertain).
    pub uncertain_tool: Option<String>,
    pub attempts: u32,
    pub max_attempts: u32,
    /// `retrying` | `waiting_quota` | `needs_board` | `resolved`.
    pub status: String,
    pub next_attempt_at: Option<Timestamp>,
    pub resolution: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

fn row_to_action(r: &Row<'_>) -> rusqlite::Result<RecoveryAction> {
    let stored = sql::get_enum(r, "cause", Cause::parse)?;
    let message: String = r.get("message")?;
    // Older releases stored failures the classifier didn't know as `unknown`.
    // A newer classifier can still name one from the same evidence, so name it
    // on read: the Inbox gets the actionable cause without rewriting history.
    let cause = if stored == Cause::Unknown {
        org_core::recovery::classify(&message)
    } else {
        stored
    };
    Ok(RecoveryAction {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        agent_id: r.get("agent_id")?,
        last_run_id: r.get("last_run_id")?,
        explanation: cause.explain().to_string(),
        cause,
        message,
        uncertain_tool: r.get("uncertain_tool")?,
        attempts: r.get::<_, i64>("attempts")? as u32,
        max_attempts: org_core::recovery::MAX_ATTEMPTS,
        status: r.get("status")?,
        next_attempt_at: sql::get_ts_opt(r, "next_attempt_at")?,
        resolution: r.get("resolution")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

const OPEN: &str = "SELECT * FROM recovery_actions WHERE task_id = ?1 AND status <> 'resolved'";

impl OrgStore {
    /// The open recovery for a task, if any.
    pub fn open_recovery(&self, task_id: &str) -> Result<Option<RecoveryAction>> {
        self.read(|c| {
            c.query_row(OPEN, [task_id], row_to_action)
                .optional()
                .map_err(sql::err)
        })
    }

    /// Record a failed run and apply the plan. `quota_reset` is when the
    /// provider window resets, if known. Returns the action as saved.
    #[allow(clippy::too_many_arguments)]
    pub fn record_failure(
        &self,
        task_id: &Id,
        agent_id: &Id,
        run_id: &Id,
        cause: Cause,
        message: &str,
        uncertain_tool: Option<&str>,
        plan: Plan,
        quota_reset: Option<Timestamp>,
    ) -> Result<RecoveryAction> {
        self.write(|tx, now| record_failure_in_tx(tx, now, task_id, agent_id, run_id, cause, message, uncertain_tool, plan, quota_reset))
    }

    /// A run on the task succeeded: close its recovery.
    pub fn resolve_recovered(&self, task_id: &Id) -> Result<()> {
        self.write(|tx, now| {
            let Some(a) = tx.query_row(OPEN, [task_id], row_to_action).optional().map_err(sql::err)? else { return Ok(()) };
            tx.execute(
                "UPDATE recovery_actions SET status = 'resolved', resolution = 'recovered', next_attempt_at = NULL, updated_at = ?2 WHERE id = ?1",
                params![a.id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&a.org_id, &Actor::System, "recovery.recovered", "task", task_id).agent(&a.agent_id).details(json!({ "attempts": a.attempts })))?;
            Ok(())
        })
    }

    /// Open recovery actions (all, or just those the Board owns).
    pub fn recovery_actions(&self, org_id: &str, board_only: bool) -> Result<Vec<RecoveryAction>> {
        self.read(|c| {
            let text = if board_only {
                "SELECT * FROM recovery_actions WHERE org_id = ?1 AND status = 'needs_board' ORDER BY updated_at DESC"
            } else {
                "SELECT * FROM recovery_actions WHERE org_id = ?1 AND status <> 'resolved' ORDER BY updated_at DESC"
            };
            let mut stmt = c.prepare(text).map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_action).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Board: try again now with a fresh attempt budget. An uncertain outcome
    /// needs `checked = true` (the Board looked at what the tool did).
    pub fn retry_recovery(
        &self,
        actor: &Actor,
        action_id: &Id,
        checked: bool,
    ) -> Result<RecoveryAction> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board can retry a recovery"));
        }
        self.write(|tx, now| {
            let a = tx
                .query_row("SELECT * FROM recovery_actions WHERE id = ?1", [action_id], row_to_action)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Recovery action"))?;
            if a.status == "resolved" {
                return Err(OrgError::invalid("This recovery is already closed"));
            }
            if let Some(tool) = &a.uncertain_tool {
                if !checked {
                    return Err(OrgError::invalid(format!("The run stopped while using {tool}; check what it did before retrying")));
                }
            }
            tx.execute(
                "UPDATE recovery_actions SET status = 'retrying', attempts = 0, uncertain_tool = NULL, next_attempt_at = ?2, updated_at = ?2 WHERE id = ?1",
                params![action_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            tx.execute(
                "UPDATE agents SET status = 'idle', error_reason = NULL, updated_at = ?2 WHERE id = ?1 AND status = 'error'",
                params![a.agent_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&a.org_id, actor, "recovery.retried", "task", &a.task_id).agent(&a.agent_id))?;
            tx.query_row("SELECT * FROM recovery_actions WHERE id = ?1", [action_id], row_to_action).map_err(sql::err)
        })
    }

    /// Board: close without retrying (the Board fixed it, reassigned, or gave up).
    pub fn resolve_recovery(
        &self,
        actor: &Actor,
        action_id: &Id,
        note: Option<&str>,
    ) -> Result<RecoveryAction> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board can resolve a recovery"));
        }
        self.write(|tx, now| {
            let a = tx
                .query_row("SELECT * FROM recovery_actions WHERE id = ?1", [action_id], row_to_action)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Recovery action"))?;
            if a.status == "resolved" {
                return Ok(a);
            }
            tx.execute(
                "UPDATE recovery_actions SET status = 'resolved', resolution = ?2, next_attempt_at = NULL, updated_at = ?3 WHERE id = ?1",
                params![action_id, note.unwrap_or("Resolved by the Board"), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&a.org_id, actor, "recovery.resolved", "task", &a.task_id).agent(&a.agent_id).details(json!({ "note": note })))?;
            tx.query_row("SELECT * FROM recovery_actions WHERE id = ?1", [action_id], row_to_action).map_err(sql::err)
        })
    }
}

/// [`OrgStore::record_failure`] inside a caller's transaction (used by
/// crash recovery on open, so the interrupted run counts as an attempt).
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_failure_in_tx(
    tx: &rusqlite::Transaction<'_>,
    now: Timestamp,
    task_id: &str,
    agent_id: &str,
    run_id: &str,
    cause: Cause,
    message: &str,
    uncertain_tool: Option<&str>,
    plan: Plan,
    quota_reset: Option<Timestamp>,
) -> Result<RecoveryAction> {
    let task = load_task(tx, task_id)?;
    let existing = tx.query_row(OPEN, [task_id], row_to_action).optional().map_err(sql::err)?;
    let attempts = existing.as_ref().map(|a| a.attempts).unwrap_or(0) + 1;
    let (status, next): (&str, Option<Timestamp>) = match plan {
        Plan::RetryIn(secs) => ("retrying", Some(now + Duration::seconds(secs as i64))),
        Plan::WaitForQuota => ("waiting_quota", Some(quota_reset.filter(|t| *t > now).unwrap_or(now + Duration::minutes(30)))),
        Plan::Escalate => ("needs_board", None),
    };
    let id = match &existing {
        Some(a) => {
            tx.execute(
                "UPDATE recovery_actions SET last_run_id = ?2, cause = ?3, message = ?4, uncertain_tool = ?5, attempts = ?6,
                     status = ?7, next_attempt_at = ?8, updated_at = ?9 WHERE id = ?1",
                params![a.id, run_id, cause.as_str(), message, uncertain_tool, attempts as i64, status, sql::ts_opt(next), sql::ts(now)],
            )
            .map_err(sql::err)?;
            a.id.clone()
        }
        None => {
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO recovery_actions (id, org_id, task_id, agent_id, last_run_id, cause, message, uncertain_tool, attempts, status,
                                               next_attempt_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
                params![id, task.org_id, task_id, agent_id, run_id, cause.as_str(), message, uncertain_tool, attempts as i64, status, sql::ts_opt(next), sql::ts(now)],
            )
            .map_err(sql::err)?;
            id
        }
    };
    if status != "needs_board" {
        // A transient failure doesn't need the Board: the agent is free to continue.
        tx.execute(
            "UPDATE agents SET status = 'idle', error_reason = NULL, updated_at = ?2 WHERE id = ?1 AND status = 'error'",
            params![agent_id, sql::ts(now)],
        )
        .map_err(sql::err)?;
    }
    let action = if status == "needs_board" { "recovery.escalated" } else { "recovery.scheduled" };
    ledger::record(
        tx,
        now,
        Entry::new(&task.org_id, &Actor::System, action, "task", task_id)
            .agent(agent_id)
            .run(run_id)
            .details(json!({ "cause": cause, "attempt": attempts, "status": status, "nextAttemptAt": next, "uncertainTool": uncertain_tool })),
    )?;
    tx.query_row("SELECT * FROM recovery_actions WHERE id = ?1", [&id], row_to_action).map_err(sql::err)
}

/// Attempts already made on a task's open recovery (0 when none is open).
pub(crate) fn open_attempts(tx: &rusqlite::Transaction<'_>, task_id: &str) -> Result<u32> {
    Ok(tx.query_row(OPEN, [task_id], row_to_action).optional().map_err(sql::err)?.map(|a| a.attempts).unwrap_or(0))
}
