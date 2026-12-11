//! Queued follow-ups (issue queued comments; features
//! `steering/{queue, edit-order-discard, steer, interrupt}`). Rules are
//! `org_core::steering`; this module keeps the queue:
//!
//! - **Queue**: a Board message for a task with a live run waits here, in
//!   order (`position`), instead of becoming a comment the next prompt would
//!   skip (the follow-up prompt only shows comments after the agent's last
//!   one, and the agent's end-of-turn summary lands after the Board's note).
//! - **Edit / reorder / discard**: queued messages only, guarded by
//!   `revision` and by `status = 'queued'` in the UPDATE.
//! - **Delivery**, at least once, like answers: the engine claims the queue
//!   for the run it starts, puts it in the prompt, and confirms after the
//!   prompt is sent (each message then becomes a Board comment, in order, in
//!   the same transaction) or releases it. A steered message is confirmed
//!   against the live run. Claims a closed app left go back to the queue, so
//!   if Kite closes between sending a prompt and confirming it, the next run
//!   gets the same message again (never none). Agents can see a repeat; a
//!   message is never lost.
//! - Closing the task drops what's still waiting.

use org_core::steering::{self, QueuedStatus, WaitFacts};
use org_core::{Actor, AgentStatus, Id, OrgError, Result, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::Serialize;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{add_comment_in_tx, load_task};
use crate::OrgStore;

/// A Board follow-up waiting for, or delivered to, a run.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedMessage {
    pub id: Id,
    pub org_id: Id,
    pub task_id: Id,
    pub author: Actor,
    pub body: String,
    pub position: i64,
    pub status: QueuedStatus,
    /// Bumped on every edit; pass it back to edit or discard.
    pub revision: i64,
    pub run_id: Option<Id>,
    /// `prompt` or `steered`, once sent.
    pub delivery: Option<String>,
    pub comment_id: Option<Id>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub dispatched_at: Option<Timestamp>,
}

/// The task's queue as the composer shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskQueue {
    /// Waiting messages, in delivery order.
    pub messages: Vec<QueuedMessage>,
    /// Why they haven't gone out.
    pub wait_reason: String,
    /// The task's queued or running run, if any.
    pub live_run_id: Option<Id>,
    /// Can a message go into the live run now? Set by the engine (it depends
    /// on the agent's CLI); `steer_unavailable` says why not.
    pub can_steer: bool,
    pub steer_unavailable: Option<String>,
    /// A live run can be interrupted to deliver the queue now.
    pub can_interrupt: bool,
    /// The composer's stop/pause control: gates with their resume action,
    /// and Interrupt / Pause task / Pause agent when they apply.
    pub control: steering::TaskControl,
}

fn row_to_message(r: &Row<'_>) -> rusqlite::Result<QueuedMessage> {
    Ok(QueuedMessage {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        author: sql::get_actor(r, "author_type", "author_id")?,
        body: r.get("body")?,
        position: r.get("position")?,
        status: sql::get_enum(r, "status", QueuedStatus::parse)?,
        revision: r.get("revision")?,
        run_id: r.get("run_id")?,
        delivery: r.get("delivery")?,
        comment_id: r.get("comment_id")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
        dispatched_at: sql::get_ts_opt(r, "dispatched_at")?,
    })
}

fn load(conn: &Connection, id: &str) -> Result<QueuedMessage> {
    conn.query_row(
        "SELECT * FROM queued_messages WHERE id = ?1",
        [id],
        row_to_message,
    )
    .optional()
    .map_err(sql::err)?
    .ok_or_else(|| OrgError::not_found("Queued message"))
}

fn waiting(conn: &Connection, task_id: &str) -> Result<Vec<QueuedMessage>> {
    let mut stmt = conn
        .prepare("SELECT * FROM queued_messages WHERE task_id = ?1 AND status IN ('queued', 'claimed') ORDER BY position, created_at")
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([task_id], row_to_message)
        .map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

fn by_run(conn: &Connection, run_id: &str) -> Result<Vec<QueuedMessage>> {
    let mut stmt = conn
        .prepare("SELECT * FROM queued_messages WHERE run_id = ?1 AND status = 'claimed' ORDER BY position, created_at")
        .map_err(sql::err)?;
    let rows = stmt.query_map([run_id], row_to_message).map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

fn board_only(actor: &Actor) -> Result<()> {
    if !actor.is_human() {
        return Err(OrgError::forbidden(
            "Only the Board manages queued messages",
        ));
    }
    Ok(())
}

/// Mark sent and record it as the author's comment, in order. Returns the comment id.
fn dispatch_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    m: &QueuedMessage,
    run_id: &str,
    delivery: &str,
    from: &[&str],
) -> Result<bool> {
    let in_list = sql::placeholders(from.len(), 5);
    let text = format!(
        "UPDATE queued_messages SET status = 'dispatched', run_id = ?2, delivery = ?3, dispatched_at = ?4, updated_at = ?4
         WHERE id = ?1 AND status IN ({in_list})"
    );
    let mut args: Vec<&dyn rusqlite::ToSql> = vec![&m.id, &run_id, &delivery];
    let ts = sql::ts(now);
    args.push(&ts);
    for s in from {
        args.push(s);
    }
    if tx.execute(&text, args.as_slice()).map_err(sql::err)? == 0 {
        return Ok(false);
    }
    let comment = add_comment_in_tx(tx, now, &m.author, &m.task_id, &m.body, None)?;
    tx.execute(
        "UPDATE queued_messages SET comment_id = ?2 WHERE id = ?1",
        params![m.id, comment.id],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(
            &m.org_id,
            &Actor::System,
            "message.delivered",
            "task",
            &m.task_id,
        )
        .run(run_id)
        .details(json!({ "messageId": m.id, "delivery": delivery })),
    )?;
    Ok(true)
}

/// The task closed: anything still waiting is dropped.
pub(crate) fn drop_for_task(tx: &Transaction<'_>, now: Timestamp, task_id: &str) -> Result<()> {
    tx.execute(
        "UPDATE queued_messages SET status = 'dropped', updated_at = ?2 WHERE task_id = ?1 AND status IN ('queued', 'claimed')",
        params![task_id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    Ok(())
}

/// Claims left by a closed app go back to the queue (their prompt may not have been sent).
pub(crate) fn release_stale_claims(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "UPDATE queued_messages SET status = 'queued', run_id = NULL WHERE status = 'claimed'",
        [],
    )
    .map_err(sql::err)?;
    Ok(())
}

impl OrgStore {
    /// Save a follow-up behind the live run.
    pub fn queue_message(&self, actor: &Actor, task_id: &Id, body: &str) -> Result<QueuedMessage> {
        board_only(actor)?;
        let body = steering::check_body(body)?;
        self.write(|tx, now| {
            let t = load_task(tx, task_id)?;
            if t.status.is_terminal() {
                return Err(OrgError::invalid(format!("{} is {}; it can't take new messages", t.identifier, t.status)));
            }
            let position: i64 = tx
                .query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM queued_messages WHERE task_id = ?1", [task_id], |r| r.get(0))
                .map_err(sql::err)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO queued_messages (id, org_id, task_id, author_type, author_id, body, position, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                params![id, t.org_id, task_id, actor.type_str(), actor.id_str(), body, position, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&t.org_id, actor, "message.queued", "task", task_id).details(json!({ "messageId": id })))?;
            load(tx, &id)
        })
    }

    /// Waiting messages and why they wait (`can_steer` is left false; the engine fills it).
    pub fn task_queue(&self, task_id: &str) -> Result<TaskQueue> {
        self.read(|c| {
            let t = load_task(c, task_id)?;
            let messages = waiting(c, task_id)?;
            let live_run_id: Option<String> = c
                .query_row(
                    "SELECT id FROM runs WHERE task_id = ?1 AND status IN ('queued', 'running') ORDER BY created_at DESC LIMIT 1",
                    [task_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?;
            let loaded = match &t.assignee_agent_id {
                Some(a) => Some(crate::agents::load_agent(c, a)?),
                None => None,
            };
            let budget_paused = loaded.as_ref().is_some_and(|a| a.pause_reason.as_deref() == Some(crate::budgets::BUDGET_PAUSE_REASON));
            let agent: Option<(String, String, AgentStatus)> = loaded.map(|a| (a.id, a.name, a.status));
            let busy_elsewhere = match &agent {
                Some((id, _, _)) => c
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM runs WHERE agent_id = ?1 AND status IN ('queued', 'running') AND (task_id IS NULL OR task_id <> ?2))",
                        params![id, task_id],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(sql::err)?,
                None => false,
            };
            let open_blockers: i64 = c
                .query_row(
                    "SELECT COUNT(*) FROM task_blockers b JOIN tasks bt ON bt.id = b.blocked_by WHERE b.task_id = ?1 AND bt.status NOT IN ('done', 'cancelled')",
                    [task_id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            let recovery: Option<String> = c
                .query_row("SELECT status FROM recovery_actions WHERE task_id = ?1 AND status <> 'resolved'", [task_id], |r| r.get(0))
                .optional()
                .map_err(sql::err)?;
            let org = crate::orgs::load_org(c, &t.org_id)?;
            let org_paused = org.paused_at.is_some();
            let hold = crate::holds::hold_covering(c, task_id)?;
            let control = steering::task_control(steering::ControlFacts {
                task_id,
                task_status: t.status,
                agent: agent.as_ref().map(|(id, n, s)| (id.as_str(), n.as_str(), *s)),
                budget_paused,
                run_live: live_run_id.is_some(),
                hold: hold.as_ref().map(|h| steering::HoldFacts { root_task_id: &h.root_task_id, root_identifier: &h.root_identifier, on_this_task: h.root_task_id == task_id }),
                archived: org.archived_at.is_some(),
            });
            let wait_reason = steering::wait_reason(WaitFacts {
                task_status: t.status,
                agent: agent.as_ref().map(|(_, n, s)| (n.as_str(), *s)),
                run_live: live_run_id.is_some(),
                agent_busy_elsewhere: busy_elsewhere,
                open_blockers: open_blockers as usize,
                recovery: recovery.as_deref(),
                org_paused,
            });
            Ok(TaskQueue {
                messages,
                wait_reason,
                can_interrupt: live_run_id.is_some(),
                live_run_id,
                can_steer: false,
                steer_unavailable: None,
                control,
            })
        })
    }

    /// One queued message, whatever its status.
    pub fn queued_message(&self, id: &str) -> Result<QueuedMessage> {
        self.read(|c| load(c, id))
    }

    /// Edit a queued message; `expected_revision` guards against a stale edit.
    pub fn edit_message(
        &self,
        actor: &Actor,
        id: &Id,
        body: &str,
        expected_revision: Option<i64>,
    ) -> Result<QueuedMessage> {
        board_only(actor)?;
        let body = steering::check_body(body)?;
        self.write(|tx, now| {
            let m = load(tx, id)?;
            steering::check_editable(m.status, m.revision, expected_revision)?;
            let rows = tx
                .execute(
                    "UPDATE queued_messages SET body = ?3, revision = revision + 1, updated_at = ?4 WHERE id = ?1 AND revision = ?2 AND status = 'queued'",
                    params![id, m.revision, body, sql::ts(now)],
                )
                .map_err(sql::err)?;
            if rows == 0 {
                return Err(OrgError::conflict("This message changed or went out meanwhile; reload", None));
            }
            ledger::record(tx, now, Entry::new(&m.org_id, actor, "message.edited", "task", &m.task_id).details(json!({ "messageId": id })))?;
            load(tx, id)
        })
    }

    /// Discard a queued message; `expected_revision` guards against a stale view.
    pub fn discard_message(
        &self,
        actor: &Actor,
        id: &Id,
        expected_revision: Option<i64>,
    ) -> Result<QueuedMessage> {
        board_only(actor)?;
        self.write(|tx, now| {
            let m = load(tx, id)?;
            steering::check_editable(m.status, m.revision, expected_revision)?;
            let rows = tx
                .execute(
                    "UPDATE queued_messages SET status = 'discarded', updated_at = ?3 WHERE id = ?1 AND revision = ?2 AND status = 'queued'",
                    params![id, m.revision, sql::ts(now)],
                )
                .map_err(sql::err)?;
            if rows == 0 {
                return Err(OrgError::conflict("This message changed or went out meanwhile; reload", None));
            }
            ledger::record(tx, now, Entry::new(&m.org_id, actor, "message.discarded", "task", &m.task_id).details(json!({ "messageId": id })))?;
            load(tx, id)
        })
    }

    /// New order for the task's queued messages. `ids` must be exactly the
    /// messages still queued, so a stale list (one went out meanwhile) is refused.
    pub fn reorder_messages(
        &self,
        actor: &Actor,
        task_id: &Id,
        ids: &[Id],
    ) -> Result<Vec<QueuedMessage>> {
        board_only(actor)?;
        self.write(|tx, now| {
            let t = load_task(tx, task_id)?;
            let queued: Vec<QueuedMessage> = waiting(tx, task_id)?.into_iter().filter(|m| m.status == QueuedStatus::Queued).collect();
            let mut want: Vec<&str> = ids.iter().map(String::as_str).collect();
            let mut have: Vec<&str> = queued.iter().map(|m| m.id.as_str()).collect();
            want.sort_unstable();
            have.sort_unstable();
            if want != have {
                return Err(OrgError::conflict("The queue changed (a message went out or was edited); reload and try again", None));
            }
            // Keep claimed ones (already on their way) in front.
            let base: i64 = tx
                .query_row("SELECT COALESCE(MAX(position), 0) FROM queued_messages WHERE task_id = ?1", [task_id], |r| r.get(0))
                .map_err(sql::err)?;
            for (n, id) in ids.iter().enumerate() {
                tx.execute(
                    "UPDATE queued_messages SET position = ?2, updated_at = ?3 WHERE id = ?1 AND status = 'queued'",
                    params![id, base + 1 + n as i64, sql::ts(now)],
                )
                .map_err(sql::err)?;
            }
            ledger::record(tx, now, Entry::new(&t.org_id, actor, "message.reordered", "task", task_id).details(json!({ "order": ids })))?;
            waiting(tx, task_id)
        })
    }

    /// Hand the task's queued messages to `run_id` (about to start).
    pub fn claim_messages(&self, task_id: &str, run_id: &str) -> Result<Vec<QueuedMessage>> {
        self.write(|tx, now| {
            tx.execute(
                "UPDATE queued_messages SET status = 'claimed', run_id = ?2, updated_at = ?3 WHERE task_id = ?1 AND status = 'queued'",
                params![task_id, run_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            by_run(tx, run_id)
        })
    }

    /// The run's prompt went out: its messages are delivered and join the thread.
    pub fn confirm_messages(&self, run_id: &str) -> Result<usize> {
        self.write(|tx, now| {
            let mut n = 0;
            for m in by_run(tx, run_id)? {
                if dispatch_in_tx(tx, now, &m, run_id, "prompt", &["claimed"])? {
                    n += 1;
                }
            }
            Ok(n)
        })
    }

    /// The run couldn't start: its messages go back to the queue.
    pub fn release_messages(&self, run_id: &str) -> Result<()> {
        self.write(|tx, _| {
            tx.execute("UPDATE queued_messages SET status = 'queued', run_id = NULL WHERE run_id = ?1 AND status = 'claimed'", [run_id])
                .map_err(sql::err)?;
            Ok(())
        })
    }

    /// The live run accepted the message mid-turn.
    pub fn mark_steered(&self, id: &Id, run_id: &str) -> Result<QueuedMessage> {
        self.write(|tx, now| {
            let m = load(tx, id)?;
            if !dispatch_in_tx(tx, now, &m, run_id, "steered", &["queued"])? {
                return Err(OrgError::conflict(
                    "This message went out or changed meanwhile",
                    None,
                ));
            }
            load(tx, id)
        })
    }

    /// Thread comments that were queued messages already delivered to a run
    /// (later prompts leave them out of "latest discussion").
    pub fn delivered_message_comments(
        &self,
        task_id: &str,
    ) -> Result<std::collections::HashSet<Id>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT comment_id FROM queued_messages WHERE task_id = ?1 AND status = 'dispatched' AND comment_id IS NOT NULL")
                .map_err(sql::err)?;
            let rows = stmt.query_map([task_id], |r| r.get::<_, String>(0)).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Is the message still queued (steer pre-check, so the CLI isn't sent a stale one)?
    pub fn check_queued(&self, id: &Id, expected_revision: Option<i64>) -> Result<QueuedMessage> {
        let m = self.queued_message(id)?;
        steering::check_editable(m.status, m.revision, expected_revision)?;
        let t = self.task(&m.task_id)?;
        if t.status == TaskStatus::Done || t.status == TaskStatus::Cancelled {
            return Err(OrgError::invalid("The task is closed"));
        }
        Ok(m)
    }
}
