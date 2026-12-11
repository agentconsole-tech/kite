//! External chat channels' records (store v29; chat endpoints,
//! identities, threads and deliveries). Rules are `org_core::channels`; the
//! polling and sending is `org_engine::channels`.
//!
//! - A **channel** reads one Slack channel, Gmail search, Telegram chat or
//!   GitHub issue for one agent.
//! - **Identities** say who may talk to that agent: a new sender starts
//!   `pending` and their messages are held until the Board allows them.
//! - Each external **thread** is one conversation task (origin
//!   `conversation`, `conversation_user_id = channel:<thread id>`), so it
//!   parks after each reply like any agent chat and stays out of task lists.
//! - **Messages** keep every inbound and outbound item with its state; the
//!   `(channel, direction, external id)` key makes a re-read harmless.
//!
//! Board actions on channels write Ledger entries (`channel.*`). Message rows
//! don't: each delivered message is already a task comment (in the Ledger),
//! and a poll that only advances a cursor isn't an event.

use org_core::channels::{FileSource, FileState, IdentityStatus, Inbound, MessageState, Provider};
use org_core::{Actor, Id, OrgError, Result, TaskOrigin, TaskPriority, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{add_comment_in_tx, create_task_in_tx, NewTask};
use crate::OrgStore;

/// One channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub id: Id,
    pub org_id: Id,
    pub provider: Provider,
    pub name: String,
    pub target: String,
    pub agent_id: Id,
    /// The action in use (the override, or the provider's default).
    pub fetch_action: String,
    pub send_action: String,
    pub enabled: bool,
    pub cursor: Option<String>,
    pub last_polled_at: Option<Timestamp>,
    /// Why the last poll or send failed; `None` when healthy.
    pub last_error: Option<String>,
    pub created_at: Timestamp,
}

/// What the Board fills in to add a channel.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewChannel {
    pub org_id: Id,
    pub provider: Option<Provider>,
    pub name: String,
    pub target: String,
    pub agent_id: Id,
    pub fetch_action: Option<String>,
    pub send_action: Option<String>,
}

/// A change to a channel; absent fields stay.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelPatch {
    pub name: Option<String>,
    pub agent_id: Option<Id>,
    pub enabled: Option<bool>,
    /// `Some("")` goes back to the provider's default.
    pub fetch_action: Option<String>,
    pub send_action: Option<String>,
}

/// A sender on a channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelIdentity {
    pub external_id: String,
    pub display_name: String,
    pub status: IdentityStatus,
    pub updated_at: Timestamp,
}

/// One message in the channel's activity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelMessage {
    pub id: Id,
    /// `in` or `out`.
    pub direction: String,
    pub external_thread: Option<String>,
    pub sender_name: Option<String>,
    pub body: String,
    pub state: MessageState,
    pub error: Option<String>,
    /// The conversation task, once the thread has one.
    pub task_id: Option<Id>,
    pub created_at: Timestamp,
    /// Files it carried, each with its delivery state.
    pub files: Vec<ChannelFile>,
}

/// One file a channel message carried, in or out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelFile {
    pub id: Id,
    pub message_id: Id,
    /// `in` or `out`.
    pub direction: String,
    pub name: String,
    pub source: FileSource,
    /// The task attachment it is (inbound, transferred) or came from (outbound).
    pub attachment_id: Option<Id>,
    pub state: FileState,
    /// Why it failed or isn't supported.
    pub error: Option<String>,
}

fn row_to_file(r: &Row<'_>) -> rusqlite::Result<ChannelFile> {
    let source: String = r.get("source")?;
    Ok(ChannelFile {
        id: r.get("id")?,
        message_id: r.get("message_id")?,
        direction: r.get("direction")?,
        name: r.get("name")?,
        source: serde_json::from_str(&source).unwrap_or(FileSource::Unavailable),
        attachment_id: r.get("attachment_id")?,
        state: sql::get_enum(r, "state", FileState::parse)?,
        error: r.get("error")?,
    })
}

fn files_of(c: &Connection, message_id: &str) -> Result<Vec<ChannelFile>> {
    let mut stmt = c
        .prepare("SELECT * FROM channel_files WHERE message_id = ?1 ORDER BY created_at, rowid")
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([message_id], row_to_file)
        .map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

/// An outbound reply waiting to go out.
#[derive(Debug, Clone, PartialEq)]
pub struct Outbound {
    pub message_id: Id,
    pub thread_id: Option<Id>,
    pub external_thread: String,
    pub reply_to: Option<String>,
    pub body: String,
    /// Set for a new email (its thread starts with `NEW_THREAD_PREFIX`).
    pub subject: Option<String>,
}

/// A new email started from a task.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedEmail {
    /// The child conversation its replies arrive in.
    pub task_id: Id,
    pub message_id: Id,
    /// The same idempotency key was used before with the same content: nothing new.
    pub replayed: bool,
}

const CHANNEL_COLS: &str = "id, org_id, provider, name, target, agent_id, fetch_action, send_action, enabled, cursor, last_polled_at, last_error, created_at";

fn row_to_channel(r: &Row<'_>) -> rusqlite::Result<Channel> {
    let provider = sql::get_enum(r, "provider", Provider::parse)?;
    let fetch: Option<String> = r.get("fetch_action")?;
    let send: Option<String> = r.get("send_action")?;
    Ok(Channel {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        provider,
        name: r.get("name")?,
        target: r.get("target")?,
        agent_id: r.get("agent_id")?,
        fetch_action: fetch
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| provider.default_fetch_action().into()),
        send_action: send
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| provider.default_send_action().into()),
        enabled: sql::get_bool(r, "enabled")?,
        cursor: r.get("cursor")?,
        last_polled_at: sql::get_ts_opt(r, "last_polled_at")?,
        last_error: r.get("last_error")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn load_channel(c: &Connection, id: &str) -> Result<Channel> {
    c.query_row(
        &format!("SELECT {CHANNEL_COLS} FROM channels WHERE id = ?1"),
        [id],
        row_to_channel,
    )
    .optional()
    .map_err(sql::err)?
    .ok_or_else(|| OrgError::not_found("Channel"))
}

fn check_action(a: &str) -> Result<()> {
    if a.is_empty()
        || (a.len() <= 80
            && a.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
    {
        Ok(())
    } else {
        Err(OrgError::invalid(
            "An action name looks like SLACK_SEND_MESSAGE",
        ))
    }
}

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden("Only the Board sets up channels"))
    }
}

fn agent_in_org(c: &Connection, agent_id: &str, org_id: &str) -> Result<()> {
    let ok: bool = c
        .query_row("SELECT EXISTS (SELECT 1 FROM agents WHERE id = ?1 AND org_id = ?2 AND status <> 'terminated')", params![agent_id, org_id], |r| r.get(0))
        .map_err(sql::err)?;
    if ok {
        Ok(())
    } else {
        Err(OrgError::invalid("Pick an agent from this company"))
    }
}

impl OrgStore {
    /// The company's channels, newest first.
    pub fn channels(&self, org_id: &Id) -> Result<Vec<Channel>> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!("SELECT {CHANNEL_COLS} FROM channels WHERE org_id = ?1 ORDER BY created_at DESC")).map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_channel).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One channel.
    pub fn channel(&self, id: &Id) -> Result<Channel> {
        self.read(|c| load_channel(c, id))
    }

    /// Every enabled channel across companies that aren't archived, for the poll loop.
    pub fn enabled_channels(&self) -> Result<Vec<Channel>> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!("SELECT {CHANNEL_COLS} FROM channels WHERE enabled = 1 AND org_id IN (SELECT id FROM orgs WHERE archived_at IS NULL)")).map_err(sql::err)?;
            let rows = stmt.query_map([], row_to_channel).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Add a channel (Board only). The target is checked for the provider; the first poll starts from now.
    pub fn create_channel(&self, actor: &Actor, new: NewChannel) -> Result<Channel> {
        board_only(actor)?;
        let provider = new.provider.ok_or_else(|| {
            OrgError::invalid("Pick Slack, Gmail, Telegram, GitHub, Discord, Teams or iMessage")
        })?;
        org_core::channels::check_target(provider, &new.target)?;
        let name = new.name.trim();
        if name.is_empty() {
            return Err(OrgError::invalid("Give the channel a name"));
        }
        for a in [new.fetch_action.as_deref(), new.send_action.as_deref()]
            .into_iter()
            .flatten()
        {
            check_action(a)?;
        }
        self.write(|tx, now| {
            agent_in_org(tx, &new.agent_id, &new.org_id)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO channels (id, org_id, provider, name, target, agent_id, fetch_action, send_action, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                params![id, new.org_id, provider.as_str(), name, new.target.trim(), new.agent_id, new.fetch_action.filter(|a| !a.is_empty()), new.send_action.filter(|a| !a.is_empty()), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&new.org_id, actor, "channel.created", "channel", &id).details(json!({ "provider": provider, "name": name })))?;
            load_channel(tx, &id)
        })
    }

    /// Change a channel's name, agent, actions or whether it runs (Board only).
    pub fn update_channel(&self, actor: &Actor, id: &Id, patch: ChannelPatch) -> Result<Channel> {
        board_only(actor)?;
        for a in [patch.fetch_action.as_deref(), patch.send_action.as_deref()]
            .into_iter()
            .flatten()
        {
            check_action(a)?;
        }
        self.write(|tx, now| {
            let ch = load_channel(tx, id)?;
            if let Some(agent) = &patch.agent_id {
                agent_in_org(tx, agent, &ch.org_id)?;
            }
            if patch.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
                return Err(OrgError::invalid("Give the channel a name"));
            }
            tx.execute(
                "UPDATE channels SET name = COALESCE(?2, name), agent_id = COALESCE(?3, agent_id), enabled = COALESCE(?4, enabled),
                     fetch_action = CASE WHEN ?5 IS NULL THEN fetch_action ELSE NULLIF(?5, '') END,
                     send_action = CASE WHEN ?6 IS NULL THEN send_action ELSE NULLIF(?6, '') END,
                     last_error = CASE WHEN ?4 = 1 THEN NULL ELSE last_error END, updated_at = ?7
                 WHERE id = ?1",
                params![id, patch.name.as_deref().map(str::trim), patch.agent_id, patch.enabled, patch.fetch_action, patch.send_action, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&ch.org_id, actor, "channel.updated", "channel", id))?;
            load_channel(tx, id)
        })
    }

    /// Remove a channel and its message log. Its conversation tasks stay.
    pub fn delete_channel(&self, actor: &Actor, id: &Id) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let ch = load_channel(tx, id)?;
            tx.execute("DELETE FROM channels WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&ch.org_id, actor, "channel.deleted", "channel", id)
                    .details(json!({ "name": ch.name })),
            )?;
            Ok(())
        })
    }

    /// A channel's senders: waiting first, then allowed, then blocked.
    pub fn channel_identities(&self, channel_id: &Id) -> Result<Vec<ChannelIdentity>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT external_id, display_name, status, updated_at FROM channel_identities WHERE channel_id = ?1
                     ORDER BY CASE status WHEN 'pending' THEN 0 WHEN 'allowed' THEN 1 ELSE 2 END, display_name",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([channel_id], |r| {
                    Ok(ChannelIdentity { external_id: r.get(0)?, display_name: r.get(1)?, status: sql::get_enum(r, "status", IdentityStatus::parse)?, updated_at: sql::get_ts(r, "updated_at")? })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Allow, block or reset a sender (Board only). Allowing doesn't deliver
    /// held messages by itself; the engine does that next.
    pub fn set_channel_identity(
        &self,
        actor: &Actor,
        channel_id: &Id,
        external_id: &str,
        display_name: Option<&str>,
        status: IdentityStatus,
    ) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let ch = load_channel(tx, channel_id)?;
            tx.execute(
                "INSERT INTO channel_identities (channel_id, external_id, display_name, status, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT(channel_id, external_id) DO UPDATE SET status = excluded.status, updated_at = excluded.updated_at,
                     display_name = CASE WHEN ?6 THEN excluded.display_name ELSE display_name END",
                params![channel_id, external_id, display_name.unwrap_or(external_id), status.as_str(), sql::ts(now), display_name.is_some()],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&ch.org_id, actor, "channel.sender_set", "channel", channel_id).details(json!({ "sender": external_id, "status": status })))?;
            Ok(())
        })
    }

    /// A sender's status on a channel, `None` if never seen.
    pub fn identity_status(
        &self,
        channel_id: &Id,
        external_id: &str,
    ) -> Result<Option<IdentityStatus>> {
        self.read(|c| {
            c.query_row(
                "SELECT status FROM channel_identities WHERE channel_id = ?1 AND external_id = ?2",
                params![channel_id, external_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(sql::err)
            .map(|s| s.and_then(|s| IdentityStatus::parse(&s)))
        })
    }

    /// Record one inbound message in `state`. Returns `false` (and changes
    /// nothing) when it was already recorded. A first message from an unknown
    /// sender also records them as `pending` and writes `channel.sender_waiting`.
    pub fn record_inbound(
        &self,
        channel_id: &Id,
        m: &Inbound,
        state: MessageState,
    ) -> Result<bool> {
        self.write(|tx, now| {
            let ch = load_channel(tx, channel_id)?;
            let message_id = sql::new_id();
            let inserted = tx
                .execute(
                    "INSERT OR IGNORE INTO channel_messages (id, channel_id, direction, external_id, external_thread, sender_id, sender_name, body, state, created_at, updated_at)
                     VALUES (?1, ?2, 'in', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                    params![message_id, channel_id, m.external_id, m.thread, m.sender_id, m.sender_name, m.text, state.as_str(), sql::ts(now)],
                )
                .map_err(sql::err)?;
            // Its files, each waiting (held), pending, or unsupported for this provider (with why).
            if inserted == 1 && state != MessageState::Dropped {
                for f in &m.file_refs {
                    let (fstate, why) = match (org_core::channels::file_unsupported(ch.provider, true), &f.source) {
                        (Some(why), _) => (FileState::Unsupported, Some(why.to_string())),
                        (None, FileSource::Unavailable) => (FileState::Unsupported, Some("The provider didn't say where this file is".to_string())),
                        _ if state == MessageState::Held => (FileState::Waiting, None),
                        _ => (FileState::Pending, None),
                    };
                    tx.execute(
                        "INSERT INTO channel_files (id, channel_id, message_id, direction, name, source, state, error, created_at, updated_at) VALUES (?1, ?2, ?3, 'in', ?4, ?5, ?6, ?7, ?8, ?8)",
                        params![sql::new_id(), channel_id, message_id, f.name, serde_json::to_string(&f.source).unwrap_or_default(), fstate.as_str(), why, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                }
            }
            if inserted == 1 && state == MessageState::Held {
                let new_sender = tx
                    .execute(
                        "INSERT OR IGNORE INTO channel_identities (channel_id, external_id, display_name, status, created_at, updated_at) VALUES (?1, ?2, ?3, 'pending', ?4, ?4)",
                        params![channel_id, m.sender_id, if m.sender_name.is_empty() { &m.sender_id } else { &m.sender_name }, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                if new_sender == 1 {
                    ledger::record(tx, now, Entry::new(&ch.org_id, &Actor::System, "channel.sender_waiting", "channel", channel_id).details(json!({ "sender": m.sender_name, "provider": ch.provider })))?;
                }
            }
            Ok(inserted == 1)
        })
    }

    /// Held messages from one sender, oldest first (to deliver once allowed).
    pub fn held_messages(&self, channel_id: &Id, sender_id: &str) -> Result<Vec<Inbound>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT external_id, external_thread, sender_id, sender_name, body FROM channel_messages WHERE channel_id = ?1 AND direction = 'in' AND state = 'held' AND sender_id = ?2 ORDER BY created_at")
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(params![channel_id, sender_id], |r| {
                    Ok(Inbound { external_id: r.get(0)?, thread: r.get::<_, Option<String>>(1)?.unwrap_or_default(), sender_id: r.get(2)?, sender_name: r.get::<_, Option<String>>(3)?.unwrap_or_default(), text: r.get(4)?, cursor: String::new(), files: Vec::new(), file_refs: Vec::new(), from_bot: false })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Deliver an inbound message: find or open the thread's conversation
    /// with the channel's agent, post the comment, mark the reply due, and set
    /// the message `delivered`. Returns the conversation task id.
    pub fn deliver_inbound(
        &self,
        channel_id: &Id,
        m: &Inbound,
        comment: &str,
        reply_to: Option<&str>,
    ) -> Result<Id> {
        self.write(|tx, now| {
            let ch = load_channel(tx, channel_id)?;
            let existing: Option<(String, String)> = tx
                .query_row("SELECT id, task_id FROM channel_threads WHERE channel_id = ?1 AND external_thread = ?2", params![channel_id, m.thread], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(sql::err)?;
            let (thread_id, task_id) = match existing {
                Some(t) => t,
                None => {
                    let created = create_task_in_tx(
                        tx,
                        now,
                        &Actor::System,
                        NewTask {
                            org_id: ch.org_id.clone(),
                            title: format!("{} · {} · {}", ch.provider.label(), ch.name, if m.sender_name.is_empty() { &m.sender_id } else { &m.sender_name }),
                            assignee_agent_id: Some(ch.agent_id.clone()),
                            priority: Some(TaskPriority::High),
                            status: Some(TaskStatus::Backlog),
                            origin: Some(TaskOrigin::Conversation),
                            ..Default::default()
                        },
                    )?;
                    let thread_id = sql::new_id();
                    tx.execute(
                        "INSERT INTO channel_threads (id, channel_id, external_thread, task_id, reply_to, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![thread_id, channel_id, m.thread, created.task.id, reply_to, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                    tx.execute(
                        "UPDATE tasks SET conversation_agent_id = ?2, conversation_user_id = ?3 WHERE id = ?1",
                        params![created.task.id, ch.agent_id, format!("channel:{thread_id}")],
                    )
                    .map_err(sql::err)?;
                    (thread_id, created.task.id)
                }
            };
            add_comment_in_tx(tx, now, &Actor::System, &task_id, comment, None)?;
            tx.execute(
                "UPDATE tasks SET status = 'todo', status_version = status_version + 1, updated_at = ?2 WHERE id = ?1 AND status = 'backlog'",
                params![task_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            tx.execute(
                "UPDATE channel_messages SET state = 'delivered', thread_id = ?3, updated_at = ?4 WHERE channel_id = ?1 AND direction = 'in' AND external_id = ?2",
                params![channel_id, m.external_id, thread_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            // Its files can be fetched now (they waited while the sender was held).
            tx.execute(
                "UPDATE channel_files SET state = 'pending', updated_at = ?3 WHERE state = 'waiting' AND message_id = (SELECT id FROM channel_messages WHERE channel_id = ?1 AND direction = 'in' AND external_id = ?2)",
                params![channel_id, m.external_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(task_id)
        })
    }

    /// The channel thread a conversation task belongs to, if any: `(channel, thread id)`.
    pub fn channel_thread_of(&self, task_id: &Id) -> Result<Option<(Channel, Id)>> {
        self.read(|c| {
            let row: Option<(String, String)> = c
                .query_row(
                    "SELECT channel_id, id FROM channel_threads WHERE task_id = ?1",
                    [task_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(sql::err)?;
            row.map(|(ch, th)| Ok((load_channel(c, &ch)?, th)))
                .transpose()
        })
    }

    /// Queue an agent's reply to go out on its thread. One per run: a repeat is
    /// ignored. Returns the outbound message's id (also for a repeat).
    pub fn queue_outbound(&self, thread_id: &Id, body: &str, run_id: &str) -> Result<Id> {
        self.write(|tx, now| {
            let (channel_id, external): (String, String) = tx
                .query_row("SELECT channel_id, external_thread FROM channel_threads WHERE id = ?1", [thread_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(sql::err)?;
            tx.execute(
                "INSERT OR IGNORE INTO channel_messages (id, channel_id, thread_id, direction, external_id, external_thread, body, state, run_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'out', ?4, ?5, ?6, 'pending', ?4, ?7, ?7)",
                params![sql::new_id(), channel_id, thread_id, run_id, external, body, sql::ts(now)],
            )
            .map_err(sql::err)?;
            tx.query_row("SELECT id FROM channel_messages WHERE channel_id = ?1 AND direction = 'out' AND external_id = ?2", params![channel_id, run_id], |r| r.get(0)).map_err(sql::err)
        })
    }

    /// A channel's replies waiting to send, oldest first.
    pub fn pending_outbound(&self, channel_id: &Id) -> Result<Vec<Outbound>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT m.id, COALESCE(t.external_thread, m.external_thread), t.reply_to, m.body, m.subject, m.thread_id FROM channel_messages m LEFT JOIN channel_threads t ON t.id = m.thread_id
                     WHERE m.channel_id = ?1 AND m.direction = 'out' AND m.state = 'pending' ORDER BY m.created_at",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([channel_id], |r| Ok(Outbound { message_id: r.get(0)?, external_thread: r.get::<_, Option<String>>(1)?.unwrap_or_default(), reply_to: r.get(2)?, body: r.get(3)?, subject: r.get(4)?, thread_id: r.get(5)? }))
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Start a new email on a Gmail channel from `parent_task_id`: a child
    /// conversation (assigned to `agent_id`, the one emailing) for its
    /// replies, a thread waiting for its provider id, and the message queued.
    /// `key` makes a repeat return the same email; the same key with other
    /// content is a conflict.
    #[allow(clippy::too_many_arguments)]
    pub fn start_email(
        &self,
        actor: &Actor,
        channel_id: &Id,
        parent_task_id: &Id,
        agent_id: &Id,
        to: &str,
        subject: &str,
        body: &str,
        key: &str,
    ) -> Result<StartedEmail> {
        org_core::channels::check_email(to, subject, body)?;
        let (to, subject) = (to.trim().to_lowercase(), subject.trim().to_string());
        self.write(|tx, now| {
            let ch = load_channel(tx, channel_id)?;
            if ch.provider != Provider::Gmail {
                return Err(OrgError::invalid("New emails go through a Gmail channel"));
            }
            let parent = crate::tasks::load_task(tx, parent_task_id)?;
            if parent.org_id != ch.org_id {
                return Err(OrgError::not_found("Channel"));
            }
            agent_in_org(tx, agent_id, &ch.org_id)?;
            let external_id = format!("email:{key}");
            // (message id, subject, recipient, body, conversation)
            type Earlier = (String, Option<String>, Option<String>, String, Option<String>);
            let earlier: Option<Earlier> = tx
                .query_row(
                    "SELECT m.id, m.subject, t.reply_to, m.body, t.task_id FROM channel_messages m LEFT JOIN channel_threads t ON t.id = m.thread_id WHERE m.channel_id = ?1 AND m.direction = 'out' AND m.external_id = ?2",
                    params![channel_id, external_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(sql::err)?;
            if let Some((message_id, s, t, b, task)) = earlier {
                if s.as_deref() != Some(subject.as_str()) || t.as_deref() != Some(to.as_str()) || b != body {
                    return Err(OrgError::conflict("That idempotency key was already used for a different email", None));
                }
                return Ok(StartedEmail { task_id: task.unwrap_or_default(), message_id, replayed: true });
            }
            let created = create_task_in_tx(
                tx,
                now,
                actor,
                NewTask {
                    org_id: ch.org_id.clone(),
                    title: format!("Email · {to} · {subject}"),
                    parent_id: Some(parent.id.clone()),
                    assignee_agent_id: Some(agent_id.clone()),
                    priority: Some(TaskPriority::High),
                    status: Some(TaskStatus::Backlog),
                    origin: Some(TaskOrigin::Conversation),
                    ..Default::default()
                },
            )?;
            let thread_id = sql::new_id();
            let pending_thread = format!("{}{thread_id}", org_core::channels::NEW_THREAD_PREFIX);
            tx.execute(
                "INSERT INTO channel_threads (id, channel_id, external_thread, task_id, reply_to, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![thread_id, channel_id, pending_thread, created.task.id, to, sql::ts(now)],
            )
            .map_err(sql::err)?;
            tx.execute("UPDATE tasks SET conversation_agent_id = ?2, conversation_user_id = ?3 WHERE id = ?1", params![created.task.id, agent_id, format!("channel:{thread_id}")]).map_err(sql::err)?;
            add_comment_in_tx(tx, now, actor, &created.task.id, &format!("✉️ Email to {to}: {subject}\n\n{body}"), None)?;
            let message_id = sql::new_id();
            tx.execute(
                "INSERT INTO channel_messages (id, channel_id, thread_id, direction, external_id, external_thread, body, subject, state, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'out', ?4, ?5, ?6, ?7, 'pending', ?8, ?8)",
                params![message_id, channel_id, thread_id, external_id, pending_thread, body, subject, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&ch.org_id, actor, "channel.email_started", "task", &created.task.id).agent_opt(Some(agent_id)).details(json!({ "channelId": channel_id, "to": to, "subject": subject, "parentTaskId": parent.id })))?;
            Ok(StartedEmail { task_id: created.task.id, message_id, replayed: false })
        })
    }

    /// A channel's inbound files ready to fetch, with the conversation each goes to.
    pub fn pending_inbound_files(&self, channel_id: &Id) -> Result<Vec<(ChannelFile, Id)>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT f.*, t.task_id AS conversation FROM channel_files f JOIN channel_messages m ON m.id = f.message_id JOIN channel_threads t ON t.id = m.thread_id
                     WHERE f.channel_id = ?1 AND f.direction = 'in' AND f.state = 'pending' ORDER BY f.created_at, f.rowid",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([channel_id], |r| Ok((row_to_file(r)?, r.get::<_, String>("conversation")?))).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// An inbound message's files still to fetch (pending or, after the sender was allowed, waiting).
    pub fn inbound_files_to_fetch(
        &self,
        channel_id: &Id,
        external_id: &str,
    ) -> Result<Vec<ChannelFile>> {
        self.read(|c| {
            let id: Option<String> = c.query_row("SELECT id FROM channel_messages WHERE channel_id = ?1 AND direction = 'in' AND external_id = ?2", params![channel_id, external_id], |r| r.get(0)).optional().map_err(sql::err)?;
            Ok(match id {
                Some(id) => files_of(c, &id)?.into_iter().filter(|f| matches!(f.state, FileState::Pending | FileState::Waiting)).collect(),
                None => Vec::new(),
            })
        })
    }

    /// Record a file's outcome: transferred (with its attachment), failed or unsupported (with why).
    pub fn set_channel_file(
        &self,
        file_id: &Id,
        state: FileState,
        attachment_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        self.write(|tx, now| {
            tx.execute("UPDATE channel_files SET state = ?2, attachment_id = COALESCE(?3, attachment_id), error = ?4, updated_at = ?5 WHERE id = ?1", params![file_id, state.as_str(), attachment_id, error, sql::ts(now)]).map_err(sql::err)?;
            Ok(())
        })
    }

    /// Add the files an agent attached during a run to its outbound reply,
    /// pending or (for a provider that can't send files) unsupported.
    pub fn queue_outbound_files(
        &self,
        message_id: &Id,
        files: &[(Id, String)],
    ) -> Result<Vec<ChannelFile>> {
        self.write(|tx, now| {
            let ch = tx.query_row("SELECT channel_id FROM channel_messages WHERE id = ?1", [message_id], |r| r.get::<_, String>(0)).map_err(sql::err)?;
            let provider = load_channel(tx, &ch)?.provider;
            let why = org_core::channels::file_unsupported(provider, false);
            for (attachment_id, name) in files {
                let state = if why.is_some() { FileState::Unsupported } else { FileState::Pending };
                tx.execute(
                    "INSERT INTO channel_files (id, channel_id, message_id, direction, name, attachment_id, state, error, created_at, updated_at) VALUES (?1, ?2, ?3, 'out', ?4, ?5, ?6, ?7, ?8, ?8)",
                    params![sql::new_id(), ch, message_id, name, attachment_id, state.as_str(), why, sql::ts(now)],
                )
                .map_err(sql::err)?;
            }
            files_of(tx, message_id)
        })
    }

    /// An outbound message's files still to send.
    pub fn outbound_files_to_send(&self, message_id: &Id) -> Result<Vec<ChannelFile>> {
        self.read(|c| {
            Ok(files_of(c, message_id)?
                .into_iter()
                .filter(|f| f.direction == "out" && f.state == FileState::Pending)
                .collect())
        })
    }

    /// The provider named a new email's thread: replies to it now route to its conversation.
    pub fn set_thread_external(&self, thread_id: &Id, external: &str) -> Result<()> {
        self.write(|tx, _| {
            tx.execute(
                "UPDATE channel_threads SET external_thread = ?2 WHERE id = ?1",
                params![thread_id, external],
            )
            .map_err(sql::err)?;
            tx.execute(
                "UPDATE channel_messages SET external_thread = ?2 WHERE thread_id = ?1",
                params![thread_id, external],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// People this channel emailed first (open conversations, newest first), whose replies a poll should include.
    pub fn email_recipients(&self, channel_id: &Id) -> Result<Vec<String>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT DISTINCT th.reply_to FROM channel_threads th JOIN tasks t ON t.id = th.task_id JOIN channel_messages m ON m.thread_id = th.id
                     WHERE th.channel_id = ?1 AND m.subject IS NOT NULL AND th.reply_to IS NOT NULL AND t.status NOT IN ('done', 'cancelled')
                     ORDER BY th.created_at DESC LIMIT 10",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([channel_id], |r| r.get(0)).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Record how a send went (`error = None` = sent), with a Ledger entry.
    pub fn finish_outbound(&self, message_id: &Id, error: Option<&str>) -> Result<()> {
        self.write(|tx, now| {
            let (channel_id, org_id): (String, String) = tx
                .query_row("SELECT m.channel_id, c.org_id FROM channel_messages m JOIN channels c ON c.id = m.channel_id WHERE m.id = ?1", [message_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(sql::err)?;
            let state = if error.is_some() { MessageState::Failed } else { MessageState::Sent };
            tx.execute("UPDATE channel_messages SET state = ?2, error = ?3, updated_at = ?4 WHERE id = ?1", params![message_id, state.as_str(), error, sql::ts(now)]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&org_id, &Actor::System, if error.is_some() { "channel.reply_failed" } else { "channel.reply_sent" }, "channel", &channel_id).details(json!({ "error": error })))?;
            Ok(())
        })
    }

    /// Put a failed reply back in the queue (Board retry).
    pub fn retry_outbound(&self, actor: &Actor, message_id: &Id) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let n = tx
                .execute("UPDATE channel_messages SET state = 'pending', error = NULL, updated_at = ?2 WHERE id = ?1 AND direction = 'out' AND state = 'failed'", params![message_id, sql::ts(now)])
                .map_err(sql::err)?;
            if n == 0 {
                return Err(OrgError::invalid("Only a failed reply can be retried"));
            }
            Ok(())
        })
    }

    /// Save where the next poll starts and how this one went.
    pub fn set_channel_poll(
        &self,
        channel_id: &Id,
        cursor: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        self.write(|tx, now| {
            tx.execute(
                "UPDATE channels SET cursor = COALESCE(?2, cursor), last_error = ?3, last_polled_at = ?4 WHERE id = ?1",
                params![channel_id, cursor, error, sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// The channel's latest messages, newest first.
    pub fn channel_activity(&self, channel_id: &Id, limit: u32) -> Result<Vec<ChannelMessage>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT m.id, m.direction, m.external_thread, m.sender_name, m.body, m.state, m.error, t.task_id, m.created_at
                     FROM channel_messages m LEFT JOIN channel_threads t ON t.id = m.thread_id
                     WHERE m.channel_id = ?1 ORDER BY m.created_at DESC, m.rowid DESC LIMIT ?2",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(params![channel_id, limit], |r| {
                    Ok(ChannelMessage {
                        id: r.get(0)?,
                        direction: r.get(1)?,
                        external_thread: r.get(2)?,
                        sender_name: r.get(3)?,
                        body: r.get(4)?,
                        state: sql::get_enum(r, "state", MessageState::parse)?,
                        error: r.get(6)?,
                        task_id: r.get(7)?,
                        created_at: sql::get_ts(r, "created_at")?,
                        files: Vec::new(),
                    })
                })
                .map_err(sql::err)?;
            let mut out: Vec<ChannelMessage> = rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            for m in &mut out {
                m.files = files_of(c, &m.id)?;
            }
            Ok(out)
        })
    }
}
