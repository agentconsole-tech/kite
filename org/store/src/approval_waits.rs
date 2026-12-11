//! Tasks parked on a Board approval, so the agent is free meanwhile (v61).
//!
//! When an agent's tool call needs the Board and nobody answers within the
//! gate's short grace, the engine **parks** the task instead of holding the
//! agent's process open: [`OrgStore::park_on_approval`] records the ask in
//! `approval_waits`, moves the task to `blocked` and notes it on the thread.
//! The run then ends, so the agent (one identity, one run at a time) and the
//! run slot are free for other work.
//!
//! When the Board decides, [`OrgStore::settle_approval_wait`] writes the
//! verdict on the task and sends it back to `in_progress`; the orchestrator
//! resumes the agent in the same session with the verdict in its prompt. An
//! approval granted this way is **one-shot**: the gate lets exactly that call
//! (same tool, same input, same task and agent) through once, through
//! [`OrgStore::take_approved_call`], so the resumed agent doesn't ask again.
//!
//! Closing a task (done or cancelled) withdraws its open tool asks and closes
//! its recovery items (`close_for_task`); [`OrgStore::sweep_stale_asks`]
//! cleans up what older versions left behind, and tool asks whose run ended
//! without parking (Kite closed mid-wait).

use org_core::{Actor, ApprovalStatus, Id, Result, Task, TaskStatus, Timestamp};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{add_comment_in_tx, load_task, transition_in_tx};
use crate::OrgStore;

/// What happened to a parked ask when the Board decided it.
#[derive(Debug, Clone, PartialEq)]
pub struct SettledWait {
    /// The task, as it is now (back `in_progress` when nothing else holds it).
    pub task: Task,
    /// `approved`, `declined` or `withdrawn`.
    pub outcome: &'static str,
}

/// The note a withdrawn tool ask carries when its task closed.
const TASK_CLOSED: &str = "The task was closed";

/// The verdict line the resumed agent reads on its task thread.
fn verdict(outcome: &str, tool: &str, input: &Value, note: Option<&str>) -> String {
    let what = match input.get("command").and_then(Value::as_str) {
        Some(cmd) => format!("`{tool}`: `{}`", cmd.split_whitespace().collect::<Vec<_>>().join(" ")),
        None => format!("`{tool}`"),
    };
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    match (outcome, note) {
        ("approved", Some(n)) => format!("The Board approved {what}. Note: {n}. Run it now (it's allowed once), then carry on."),
        ("approved", None) => format!("The Board approved {what}. Run it now (it's allowed once), then carry on."),
        ("declined", Some(n)) => format!("The Board declined {what}: {n}. Don't run it; find another way or explain why it's needed."),
        ("declined", None) => format!("The Board declined {what}. Don't run it; find another way or explain why it's needed."),
        (_, _) => format!("Your request to use {what} was withdrawn without a decision. Ask again only if you still need it."),
    }
}

impl OrgStore {
    /// Park `task_id` on `approval_id`: remember the ask, move the task to
    /// `blocked` and say so on its thread. The run that asked must end next
    /// (the engine stops it), which frees the agent for other work.
    #[allow(clippy::too_many_arguments)]
    pub fn park_on_approval(
        &self,
        agent_id: &Id,
        task_id: &Id,
        approval_id: &Id,
        run_id: &Id,
        tool: &str,
        input: &Value,
        reason: &str,
    ) -> Result<Task> {
        self.write(|tx, now| {
            let task = load_task(tx, task_id)?;
            tx.execute(
                "INSERT OR IGNORE INTO approval_waits (approval_id, org_id, task_id, agent_id, run_id, tool, input, parked_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![approval_id, task.org_id, task_id, agent_id, run_id, tool, input.to_string(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            let me = Actor::Agent(agent_id.clone());
            if task.status == TaskStatus::InProgress {
                transition_in_tx(tx, now, &me, task_id, TaskStatus::Blocked, None)?;
            }
            add_comment_in_tx(
                tx,
                now,
                &Actor::System,
                task_id,
                &format!("Waiting for the Board: {reason}. The agent is free for other work meanwhile and picks this up again once the Board decides."),
                Some(run_id),
            )?;
            ledger::record(
                tx,
                now,
                Entry::new(&task.org_id, &me, "task.parked_on_approval", "task", task_id)
                    .agent(agent_id)
                    .details(json!({ "approvalId": approval_id, "tool": tool })),
            )?;
            load_task(tx, task_id)
        })
    }

    /// The Board decided (or withdrew) `approval_id`: if a task is parked on
    /// it, write the verdict on the task and send it back to `in_progress`
    /// unless another ask still holds it. `None` when nothing was parked on it
    /// or it is still open. Safe to call more than once.
    pub fn settle_approval_wait(&self, approval_id: &Id) -> Result<Option<SettledWait>> {
        self.write(|tx, now| settle_in_tx(tx, now, approval_id))
    }

    /// Whether the Board approved exactly this call (`tool` with this `input`)
    /// for this agent on this task, through a parked ask not yet used. Using
    /// it marks it spent, so an approval lets one call through, once.
    pub fn take_approved_call(
        &self,
        task_id: &str,
        agent_id: &str,
        tool: &str,
        input: &Value,
    ) -> Result<bool> {
        let input = input.to_string();
        self.write(|tx, now| {
            let hit: Option<String> = tx
                .query_row(
                    "SELECT approval_id FROM approval_waits
                     WHERE task_id = ?1 AND agent_id = ?2 AND tool = ?3 AND input = ?4
                       AND outcome = 'approved' AND used_at IS NULL
                     ORDER BY settled_at LIMIT 1",
                    params![task_id, agent_id, tool, input],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?;
            let Some(id) = hit else { return Ok(false) };
            tx.execute(
                "UPDATE approval_waits SET used_at = ?2 WHERE approval_id = ?1",
                params![id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(true)
        })
    }

    /// Whether a task is parked on `approval_id` (so it must outlive the run that asked).
    pub fn approval_parked(&self, approval_id: &str) -> Result<bool> {
        self.read(|c| {
            c.query_row(
                "SELECT EXISTS (SELECT 1 FROM approval_waits WHERE approval_id = ?1 AND settled_at IS NULL)",
                [approval_id],
                |r| r.get(0),
            )
            .map_err(sql::err)
        })
    }

    /// Whether `task_id` is parked on an ask the Board hasn't decided.
    pub fn parked_on_approval(&self, task_id: &str) -> Result<bool> {
        self.read(|c| {
            c.query_row(
                "SELECT EXISTS (SELECT 1 FROM approval_waits WHERE task_id = ?1 AND settled_at IS NULL)",
                [task_id],
                |r| r.get(0),
            )
            .map_err(sql::err)
        })
    }

    /// Clean up asks nobody can act on any more, and return the companies that
    /// changed: tool asks and recovery items on tasks already done or cancelled
    /// (left by versions before closing did it), tool asks that aren't
    /// parked and whose run is no longer live (Kite closed while the gate was
    /// waiting, so nothing will ever read the answer), and parked tasks whose
    /// ask was settled some other way (withdrawn by the Board).
    pub fn sweep_stale_asks(&self) -> Result<Vec<Id>> {
        self.write(|tx, now| {
            let mut orgs = Vec::new();
            let closed: Vec<String> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT DISTINCT t.id FROM tasks t
                         WHERE t.status IN ('done', 'cancelled')
                           AND (EXISTS (SELECT 1 FROM approvals a WHERE a.task_id = t.id AND a.type = 'tool_call' AND a.status IN ('pending', 'revision_requested'))
                             OR EXISTS (SELECT 1 FROM recovery_actions r WHERE r.task_id = t.id AND r.status <> 'resolved'))",
                    )
                    .map_err(sql::err)?;
                let rows = stmt.query_map([], |r| r.get(0)).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            for task_id in closed {
                let task = load_task(tx, &task_id)?;
                close_for_task(tx, now, &Actor::System, &task)?;
                orgs.push(task.org_id);
            }
            let orphans: Vec<(String, String)> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT a.id, a.org_id FROM approvals a
                         WHERE a.type = 'tool_call' AND a.status IN ('pending', 'revision_requested')
                           AND NOT EXISTS (SELECT 1 FROM approval_waits w WHERE w.approval_id = a.id)
                           AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.id = json_extract(a.payload, '$.runId') AND r.status IN ('queued', 'running'))",
                    )
                    .map_err(sql::err)?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            for (id, org_id) in orphans {
                withdraw_in_tx(tx, now, &Actor::System, &id, &org_id, "The run that asked ended before the Board answered")?;
                orgs.push(org_id);
            }
            let decided: Vec<(String, String)> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT w.approval_id, w.org_id FROM approval_waits w JOIN approvals a ON a.id = w.approval_id
                         WHERE w.settled_at IS NULL AND a.status IN ('approved', 'rejected', 'cancelled')",
                    )
                    .map_err(sql::err)?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            for (id, org_id) in decided {
                settle_in_tx(tx, now, &id)?;
                orgs.push(org_id);
            }
            orgs.sort();
            orgs.dedup();
            Ok(orgs)
        })
    }
}

/// Withdraw one open approval (`cancelled`, with `reason`) inside a transaction.
fn withdraw_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    approval_id: &str,
    org_id: &str,
    reason: &str,
) -> Result<()> {
    tx.execute(
        "UPDATE approvals SET status = 'cancelled', decision_note = ?2, decided_at = ?3, updated_at = ?3
         WHERE id = ?1 AND status IN ('pending', 'revision_requested')",
        params![approval_id, reason, sql::ts(now)],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(org_id, actor, "approval.cancelled", "approval", approval_id)
            .details(json!({ "reason": reason })),
    )?;
    Ok(())
}

/// [`OrgStore::settle_approval_wait`] inside a transaction.
fn settle_in_tx(tx: &Transaction<'_>, now: Timestamp, approval_id: &str) -> Result<Option<SettledWait>> {
    let wait: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT w.task_id, w.tool, w.input, a.status FROM approval_waits w JOIN approvals a ON a.id = w.approval_id
             WHERE w.approval_id = ?1 AND w.settled_at IS NULL",
            [approval_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(sql::err)?;
    let Some((task_id, tool, input, status)) = wait else { return Ok(None) };
    let outcome = match ApprovalStatus::parse(&status) {
        Some(ApprovalStatus::Approved) => "approved",
        Some(ApprovalStatus::Rejected) => "declined",
        Some(ApprovalStatus::Cancelled) => "withdrawn",
        _ => return Ok(None),
    };
    tx.execute(
        "UPDATE approval_waits SET settled_at = ?2, outcome = ?3 WHERE approval_id = ?1",
        params![approval_id, sql::ts(now), outcome],
    )
    .map_err(sql::err)?;
    let note: Option<String> = tx
        .query_row("SELECT decision_note FROM approvals WHERE id = ?1", [approval_id], |r| r.get(0))
        .map_err(sql::err)?;
    let input: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let task = load_task(tx, &task_id)?;
    if task.status.is_terminal() {
        return Ok(Some(SettledWait { task, outcome }));
    }
    add_comment_in_tx(tx, now, &Actor::System, &task_id, &verdict(outcome, &tool, &input, note.as_deref()), None)?;
    let still_waiting: bool = tx
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM approval_waits WHERE task_id = ?1 AND settled_at IS NULL)",
            [&task_id],
            |r| r.get(0),
        )
        .map_err(sql::err)?;
    let task = if task.status == TaskStatus::Blocked && !still_waiting {
        transition_in_tx(tx, now, &Actor::System, &task_id, TaskStatus::InProgress, None)?
    } else {
        load_task(tx, &task_id)?
    };
    Ok(Some(SettledWait { task, outcome }))
}

/// A task closed (done or cancelled): withdraw its open tool asks (and settle
/// any parked on them) and close its open recovery items, so neither stays in
/// the Inbox for work that's over.
pub(crate) fn close_for_task(tx: &Transaction<'_>, now: Timestamp, actor: &Actor, task: &Task) -> Result<()> {
    let open: Vec<String> = {
        let mut stmt = tx
            .prepare("SELECT id FROM approvals WHERE task_id = ?1 AND type = 'tool_call' AND status IN ('pending', 'revision_requested')")
            .map_err(sql::err)?;
        let rows = stmt.query_map([&task.id], |r| r.get(0)).map_err(sql::err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
    };
    for id in open {
        withdraw_in_tx(tx, now, actor, &id, &task.org_id, TASK_CLOSED)?;
    }
    tx.execute(
        "UPDATE approval_waits SET settled_at = ?2, outcome = 'withdrawn' WHERE task_id = ?1 AND settled_at IS NULL",
        params![task.id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    tx.execute(
        "UPDATE recovery_actions SET status = 'resolved', resolution = ?2, next_attempt_at = NULL, updated_at = ?3
         WHERE task_id = ?1 AND status <> 'resolved'",
        params![task.id, TASK_CLOSED, sql::ts(now)],
    )
    .map_err(sql::err)?;
    Ok(())
}
