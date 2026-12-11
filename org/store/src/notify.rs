//! Ledger entries → notifications for the Board (feature
//! `inbox-search/toasts`). The rules are `org_core::notify`; this module
//! supplies the facts they need and the wording.
//!
//! The Ledger is the source because every change writes to it in its own
//! transaction, whoever made it, so no path can forget to notify. Nothing
//! is stored: the engine holds a cursor from app start, so a restart doesn't
//! replay old news (`doc/TOASTS.md`: no backlog).
//!
//! Taking part in a task means the Board created it by hand, is its assignee,
//! commented on it, or has an open request on it. Routine-made and agent-made
//! tasks don't count until the Board joins in.

use org_core::notify::{classify, status_title, Decision, Notification, NotifyKind, NotifyTarget};
use org_core::{Actor, LedgerEntry, Result, TaskStatus};
use rusqlite::{params, Connection, OptionalExtension};

use crate::ledger::row_to_ledger;
use crate::sql;
use crate::tasks::load_task;
use crate::OrgStore;

/// Ledger rows read per pass; the rest wait for the next one.
const BATCH: i64 = 500;

fn participates(c: &Connection, task_id: &str) -> Result<bool> {
    c.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM tasks t WHERE t.id = ?1 AND (
                 t.assignee_user_id IS NOT NULL
                 OR (t.created_by_type = 'board' AND t.origin = 'manual')
                 OR EXISTS (SELECT 1 FROM comments m WHERE m.task_id = t.id AND m.author_type = 'board')
                 OR EXISTS (SELECT 1 FROM interactions i WHERE i.task_id = t.id AND i.status = 'pending')
             ))",
        [task_id],
        |r| r.get(0),
    )
    .map_err(sql::err)
}

fn actor_name(c: &Connection, actor: &Actor) -> Result<String> {
    Ok(match actor {
        Actor::Agent(id) => c
            .query_row("SELECT name FROM agents WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(sql::err)?
            .unwrap_or_else(|| "An agent".into()),
        Actor::Board(_) => "The Board".into(),
        Actor::System => "Kite".into(),
    })
}

fn detail<'a>(e: &'a LedgerEntry, key: &str) -> Option<&'a str> {
    e.details.get(key).and_then(|v| v.as_str())
}

/// The comment body or task description the rules look at for `@board`.
fn entry_text(c: &Connection, e: &LedgerEntry) -> Result<Option<String>> {
    match e.action.as_str() {
        "task.commented" => match detail(e, "commentId") {
            Some(id) => c
                .query_row("SELECT body FROM comments WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(sql::err),
            None => Ok(None),
        },
        "task.created" => Ok(load_task(c, &e.entity_id)?.description),
        _ => Ok(None),
    }
}

/// A question addressed to another agent isn't the Board's to answer.
fn interaction_for_board(c: &Connection, id: &str) -> Result<bool> {
    let addressee: Option<Option<String>> = c
        .query_row(
            "SELECT addressee_type FROM interactions WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql::err)?;
    Ok(addressee.flatten().as_deref() != Some("agent"))
}

fn needs_you(c: &Connection, e: &LedgerEntry) -> Result<Option<Notification>> {
    let note = |title: String, body: String, task_id: Option<String>| Notification {
        org_id: e.org_id.clone(),
        kind: NotifyKind::NeedsYou,
        title,
        body,
        task_id,
        target: NotifyTarget::Inbox,
    };
    let task_line = |id: &str| -> Result<String> {
        let t = load_task(c, id)?;
        Ok(format!("{} · {}", t.identifier, t.title))
    };
    Ok(Some(match e.action.as_str() {
        "approval.requested" if detail(e, "type") == Some("plan") => note(
            format!("{} has a plan for you", actor_name(c, &e.actor)?),
            "Review it in the Inbox".into(),
            None,
        ),
        "approval.requested" => note(
            "An approval needs you".into(),
            detail(e, "type").unwrap_or("request").replace('_', " "),
            None,
        ),
        "interaction.created" => {
            if !interaction_for_board(c, &e.entity_id)? {
                return Ok(None);
            }
            let task_id = detail(e, "taskId").unwrap_or_default().to_string();
            note(
                format!("{} needs an answer", actor_name(c, &e.actor)?),
                task_line(&task_id)?,
                Some(task_id),
            )
        }
        "budget.incident_opened" => {
            let name = detail(e, "name").unwrap_or("A budget");
            let title = if detail(e, "threshold") == Some("hard_stop") {
                "Budget limit reached"
            } else {
                "Budget warning"
            };
            note(title.into(), name.to_string(), None)
        }
        "guard.new_red" => note(
            "Guard found something serious".into(),
            detail(e, "repo").unwrap_or_default().to_string(),
            None,
        ),
        "flow.failed" => note(
            "A flow started failing".into(),
            detail(e, "name").unwrap_or_default().to_string(),
            None,
        ),
        "sprint.ended" => Notification {
            org_id: e.org_id.clone(),
            kind: NotifyKind::NeedsYou,
            title: format!(
                "{} ended",
                detail(e, "name").unwrap_or("A sprint")
            ),
            body: "Review what shipped and carry over what is left.".into(),
            task_id: None,
            target: NotifyTarget::Sprint(e.entity_id.clone()),
        },
        "recovery.escalated" => note(
            "A task needs you to continue".into(),
            task_line(&e.entity_id)?,
            Some(e.entity_id.clone()),
        ),
        _ => return Ok(None),
    }))
}

fn worded(
    c: &Connection,
    e: &LedgerEntry,
    kind: NotifyKind,
    to: Option<TaskStatus>,
) -> Result<Notification> {
    let t = load_task(c, &e.entity_id)?;
    let who = actor_name(c, &e.actor)?;
    let title = match kind {
        NotifyKind::Mention => format!("{who} mentioned you"),
        NotifyKind::Status => status_title(&t.identifier, to.unwrap_or(t.status)),
        _ if e.action.starts_with("annotation.") => format!("{who} commented on a document"),
        _ => format!("{who} commented"),
    };
    if let Some(agent) = &t.conversation_agent_id {
        let reply: Option<String> = entry_text(c, e)?;
        let body = reply
            .map(|r| r.chars().take(120).collect())
            .unwrap_or_default();
        return Ok(Notification {
            org_id: e.org_id.clone(),
            kind,
            title: format!("{who} replied"),
            body,
            task_id: Some(t.id.clone()),
            target: NotifyTarget::Chat(agent.clone()),
        });
    }
    let body = if kind == NotifyKind::Status {
        t.title.clone()
    } else {
        format!("{} · {}", t.identifier, t.title)
    };
    Ok(Notification {
        org_id: e.org_id.clone(),
        kind,
        title,
        body,
        task_id: Some(t.id.clone()),
        target: NotifyTarget::Task(t.id),
    })
}

fn notification_for(c: &Connection, e: &LedgerEntry) -> Result<Option<Notification>> {
    let text = entry_text(c, e)?;
    let to = detail(e, "to").and_then(TaskStatus::parse);
    match classify(&e.action, &e.actor, text.as_deref(), to) {
        Decision::Quiet => Ok(None),
        Decision::NeedsYou => needs_you(c, e),
        Decision::Brief => Ok(Some(Notification {
            org_id: e.org_id.clone(),
            kind: NotifyKind::Brief,
            title: "Your morning brief".into(),
            body: detail(e, "line").or_else(|| detail(e, "headline")).unwrap_or_default().to_string(),
            task_id: None,
            target: NotifyTarget::Inbox,
        })),
        Decision::Mention => worded(c, e, NotifyKind::Mention, to).map(Some),
        Decision::IfParticipating(kind) => {
            if participates(c, &e.entity_id)? {
                worded(c, e, kind, to).map(Some)
            } else {
                Ok(None)
            }
        }
    }
}

/// The most Ledger entries notifications catch up on after Kite was closed:
/// older ones are skipped, so a long absence can't flood the screen.
pub const NOTIFY_CATCH_UP: i64 = 500;

impl OrgStore {
    /// Where notifications start on this launch: the saved cursor (actions
    /// taken while Kite was closed still notify), at most [`NOTIFY_CATCH_UP`]
    /// entries back; the Ledger's end when nothing was saved yet.
    pub fn notify_start(&self) -> Result<i64> {
        let latest = self.latest_ledger_seq()?;
        let saved: Option<i64> = self.read(|c| {
            use rusqlite::OptionalExtension;
            c.query_row("SELECT seq FROM notify_cursor WHERE id = 1", [], |r| r.get(0))
                .optional()
                .map_err(sql::err)
        })?;
        Ok(match saved {
            Some(s) => s.clamp(latest - NOTIFY_CATCH_UP, latest).max(0),
            None => latest,
        })
    }

    /// Remember how far notifications have read (no Ledger row: it's this
    /// Mac's read position, not company data).
    pub fn save_notify_cursor(&self, seq: i64) -> Result<()> {
        self.write(|tx, _| {
            tx.execute(
                "INSERT INTO notify_cursor (id, seq) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET seq = excluded.seq",
                [seq],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// The newest Ledger position (where a fresh notification cursor starts).
    pub fn latest_ledger_seq(&self) -> Result<i64> {
        self.read(|c| {
            c.query_row("SELECT COALESCE(MAX(seq), 0) FROM ledger", [], |r| r.get(0))
                .map_err(sql::err)
        })
    }

    /// Notifications from entries after `after`, oldest first, and the position
    /// to continue from. Not yet combined: see `org_core::notify::coalesce`.
    /// An entry whose record has since gone is skipped rather than failing the batch.
    pub fn notifications_after(&self, after: i64) -> Result<(Vec<Notification>, i64)> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM ledger WHERE seq > ?1 ORDER BY seq ASC LIMIT ?2")
                .map_err(sql::err)?;
            let rows: Vec<_> = stmt
                .query_map(params![after, BATCH], row_to_ledger)
                .map_err(sql::err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(sql::err)?;
            let mut last = after;
            let mut out = Vec::new();
            for row in rows {
                last = row.seq;
                if let Ok(Some(n)) = notification_for(c, &row.entry) {
                    out.push(n);
                }
            }
            Ok((out, last))
        })
    }
}
