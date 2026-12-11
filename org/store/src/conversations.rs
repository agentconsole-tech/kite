//! Standing conversations (the `issues.conversation_*` shape in
//! `server/src/services/agent-conversations.ts`; features `agent-chat/discovery`,
//! `agent-chat/history`, `agent-chat/handoff`). Rules are `org_core::conversations`.
//!
//! - A conversation is a task hidden from task lists, the dashboard and agents'
//!   own task lists. One per (org, person, agent), enforced by a unique index.
//! - `/new` records `conversation_reset_at`. Runs from before it can't reply,
//!   resume its CLI session, or feed the next prompt; the history stays readable.
//! - A reply parks the task. Anything sent in the meantime keeps it due.
//! - A handoff creates an ordinary task that remembers its conversation.

use org_core::conversations::{can_message, chat_title, wait_reason};
use org_core::{
    Actor, Agent, AgentStatus, Comment, Id, OrgError, Result, Run, Task, TaskOrigin, TaskPriority,
    TaskStatus, Timestamp,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{add_comment_in_tx, create_task_in_tx, load_task, row_to_task, NewTask};
use crate::OrgStore;

fn person(actor: &Actor) -> Result<&str> {
    match actor {
        Actor::Board(id) => Ok(id),
        _ => Err(OrgError::forbidden(
            "Only a person can open or write to a conversation with an agent",
        )),
    }
}

/// One row of the conversations list: every agent you can talk to, or have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub agent_id: Id,
    pub agent_name: String,
    pub agent_status: AgentStatus,
    /// `None` until the first message.
    pub task_id: Option<Id>,
    pub last_message: Option<String>,
    pub last_at: Option<Timestamp>,
    /// A reply is due or being written.
    pub replying: bool,
}

/// Everything a conversation's page draws.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatView {
    pub agent: Agent,
    pub task_id: Option<Id>,
    /// Oldest first, every session.
    pub messages: Vec<Comment>,
    /// A reply is due or being written.
    pub replying: bool,
    /// A run is working on the reply now, so it can be stopped.
    pub live: bool,
    /// Sent while the agent was replying; they go out with its next turn.
    pub queued: Vec<String>,
    /// Why the reply hasn't started.
    pub waiting: Option<String>,
    /// Why this conversation can't take a message (history stays readable).
    pub closed: Option<String>,
    /// Tasks handed off from here, newest first.
    pub handoffs: Vec<Task>,
}

/// What handing work off from a conversation creates.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatHandoff {
    pub title: String,
    pub description: Option<String>,
    /// Defaults to the agent in the conversation.
    pub assignee_agent_id: Option<Id>,
    pub project_id: Option<Id>,
    pub priority: Option<TaskPriority>,
}

fn find(c: &Connection, user: &str, agent_id: &str) -> Result<Option<Task>> {
    c.query_row(
        "SELECT * FROM tasks WHERE conversation_agent_id = ?1 AND conversation_user_id = ?2",
        params![agent_id, user],
        row_to_task,
    )
    .optional()
    .map_err(sql::err)
}

fn replying(t: &Task) -> bool {
    matches!(t.status, TaskStatus::Todo | TaskStatus::InProgress)
}

fn reset_at(c: &Connection, task_id: &str) -> Result<Option<Timestamp>> {
    let raw: Option<String> = c
        .query_row(
            "SELECT conversation_reset_at FROM tasks WHERE id = ?1",
            [task_id],
            |r| r.get(0),
        )
        .map_err(sql::err)?;
    Ok(raw
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&chrono::Utc)))
}

fn messages(c: &Connection, task_id: &str) -> Result<Vec<Comment>> {
    let mut stmt = c
        .prepare("SELECT * FROM comments WHERE task_id = ?1 ORDER BY created_at, rowid")
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([task_id], crate::tasks::row_to_comment)
        .map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

/// Park the conversation, or keep it due if messages are waiting.
fn settle(tx: &Transaction<'_>, now: Timestamp, task_id: &str) -> Result<()> {
    let waiting: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM queued_messages WHERE task_id = ?1 AND status IN ('queued', 'claimed'))", [task_id], |r| r.get(0)).map_err(sql::err)?;
    let to = if waiting {
        TaskStatus::Todo
    } else {
        TaskStatus::Backlog
    };
    tx.execute(
        "UPDATE tasks SET status = ?2, status_version = status_version + 1, updated_at = ?3 WHERE id = ?1 AND conversation_agent_id IS NOT NULL",
        params![task_id, to.as_str(), sql::ts(now)],
    )
    .map_err(sql::err)?;
    Ok(())
}

impl OrgStore {
    /// Is this task a conversation?
    pub fn is_conversation(&self, task: &Task) -> bool {
        task.conversation_agent_id.is_some()
    }

    /// The person's conversation with an agent, created on first use.
    pub fn open_conversation(&self, actor: &Actor, agent_id: &Id) -> Result<Task> {
        let user = person(actor)?.to_string();
        self.write(|tx, now| {
            let agent = load_agent(tx, agent_id)?;
            if let Some(t) = find(tx, &user, agent_id)? {
                return Ok(t);
            }
            can_message(agent.status, &agent.name).map_err(|m| OrgError::conflict(m, None))?;
            let created = create_task_in_tx(
                tx,
                now,
                actor,
                NewTask {
                    org_id: agent.org_id.clone(),
                    title: chat_title(&agent.name),
                    assignee_agent_id: Some(agent_id.clone()),
                    // A person is waiting, so a reply goes ahead of ordinary work.
                    priority: Some(TaskPriority::High),
                    status: Some(TaskStatus::Backlog),
                    origin: Some(TaskOrigin::Conversation),
                    ..Default::default()
                },
            )?;
            tx.execute("UPDATE tasks SET conversation_agent_id = ?2, conversation_user_id = ?3 WHERE id = ?1", params![created.task.id, agent_id, user]).map_err(sql::err)?;
            load_task(tx, &created.task.id)
        })
    }

    /// Mark a reply as due after a message. Doesn't disturb a run in progress.
    pub fn conversation_reply_due(&self, task_id: &Id) -> Result<()> {
        self.write(|tx, now| {
            tx.execute(
                "UPDATE tasks SET status = 'todo', status_version = status_version + 1, updated_at = ?2 WHERE id = ?1 AND status = 'backlog' AND conversation_agent_id IS NOT NULL",
                params![task_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// Finish a turn: post `reply` if it's still current, then park. A run from
    /// before `/new` is superseded: its words are dropped.
    pub fn settle_conversation_turn(
        &self,
        agent_id: &Id,
        task_id: &Id,
        run: &Run,
        reply: Option<&str>,
    ) -> Result<()> {
        self.write(|tx, now| {
            let superseded = reset_at(tx, task_id)?.is_some_and(|at| run.created_at <= at);
            if let (false, Some(text)) =
                (superseded, reply.map(str::trim).filter(|t| !t.is_empty()))
            {
                add_comment_in_tx(
                    tx,
                    now,
                    &Actor::Agent(agent_id.clone()),
                    task_id,
                    text,
                    Some(&run.id),
                )?;
            }
            settle(tx, now, task_id)
        })
    }

    /// Start a fresh session: older runs can't reply or be resumed, and the next
    /// prompt starts clean. Returns the chat of a run still working, to stop it.
    pub fn reset_conversation(&self, actor: &Actor, task_id: &Id) -> Result<Vec<String>> {
        person(actor)?;
        self.write(|tx, now| {
            let t = load_task(tx, task_id)?;
            if t.conversation_agent_id.is_none() {
                return Err(OrgError::invalid("That isn't a conversation"));
            }
            tx.execute("UPDATE tasks SET conversation_reset_at = ?2 WHERE id = ?1", params![task_id, sql::ts(now)]).map_err(sql::err)?;
            tx.execute("UPDATE queued_messages SET status = 'discarded' WHERE task_id = ?1 AND status = 'queued'", [task_id]).map_err(sql::err)?;
            tx.execute("UPDATE recovery_actions SET status = 'resolved', resolution = 'new session', next_attempt_at = NULL, updated_at = ?2 WHERE task_id = ?1 AND status NOT IN ('resolved')", params![task_id, sql::ts(now)]).map_err(sql::err)?;
            let live: Vec<String> = {
                let mut stmt = tx.prepare("SELECT chat_id FROM runs WHERE task_id = ?1 AND status IN ('queued', 'running') AND chat_id IS NOT NULL").map_err(sql::err)?;
                let rows = stmt.query_map([task_id], |r| r.get(0)).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            settle(tx, now, task_id)?;
            add_comment_in_tx(tx, now, &Actor::System, task_id, "New session started. Earlier messages stay here, but the agent won't see them.", None)?;
            ledger::record(tx, now, Entry::new(&t.org_id, actor, "conversation.reset", "task", task_id).agent_opt(t.conversation_agent_id.as_deref()))?;
            Ok(live)
        })
    }

    /// Link a task an agent created while talking to the Board, and say so in the chat.
    pub fn record_agent_handoff(&self, agent_id: &Id, chat_id: &Id, task_id: &Id) -> Result<()> {
        self.write(|tx, now| {
            let t = load_task(tx, task_id)?;
            tx.execute(
                "UPDATE tasks SET handoff_from_id = ?2 WHERE id = ?1",
                params![task_id, chat_id],
            )
            .map_err(sql::err)?;
            add_comment_in_tx(
                tx,
                now,
                &Actor::Agent(agent_id.clone()),
                chat_id,
                &format!("Created {}: {}", t.identifier, t.title),
                None,
            )?;
            Ok(())
        })
    }

    /// When this conversation last started fresh.
    pub fn conversation_reset_at(&self, task_id: &str) -> Result<Option<Timestamp>> {
        self.read(|c| reset_at(c, task_id))
    }

    /// Create an ordinary task from a conversation, remembering where it came from.
    pub fn hand_off_from_conversation(
        &self,
        actor: &Actor,
        task_id: &Id,
        h: ChatHandoff,
    ) -> Result<Task> {
        person(actor)?;
        self.write(|tx, now| {
            let chat = load_task(tx, task_id)?;
            let agent = chat
                .conversation_agent_id
                .clone()
                .ok_or_else(|| OrgError::invalid("That isn't a conversation"))?;
            let created = create_task_in_tx(
                tx,
                now,
                actor,
                NewTask {
                    org_id: chat.org_id.clone(),
                    title: h.title,
                    description: h.description,
                    project_id: h.project_id,
                    priority: h.priority,
                    assignee_agent_id: Some(h.assignee_agent_id.unwrap_or(agent)),
                    origin: Some(TaskOrigin::Plan),
                    ..Default::default()
                },
            )?;
            tx.execute(
                "UPDATE tasks SET handoff_from_id = ?2 WHERE id = ?1",
                params![created.task.id, task_id],
            )
            .map_err(sql::err)?;
            add_comment_in_tx(
                tx,
                now,
                &Actor::System,
                task_id,
                &format!(
                    "Handed off as {}: {}",
                    created.task.identifier, created.task.title
                ),
                None,
            )?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    &chat.org_id,
                    actor,
                    "conversation.handed_off",
                    "task",
                    task_id,
                )
                .details(
                    json!({ "identifier": created.task.identifier, "taskId": created.task.id }),
                ),
            )?;
            load_task(tx, &created.task.id)
        })
    }

    /// This person's conversations: every agent they can talk to, plus ended ones
    /// with history. Most recent first, then by name.
    pub fn conversations(&self, actor: &Actor, org_id: &str) -> Result<Vec<ChatSummary>> {
        let user = person(actor)?;
        self.read(|c| {
            let mut out = Vec::new();
            for a in crate::agents::agents_in(c, org_id)? {
                let t = find(c, user, &a.id)?;
                if t.is_none() && can_message(a.status, &a.name).is_err() {
                    continue;
                }
                let last = match &t {
                    Some(t) => messages(c, &t.id)?.into_iter().next_back(),
                    None => None,
                };
                out.push(ChatSummary {
                    agent_id: a.id,
                    agent_name: a.name,
                    agent_status: a.status,
                    replying: t.as_ref().is_some_and(replying),
                    task_id: t.map(|t| t.id),
                    last_at: last.as_ref().map(|m| m.created_at),
                    last_message: last.map(|m| m.body.chars().take(120).collect()),
                });
            }
            out.sort_by(|x, y| {
                y.last_at.cmp(&x.last_at).then_with(|| {
                    x.agent_name
                        .to_lowercase()
                        .cmp(&y.agent_name.to_lowercase())
                })
            });
            Ok(out)
        })
    }

    /// One conversation's page. Only this person's: nobody else's history can come back.
    pub fn conversation_view(&self, actor: &Actor, agent_id: &Id) -> Result<ChatView> {
        let user = person(actor)?;
        self.read(|c| {
            let agent = load_agent(c, agent_id)?;
            let task = find(c, user, agent_id)?;
            let closed = can_message(agent.status, &agent.name).err();
            let (messages, handoffs, is_replying, live) = match &task {
                Some(t) => {
                    let mut stmt = c.prepare("SELECT * FROM tasks WHERE handoff_from_id = ?1 ORDER BY created_at DESC").map_err(sql::err)?;
                    let handoffs: Vec<Task> = stmt.query_map([&t.id], row_to_task).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
                    let live: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM runs WHERE task_id = ?1 AND status IN ('queued', 'running'))", [&t.id], |r| r.get(0)).map_err(sql::err)?;
                    (messages(c, &t.id)?, handoffs, replying(t), live)
                }
                None => (Vec::new(), Vec::new(), false, false),
            };
            let busy_on: Option<String> = if is_replying && !live {
                c.query_row(
                    "SELECT t.identifier FROM runs r JOIN tasks t ON t.id = r.task_id WHERE r.agent_id = ?1 AND r.status IN ('queued', 'running') LIMIT 1",
                    [agent_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?
            } else {
                None
            };
            let waiting = if is_replying && !live { wait_reason(agent.status, &agent.name, busy_on.as_deref()) } else { None };
            let queued: Vec<String> = match &task {
                Some(t) => {
                    let mut stmt = c.prepare("SELECT body FROM queued_messages WHERE task_id = ?1 AND status IN ('queued', 'claimed') ORDER BY position").map_err(sql::err)?;
                    let rows = stmt.query_map([&t.id], |r| r.get(0)).map_err(sql::err)?;
                    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
                }
                None => Vec::new(),
            };
            Ok(ChatView { task_id: task.map(|t| t.id), agent, messages, replying: is_replying, live, queued, waiting, closed, handoffs })
        })
    }
}
