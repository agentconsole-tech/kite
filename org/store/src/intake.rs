//! Intake: work the Board drops in the queue with no owner.
//!
//! A task with no assignee is **queued**. [`OrgStore::intake_queue`] reads the
//! queue, [`OrgStore::claim_intake`] gives one to the company's router with a
//! guarded update (two ticks can't claim the same task), and
//! [`OrgStore::route_task`] hands it from the router to its real owner even
//! while the router's run still holds the checkout. Every step writes the
//! Ledger in the same transaction, so "who picked this up and why" is never a
//! guess.
//!
//! [`OrgStore::mark_triaged`] closes the claim. A triage run that fails leaves
//! the claim open, and the router is simply given the task again.
//!
//! [`OrgStore::agent_note`] / [`OrgStore::set_agent_note`] are the running
//! notes each agent keeps for itself: one row per (company, agent), replaced
//! rather than appended so it can't grow without bound.
//! [`OrgStore::agent_note_entry`] adds when and by whom (the agent's Memory tab).

use org_core::{Actor, Id, OrgError, Result, Task, Timestamp};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{add_comment_in_tx, load_task, row_to_task};
use crate::work::check_agent_in_org;
use crate::OrgStore;

/// One queued task, as the queue screen sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedTask {
    pub task: Task,
    /// When it entered the queue (the claim's stamp, else its creation).
    pub queued_at: Timestamp,
    /// The router that picked it up, when one has.
    pub claimed_by: Option<Id>,
}

/// The intake record for one task.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntakeClaim {
    pub task_id: Id,
    pub org_id: Id,
    pub queued_at: Timestamp,
    pub claimed_at: Option<Timestamp>,
    pub router_agent_id: Option<Id>,
    pub triaged_at: Option<Timestamp>,
}

fn row_to_claim(r: &rusqlite::Row<'_>) -> rusqlite::Result<IntakeClaim> {
    Ok(IntakeClaim {
        task_id: r.get("task_id")?,
        org_id: r.get("org_id")?,
        queued_at: sql::get_ts(r, "queued_at")?,
        claimed_at: sql::get_ts_opt(r, "claimed_at")?,
        router_agent_id: r.get("router_agent_id")?,
        triaged_at: sql::get_ts_opt(r, "triaged_at")?,
    })
}

impl OrgStore {
    /// Companies with at least one task waiting to be routed. One query, so
    /// the orchestrator doesn't walk every company each pass.
    pub fn intake_orgs(&self) -> Result<Vec<Id>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT DISTINCT t.org_id FROM tasks t
                     JOIN orgs o ON o.id = t.org_id
                     LEFT JOIN projects p ON p.id = t.project_id
                     WHERE t.assignee_agent_id IS NULL AND t.assignee_user_id IS NULL
                       AND t.status IN ('backlog', 'todo')
                       AND o.archived_at IS NULL AND o.paused_at IS NULL
                       AND (p.id IS NULL OR (p.archived_at IS NULL AND p.paused_at IS NULL))
                     ORDER BY t.org_id",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([], |r| r.get(0)).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// The oldest, most urgent queued tasks in one company. Blocked trees and
    /// tasks waiting on a recovery for the Board are left for them to clear.
    pub fn intake_queue(&self, org_id: &str, limit: usize) -> Result<Vec<QueuedTask>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT t.*, COALESCE(i.queued_at, t.created_at) AS intake_queued_at, i.router_agent_id AS intake_router
                     FROM tasks t
                     JOIN orgs o ON o.id = t.org_id
                     LEFT JOIN projects p ON p.id = t.project_id
                     LEFT JOIN task_intake i ON i.task_id = t.id
                     WHERE t.org_id = ?1
                       AND t.assignee_agent_id IS NULL AND t.assignee_user_id IS NULL
                       AND t.status IN ('backlog', 'todo')
                       AND o.archived_at IS NULL AND o.paused_at IS NULL
                       AND (p.id IS NULL OR (p.archived_at IS NULL AND p.paused_at IS NULL))
                       AND NOT EXISTS (
                           SELECT 1 FROM task_blockers b JOIN tasks bt ON bt.id = b.blocked_by
                           WHERE b.task_id = t.id AND bt.status NOT IN ('done', 'cancelled'))
                       AND t.id NOT IN (
                           WITH RECURSIVE held(id) AS (
                               SELECT root_task_id FROM task_holds WHERE released_at IS NULL
                               UNION SELECT ch.id FROM tasks ch JOIN held ON ch.parent_id = held.id)
                           SELECT id FROM held)
                       AND NOT EXISTS (
                           SELECT 1 FROM recovery_actions ra
                           WHERE ra.task_id = t.id AND ra.status = 'needs_board')
                     ORDER BY CASE t.priority WHEN 'critical' THEN 0 WHEN 'high' THEN 1 WHEN 'medium' THEN 2 ELSE 3 END,
                              COALESCE(i.queued_at, t.created_at), t.number
                     LIMIT ?2",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(params![org_id, limit as i64], |r| {
                    Ok(QueuedTask {
                        task: row_to_task(r)?,
                        queued_at: sql::get_ts(r, "intake_queued_at")?,
                        claimed_by: r.get("intake_router")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Give one queued task to `router`. The guarded update means only one
    /// caller wins, even with two orchestrators; the loser gets `None`.
    pub fn claim_intake(
        &self,
        actor: &Actor,
        task_id: &Id,
        router_agent_id: &Id,
    ) -> Result<Option<Task>> {
        self.write(|tx, now| {
            let task = load_task(tx, task_id)?;
            check_agent_in_org(tx, &task.org_id, Some(router_agent_id))?;
            let rows = tx
                .execute(
                    "UPDATE tasks SET assignee_agent_id = ?2, status = 'todo', updated_at = ?3
                     WHERE id = ?1 AND assignee_agent_id IS NULL AND assignee_user_id IS NULL
                       AND status IN ('backlog', 'todo')",
                    params![task_id, router_agent_id, sql::ts(now)],
                )
                .map_err(sql::err)?;
            if rows == 0 {
                return Ok(None);
            }
            tx.execute(
                "INSERT INTO task_intake (task_id, org_id, queued_at, claimed_at, router_agent_id)
                 VALUES (?1, ?2, ?3, ?3, ?4)
                 ON CONFLICT (task_id) DO UPDATE SET
                     claimed_at = excluded.claimed_at,
                     router_agent_id = excluded.router_agent_id,
                     triaged_at = NULL",
                params![task_id, task.org_id, sql::ts(now), router_agent_id],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&task.org_id, actor, "task.routed", "task", task_id)
                    .agent(router_agent_id)
                    .details(json!({ "to": router_agent_id, "stage": "claimed_for_triage" })),
            )?;
            load_task(tx, task_id).map(Some)
        })
    }

    /// The intake record for one task, if it ever entered the queue.
    pub fn intake_claim(&self, task_id: &str) -> Result<Option<IntakeClaim>> {
        self.read(|c| {
            c.query_row("SELECT * FROM task_intake WHERE task_id = ?1", [task_id], row_to_claim)
                .optional()
                .map_err(sql::err)
        })
    }

    /// Is this run the router's triage run for this task (claimed, not done)?
    pub fn triage_pending(&self, task_id: &str, agent_id: &str) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS (SELECT 1 FROM task_intake
                                 WHERE task_id = ?1 AND router_agent_id = ?2 AND triaged_at IS NULL)",
                params![task_id, agent_id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(sql::err)?)
        })
    }

    /// Close the triage claim once the router's run finished, whatever it
    /// decided. Idempotent.
    pub fn mark_triaged(&self, actor: &Actor, task_id: &Id) -> Result<()> {
        self.write(|tx, now| {
            let task = load_task(tx, task_id)?;
            let router: Option<String> = tx
                .query_row(
                    "SELECT router_agent_id FROM task_intake WHERE task_id = ?1",
                    [task_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?
                .flatten();
            let rows = tx
                .execute(
                    "UPDATE task_intake SET triaged_at = ?2
                     WHERE task_id = ?1 AND triaged_at IS NULL",
                    params![task_id, sql::ts(now)],
                )
                .map_err(sql::err)?;
            if rows > 0 {
                ledger::record(
                    tx,
                    now,
                    Entry::new(&task.org_id, actor, "task.triaged", "task", task_id)
                        .agent_opt(router.as_deref()),
                )?;
            }
            Ok(())
        })
    }

    /// Hand a task from its router to its real owner. Runs while the router's
    /// run still holds the checkout, so it clears the checkout and puts the
    /// task back in `todo` for the owner's next run. The router may only route
    /// work it holds; the Board and Kite may route anything open.
    ///
    /// `note` is the reasoning, posted on the task before the hand-over.
    pub fn route_task(
        &self,
        actor: &Actor,
        task_id: &Id,
        to_agent: &Id,
        note: Option<&str>,
    ) -> Result<Task> {
        self.write(|tx, now| {
            let task = load_task(tx, task_id)?;
            if task.status.is_terminal() {
                return Err(OrgError::conflict(
                    format!("{} is already {}", task.identifier, task.status),
                    None,
                ));
            }
            let holds_it = task.assignee_agent_id.as_deref() == Some(actor.id_str());
            if !holds_it && !actor.is_human() && !matches!(actor, Actor::System) {
                return Err(OrgError::forbidden(format!(
                    "You can only route work you hold; {} belongs to someone else",
                    task.identifier
                )));
            }
            // A live run holds the checkout. Hand-over is only safe when the
            // caller is that run's agent (the router); anyone else must wait
            // for the release, exactly like the ordinary reassign path.
            if task.checkout_run_id.is_some() && !holds_it {
                return Err(OrgError::conflict(
                    format!(
                        "{} is checked out by a run; release it before reassigning",
                        task.identifier
                    ),
                    task.assignee_agent_id.clone(),
                ));
            }
            check_agent_in_org(tx, &task.org_id, Some(to_agent))?;
            if let Some(note) = note.filter(|n| !n.trim().is_empty()) {
                add_comment_in_tx(tx, now, actor, task_id, note, None)?;
            }
            if task.assignee_agent_id.as_deref() == Some(to_agent.as_str()) {
                // Keeping it (a router doing small work itself): never drop the
                // run's own checkout. Only move it out of the backlog so the
                // next pass can start it.
                tx.execute(
                    "UPDATE tasks SET status = CASE WHEN status = 'backlog' THEN 'todo' ELSE status END,
                         updated_at = ?2
                     WHERE id = ?1 AND status NOT IN ('done', 'cancelled')",
                    params![task_id, sql::ts(now)],
                )
                .map_err(sql::err)?;
                ledger::record(
                    tx,
                    now,
                    Entry::new(&task.org_id, actor, "task.routed", "task", task_id)
                        .agent(to_agent)
                        .details(json!({ "to": to_agent, "kept": true })),
                )?;
                return load_task(tx, task_id);
            }
            tx.execute(
                "UPDATE tasks SET assignee_agent_id = ?2, assignee_user_id = NULL, status = 'todo',
                     checkout_run_id = NULL, execution_run_id = NULL, execution_locked_at = NULL,
                     updated_at = ?3
                 WHERE id = ?1 AND status NOT IN ('done', 'cancelled')",
                params![task_id, to_agent, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&task.org_id, actor, "task.routed", "task", task_id)
                    .agent(to_agent)
                    .details(json!({ "to": to_agent, "from": task.assignee_agent_id })),
            )?;
            load_task(tx, task_id)
        })
    }

    /// The agent's running notes for this company, if any.
    pub fn agent_note(&self, org_id: &str, agent_id: &str) -> Result<Option<String>> {
        self.read(|c| read_note(c, org_id, agent_id))
    }

    /// The agent's running notes with when and by whom they were last
    /// written (the Memory tab and its `notes.md` file), if any.
    pub fn agent_note_entry(&self, org_id: &str, agent_id: &str) -> Result<Option<NoteEntry>> {
        self.read(|c| {
            c.query_row(
                "SELECT body, updated_at, updated_by_type, updated_by_id FROM agent_notes WHERE org_id = ?1 AND agent_id = ?2",
                params![org_id, agent_id],
                |r| {
                    Ok(NoteEntry {
                        body: r.get("body")?,
                        updated_at: sql::get_ts(r, "updated_at")?,
                        updated_by: sql::get_actor(r, "updated_by_type", "updated_by_id")?,
                    })
                },
            )
            .optional()
            .map_err(sql::err)
        })
    }

    /// Replace the agent's running notes. The Ledger records that they changed
    /// and how large they are, not their text: notes are scratch context, not
    /// company policy.
    pub fn set_agent_note(
        &self,
        actor: &Actor,
        org_id: &Id,
        agent_id: &Id,
        body: &str,
    ) -> Result<()> {
        let body = org_core::intake::clean_note(body)?;
        self.write(|tx, now| {
            check_agent_in_org(tx, org_id, Some(agent_id))?;
            tx.execute(
                "INSERT INTO agent_notes (org_id, agent_id, body, updated_at, updated_by_type, updated_by_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (org_id, agent_id) DO UPDATE SET
                     body = excluded.body, updated_at = excluded.updated_at,
                     updated_by_type = excluded.updated_by_type, updated_by_id = excluded.updated_by_id",
                params![org_id, agent_id, body, sql::ts(now), actor.type_str(), actor.id_str()],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(org_id, actor, "agent.notes_updated", "agent", agent_id)
                    .agent(agent_id)
                    .details(json!({ "chars": body.chars().count() })),
            )?;
            Ok(())
        })
    }
}

/// An agent's running notes as stored: text, when, and who wrote them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteEntry {
    /// The notes (Markdown), trimmed.
    pub body: String,
    /// When they were last replaced.
    pub updated_at: Timestamp,
    /// Who replaced them (the agent, or the Board).
    pub updated_by: Actor,
}

/// Read the agent's notes.
fn read_note(c: &Connection, org_id: &str, agent_id: &str) -> Result<Option<String>> {
    c.query_row(
        "SELECT body FROM agent_notes WHERE org_id = ?1 AND agent_id = ?2",
        params![org_id, agent_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(sql::err)
}
