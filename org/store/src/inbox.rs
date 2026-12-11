//! Personal task Inbox storage (store v25: `task_read_states`,
//! `task_inbox_archives`; `issue_read_states`,
//! `issue_inbox_archives`). One query gathers each task's signals for one
//! person; `org_core::inbox` decides Mine, Unread, hidden and the view.
//!
//! Triage never changes a task: archive, snooze and restore are the person's
//! own state. They're deliberate, so each writes a Ledger entry
//! (`inbox.archived`, `inbox.snoozed`, `inbox.restored`). Read marks don't:
//! opening a task marks it read, and a Ledger row per glance would bury the
//! history, the same reason `first_run` keeps no entries.

use chrono::Duration;
use org_core::inbox::{self, InboxTab, InboxTask, InboxTasksView, InboxView, TaskSignals};
use org_core::{Actor, Id, OrgError, Result, TaskStatus, Timestamp};
use rusqlite::params;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::load_task;
use crate::OrgStore;

/// Most tasks considered, newest first; older work is reachable through search.
const MAX_TASKS: usize = 500;

fn status_label(s: TaskStatus) -> String {
    let words = s.as_str().replace('_', " ");
    let mut c = words.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// The person's id as stored in triage rows (`board` for the local Board).
fn user_of(actor: &Actor) -> Result<String> {
    match actor {
        Actor::Board(id) => Ok(id.clone()),
        _ => Err(OrgError::forbidden("Only a person has an Inbox")),
    }
}

impl OrgStore {
    /// One Inbox view for `actor` in `org_id`, with every tab's count. Rows are newest activity first.
    pub fn inbox_tasks(
        &self,
        actor: &Actor,
        org_id: &Id,
        view: InboxView,
    ) -> Result<InboxTasksView> {
        let user = user_of(actor)?;
        let now = self.now();
        let rows = self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT t.id, t.identifier, t.title, t.status, t.created_by_type, t.created_by_id, t.assignee_user_id,
                            t.updated_at, a.name AS assignee_name,
                            (SELECT MAX(created_at) FROM comments WHERE task_id = t.id AND author_type = 'board' AND author_id = ?2) AS my_c,
                            (SELECT MAX(created_at) FROM comments WHERE task_id = t.id AND NOT (author_type = 'board' AND author_id = ?2)) AS other_c,
                            (SELECT MAX(created_at) FROM comments WHERE task_id = t.id AND NOT (author_type = 'board' AND author_id = ?2)
                                AND instr(lower(body), '@board') > 0) AS mention,
                            (SELECT MAX(created_at) FROM interactions WHERE task_id = t.id AND status = 'pending'
                                AND (addressee_type IS NULL OR (addressee_type = 'board'))) AS req,
                            (SELECT MAX(created_at) FROM ledger WHERE entity_type = 'task' AND entity_id = t.id AND action = 'task.status_changed'
                                AND json_extract(details, '$.to') IN ('in_review', 'blocked', 'done')) AS att,
                            r.last_read_at, x.archived_at, x.snoozed_until
                     FROM tasks t
                     LEFT JOIN agents a ON a.id = t.assignee_agent_id
                     LEFT JOIN task_read_states r ON r.task_id = t.id AND r.user_id = ?2
                     LEFT JOIN task_inbox_archives x ON x.task_id = t.id AND x.user_id = ?2
                     WHERE t.org_id = ?1 AND t.conversation_agent_id IS NULL AND t.origin NOT IN ('status_card', 'skill_test', 'map_build')
                     ORDER BY t.updated_at DESC LIMIT ?3",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(params![org_id, user, MAX_TASKS as i64], |r| {
                    let status = sql::get_enum(r, "status", TaskStatus::parse)?;
                    let created_type: String = r.get("created_by_type")?;
                    let created_id: String = r.get("created_by_id")?;
                    let assignee_user: Option<String> = r.get("assignee_user_id")?;
                    let signals = TaskSignals {
                        status: Some(status),
                        created_by_me: created_type == "board" && created_id == user,
                        assigned_to_me: assignee_user.as_deref() == Some(user.as_str()),
                        my_last_comment_at: sql::get_ts_opt(r, "my_c")?,
                        other_last_comment_at: sql::get_ts_opt(r, "other_c")?,
                        mentioned_at: sql::get_ts_opt(r, "mention")?,
                        pending_request_at: sql::get_ts_opt(r, "req")?,
                        attention_status_at: sql::get_ts_opt(r, "att")?,
                        last_read_at: sql::get_ts_opt(r, "last_read_at")?,
                        archived_at: sql::get_ts_opt(r, "archived_at")?,
                        snoozed_until: sql::get_ts_opt(r, "snoozed_until")?,
                        updated_at: Some(sql::get_ts(r, "updated_at")?),
                    };
                    Ok((r.get::<_, String>("id")?, r.get::<_, String>("identifier")?, r.get::<_, String>("title")?, status, r.get::<_, Option<String>>("assignee_name")?, signals))
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)
        })?;

        let mut counts = std::collections::HashMap::new();
        let mut out = Vec::new();
        for (id, identifier, title, status, assignee, s) in rows {
            let f = inbox::flags(&s, now);
            for v in InboxView::ALL {
                if inbox::in_view(*v, &s, f, now) {
                    *counts.entry(*v).or_insert(0usize) += 1;
                }
            }
            if inbox::in_view(view, &s, f, now) {
                out.push(InboxTask {
                    task_id: id,
                    identifier,
                    title,
                    status,
                    status_label: status_label(status),
                    assignee,
                    unread: f.unread,
                    reason: inbox::reason(&s, f).map(str::to_string),
                    archived: f.hidden,
                    snoozed_until: if f.snoozed { s.snoozed_until } else { None },
                    updated_at: s.updated_at.unwrap_or(now),
                });
            }
        }
        let tabs = InboxView::ALL
            .iter()
            .map(|v| InboxTab {
                view: *v,
                label: v.label().into(),
                count: counts.get(v).copied().unwrap_or(0),
            })
            .collect();
        Ok(InboxTasksView {
            view,
            tabs,
            rows: out,
        })
    }

    /// Mark a task read (`read = true`, now) or unread for `actor`. Personal and
    /// frequent, so no Ledger entry (see the module doc).
    pub fn set_task_read(&self, actor: &Actor, task_id: &Id, read: bool) -> Result<()> {
        let user = user_of(actor)?;
        self.write(|tx, now| {
            load_task(tx, task_id)?;
            if read {
                tx.execute(
                    "INSERT INTO task_read_states (task_id, user_id, last_read_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(task_id, user_id) DO UPDATE SET last_read_at = excluded.last_read_at",
                    params![task_id, user, sql::ts(now)],
                )
            } else {
                // A read mark from before anyone else's activity reads as unread; drop it.
                tx.execute("DELETE FROM task_read_states WHERE task_id = ?1 AND user_id = ?2", params![task_id, user])
            }
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// Archive a task out of `actor`'s views, or snooze it until `until`. The
    /// task itself doesn't change; it comes back on its own when it needs the
    /// person again (`org_core::inbox::flags`) or when the snooze ends.
    pub fn archive_inbox_task(
        &self,
        actor: &Actor,
        task_id: &Id,
        until: Option<Timestamp>,
    ) -> Result<()> {
        let user = user_of(actor)?;
        self.write(|tx, now| {
            let task = load_task(tx, task_id)?;
            if let Some(until) = until {
                if until <= now || until > now + Duration::days(366) {
                    return Err(OrgError::invalid("Snooze until a time in the next year"));
                }
            }
            tx.execute(
                "INSERT INTO task_inbox_archives (task_id, user_id, archived_at, snoozed_until) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(task_id, user_id) DO UPDATE SET archived_at = excluded.archived_at, snoozed_until = excluded.snoozed_until",
                params![task_id, user, sql::ts(now), sql::ts_opt(until)],
            )
            .map_err(sql::err)?;
            let action = if until.is_some() { "inbox.snoozed" } else { "inbox.archived" };
            ledger::record(tx, now, Entry::new(&task.org_id, actor, action, "task", task_id).details(json!({ "until": sql::ts_opt(until) })))?;
            Ok(())
        })
    }

    /// Bring an archived or snoozed task back into `actor`'s views.
    pub fn restore_inbox_task(&self, actor: &Actor, task_id: &Id) -> Result<()> {
        let user = user_of(actor)?;
        self.write(|tx, now| {
            let task = load_task(tx, task_id)?;
            let removed = tx
                .execute(
                    "DELETE FROM task_inbox_archives WHERE task_id = ?1 AND user_id = ?2",
                    params![task_id, user],
                )
                .map_err(sql::err)?;
            if removed > 0 {
                ledger::record(
                    tx,
                    now,
                    Entry::new(&task.org_id, actor, "inbox.restored", "task", task_id),
                )?;
            }
            Ok(())
        })
    }
}
