//! Task tree holds (store v26 `task_holds`).
//! A hold on a task pauses it and its whole subtree, including subtasks
//! created later, because "held" is computed by walking parents at read time
//! ([`HELD_TASKS`](crate::holds::HELD_TASKS)). `ready_work` skips held tasks; the engine
//! (`org_engine::tree_control`) stops runs in flight and wraps these calls.
//! Rules for the preview live in `org_core::tree_control`.
//!
//! Tree cancels (v27 `task_tree_cancels`, `task_tree_cancel_members`):
//! [`OrgStore::cancel_tree`] cancels every unfinished task below a root through
//! the normal status machine and keeps each one's previous status and the
//! version the cancel left; [`OrgStore::restore_tree`] puts those back with a
//! guarded UPDATE that matches that version, so a task anyone touched since
//! is left alone. Cancelled is final for the status machine, so restore is the
//! one path out of it.

use org_core::{Actor, Id, OrgError, Result, Task, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{load_task, row_to_task, transition_in_tx};
use crate::OrgStore;

/// Ids of every held task in org `?1`: the roots of active holds and all
/// their descendants. Usable as a subquery (`t.id IN (...)`).
pub const HELD_TASKS: &str = "WITH RECURSIVE held(id) AS (
        SELECT root_task_id FROM task_holds WHERE org_id = ?1 AND released_at IS NULL
        UNION SELECT c.id FROM tasks c JOIN held ON c.parent_id = held.id)
     SELECT id FROM held";

/// The active hold covering a task.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskHold {
    pub hold_id: Id,
    /// The task the pause was put on (this task or an ancestor).
    pub root_task_id: Id,
    pub root_identifier: String,
    pub created_by: Actor,
    pub created_at: Timestamp,
}

/// The active hold on `task_id` itself or its nearest held ancestor.
pub(crate) fn hold_covering(c: &Connection, task_id: &str) -> Result<Option<TaskHold>> {
    c.query_row(
        "WITH RECURSIVE up(id, depth) AS (
             SELECT ?1, 0
             UNION SELECT t.parent_id, up.depth + 1 FROM tasks t JOIN up ON t.id = up.id WHERE t.parent_id IS NOT NULL)
         SELECT h.id, h.root_task_id, r.identifier, h.created_by_type, h.created_by_id, h.created_at
         FROM up JOIN task_holds h ON h.root_task_id = up.id AND h.released_at IS NULL
         JOIN tasks r ON r.id = h.root_task_id
         ORDER BY up.depth LIMIT 1",
        [task_id],
        |r| {
            Ok(TaskHold {
                hold_id: r.get(0)?,
                root_task_id: r.get(1)?,
                root_identifier: r.get(2)?,
                created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
                created_at: sql::get_ts(r, "created_at")?,
            })
        },
    )
    .optional()
    .map_err(sql::err)
}

impl OrgStore {
    /// The hold pausing `task_id`, if any (its own or an ancestor's).
    pub fn task_hold(&self, task_id: &Id) -> Result<Option<TaskHold>> {
        self.read(|c| hold_covering(c, task_id))
    }

    /// Ids of every held task in `org_id`.
    pub fn held_task_ids(&self, org_id: &Id) -> Result<std::collections::HashSet<Id>> {
        self.read(|c| {
            let mut stmt = c.prepare(HELD_TASKS).map_err(sql::err)?;
            let ids = stmt
                .query_map([org_id], |r| r.get::<_, String>(0))
                .map_err(sql::err)?;
            ids.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// `root_id` and every task below it, parents before children, with depth (root = 0).
    pub fn subtree(&self, root_id: &Id) -> Result<Vec<(Task, usize)>> {
        self.read(|c| subtree_in(c, root_id))
    }

    /// The latest tree cancel of `root_id` not yet restored: each member's
    /// previous status and whether it changed after the cancel.
    pub fn tree_cancel_snapshot(
        &self,
        root_id: &Id,
    ) -> Result<std::collections::HashMap<Id, (TaskStatus, bool)>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT m.task_id, m.previous_status, (t.status <> 'cancelled' OR t.status_version <> m.cancelled_version) AS changed
                     FROM task_tree_cancel_members m JOIN tasks t ON t.id = m.task_id
                     WHERE m.cancel_id = (SELECT id FROM task_tree_cancels WHERE root_task_id = ?1 AND restored_at IS NULL ORDER BY created_at DESC LIMIT 1)",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([root_id], |r| Ok((r.get::<_, String>(0)?, (sql::get_enum(r, "previous_status", TaskStatus::parse)?, r.get::<_, bool>(2)?))))
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Cancel every unfinished task in `root_id`'s subtree (children first) and
    /// keep a snapshot to restore from. Returns how many were cancelled.
    pub fn cancel_tree(&self, actor: &Actor, root_id: &Id) -> Result<usize> {
        self.write(|tx, now| {
            let root = load_task(tx, root_id)?;
            let open: Vec<Task> = subtree_in(tx, root_id)?.into_iter().map(|(t, _)| t).filter(|t| !t.status.is_terminal()).collect();
            if open.is_empty() {
                return Err(OrgError::invalid(format!("Everything under {} is already finished", root.identifier)));
            }
            let cancel_id = sql::new_id();
            tx.execute(
                "INSERT INTO task_tree_cancels (id, org_id, root_task_id, created_by_type, created_by_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![cancel_id, root.org_id, root_id, actor.type_str(), actor.id_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            for t in open.iter().rev() {
                let after = transition_in_tx(tx, now, actor, &t.id, TaskStatus::Cancelled, None)?;
                tx.execute(
                    "INSERT INTO task_tree_cancel_members (cancel_id, task_id, previous_status, cancelled_version) VALUES (?1, ?2, ?3, ?4)",
                    params![cancel_id, t.id, t.status.as_str(), after.status_version],
                )
                .map_err(sql::err)?;
            }
            ledger::record(tx, now, Entry::new(&root.org_id, actor, "task.tree_cancelled", "task", root_id).details(json!({ "identifier": root.identifier, "tasks": open.len() })))?;
            Ok(open.len())
        })
    }

    /// Restore the latest tree cancel of `root_id`: each member still in the
    /// state the cancel left goes back to its snapshot (in progress → todo).
    /// Returns how many were restored.
    pub fn restore_tree(&self, actor: &Actor, root_id: &Id) -> Result<usize> {
        self.write(|tx, now| {
            let root = load_task(tx, root_id)?;
            let cancel_id: Option<String> = tx
                .query_row("SELECT id FROM task_tree_cancels WHERE root_task_id = ?1 AND restored_at IS NULL ORDER BY created_at DESC LIMIT 1", [root_id], |r| r.get(0))
                .optional()
                .map_err(sql::err)?;
            let cancel_id = cancel_id.ok_or_else(|| OrgError::invalid(format!("{} has no tree cancel to restore", root.identifier)))?;
            let members: Vec<(String, String, i64)> = {
                let mut stmt = tx.prepare("SELECT task_id, previous_status, cancelled_version FROM task_tree_cancel_members WHERE cancel_id = ?1").map_err(sql::err)?;
                let rows = stmt.query_map([&cancel_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            let mut restored = 0;
            for (task_id, previous, version) in members {
                let Some(to) = TaskStatus::parse(&previous).and_then(org_core::tree_control::restored_status) else { continue };
                let rows = tx
                    .execute(
                        "UPDATE tasks SET status = ?2, cancelled_at = NULL, status_version = status_version + 1, updated_at = ?4
                         WHERE id = ?1 AND status = 'cancelled' AND status_version = ?3",
                        params![task_id, to.as_str(), version, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                if rows == 1 {
                    let t = load_task(tx, &task_id)?;
                    ledger::record(
                        tx,
                        now,
                        Entry::new(&t.org_id, actor, "task.status_changed", "task", &task_id).agent_opt(t.assignee_agent_id.as_deref()).details(json!({ "from": "cancelled", "to": to, "restored": true })),
                    )?;
                    restored += 1;
                }
            }
            tx.execute("UPDATE task_tree_cancels SET restored_at = ?2 WHERE id = ?1", params![cancel_id, sql::ts(now)]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&root.org_id, actor, "task.tree_restored", "task", root_id).details(json!({ "identifier": root.identifier, "tasks": restored })))?;
            Ok(restored)
        })
    }
}

impl OrgStore {
    /// Pause `root_id` and its subtree. Refused when it's already held, by its
    /// own hold or an ancestor's (resume that one instead).
    pub fn create_hold(&self, actor: &Actor, root_id: &Id) -> Result<TaskHold> {
        self.write(|tx, now| {
            let root = load_task(tx, root_id)?;
            if let Some(h) = hold_covering(tx, root_id)? {
                return Err(OrgError::conflict(format!("{} is already paused (from {})", root.identifier, h.root_identifier), None));
            }
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO task_holds (id, org_id, root_task_id, created_by_type, created_by_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, root.org_id, root_id, actor.type_str(), actor.id_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&root.org_id, actor, "task.tree_paused", "task", root_id).details(json!({ "identifier": root.identifier })))?;
            hold_covering(tx, root_id)?.ok_or_else(|| OrgError::not_found("Hold"))
        })
    }

    /// Resume `root_id`'s subtree: releases every active hold rooted in it.
    /// Refused when the task is held only by an ancestor's hold, which must be
    /// resumed from that ancestor. Returns how many holds were released.
    pub fn release_holds(&self, actor: &Actor, root_id: &Id) -> Result<usize> {
        self.write(|tx, now| {
            let root = load_task(tx, root_id)?;
            if let Some(h) = hold_covering(tx, root_id)? {
                if h.root_task_id != *root_id {
                    let inside: bool = tx
                        .query_row(
                            "WITH RECURSIVE tree(id) AS (SELECT ?1 UNION SELECT c.id FROM tasks c JOIN tree ON c.parent_id = tree.id)
                             SELECT EXISTS (SELECT 1 FROM tree WHERE id = ?2)",
                            params![root_id, h.root_task_id],
                            |r| r.get(0),
                        )
                        .map_err(sql::err)?;
                    if !inside {
                        return Err(OrgError::invalid(format!("{} is paused from {}; resume it there", root.identifier, h.root_identifier)));
                    }
                }
            }
            let released = tx
                .execute(
                    "UPDATE task_holds SET released_at = ?2, released_by_type = ?3, released_by_id = ?4
                     WHERE released_at IS NULL AND root_task_id IN (
                         WITH RECURSIVE tree(id) AS (SELECT ?1 UNION SELECT c.id FROM tasks c JOIN tree ON c.parent_id = tree.id) SELECT id FROM tree)",
                    params![root_id, sql::ts(now), actor.type_str(), actor.id_str()],
                )
                .map_err(sql::err)?;
            if released > 0 {
                ledger::record(tx, now, Entry::new(&root.org_id, actor, "task.tree_resumed", "task", root_id).details(json!({ "identifier": root.identifier, "holds": released })))?;
            }
            Ok(released)
        })
    }
}

/// [`OrgStore::subtree`] on a connection or transaction.
fn subtree_in(c: &Connection, root_id: &str) -> Result<Vec<(Task, usize)>> {
    load_task(c, root_id)?;
    let mut stmt = c
        .prepare(
            "WITH RECURSIVE tree(id, depth, path) AS (
                 SELECT id, 0, printf('%010d', number) FROM tasks WHERE id = ?1
                 UNION ALL SELECT c.id, tree.depth + 1, tree.path || '/' || printf('%010d', c.number)
                 FROM tasks c JOIN tree ON c.parent_id = tree.id WHERE tree.depth < 50)
             SELECT t.*, tree.depth AS tree_depth FROM tree JOIN tasks t ON t.id = tree.id ORDER BY tree.path",
        )
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([root_id], |r| {
            Ok((row_to_task(r)?, r.get::<_, i64>("tree_depth")? as usize))
        })
        .map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}
