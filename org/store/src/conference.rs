//! Conference room records, store v35 (`agent-chat/conference-room`).
//! A room message is posted by the Board or copied in from an agent's reply;
//! a wait says which agent's conversation owes a reply to which message, and
//! is answered once (guarded UPDATE), so a reply is never copied twice.
//! Rules are `org_core::conference`; the sending is `org-engine::conference`.

use org_core::{Actor, Id, Result, Timestamp};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::{sql, OrgStore};

/// One message in the room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomMessage {
    pub id: Id,
    pub org_id: Id,
    pub author: Actor,
    /// The agent's or the Board's name, for showing.
    pub author_name: String,
    pub body: String,
    pub created_at: Timestamp,
}

/// The room: its messages (oldest first, newest 200) and who is still answering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomView {
    pub messages: Vec<RoomMessage>,
    /// Names of agents with a reply still owed.
    pub waiting_on: Vec<String>,
}

fn row_to_message(r: &Row<'_>) -> rusqlite::Result<RoomMessage> {
    let author = sql::get_actor(r, "author_type", "author_id")?;
    let name: Option<String> = r.get("agent_name")?;
    Ok(RoomMessage {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        author_name: match &author {
            Actor::Agent(_) => name.unwrap_or_else(|| "Agent".into()),
            _ => "You".into(),
        },
        author,
        body: r.get("body")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

const SELECT: &str = "SELECT m.*, m.rowid AS seq, a.name AS agent_name FROM conference_messages m LEFT JOIN agents a ON m.author_type = 'agent' AND a.id = m.author_id";

impl OrgStore {
    /// Post a room message (Board, or an agent's copied reply), with a Ledger row.
    pub fn post_room_message(&self, actor: &Actor, org_id: &Id, body: &str) -> Result<RoomMessage> {
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO conference_messages (id, org_id, author_type, author_id, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, org_id, actor.type_str(), actor.id_str(), body, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "conference.posted", "conference", &id).details(json!({ "length": body.chars().count() })))?;
            tx.query_row(&format!("{SELECT} WHERE m.id = ?1"), [&id], row_to_message).map_err(sql::err)
        })
    }

    /// Note that `agent_id`'s conversation `task_id` owes a reply to `message_id`.
    pub fn add_room_wait(&self, message_id: &Id, agent_id: &Id, task_id: &Id) -> Result<()> {
        let now = sql::ts(self.now());
        self.read(|c| c.execute("INSERT OR IGNORE INTO conference_waits (message_id, agent_id, task_id, created_at) VALUES (?1, ?2, ?3, ?4)", params![message_id, agent_id, task_id, now]).map(|_| ()).map_err(sql::err))
    }

    /// The oldest reply this conversation owes the room, claimed once: returns its
    /// org when the caller should post `agent_id`'s reply there, `None` when nothing waits.
    pub fn claim_room_wait(&self, task_id: &Id, agent_id: &Id) -> Result<Option<Id>> {
        self.write(|tx, now| {
            let wait: Option<(String, String)> = tx
                .query_row(
                    "SELECT w.message_id, m.org_id FROM conference_waits w JOIN conference_messages m ON m.id = w.message_id WHERE w.task_id = ?1 AND w.agent_id = ?2 AND w.answered_at IS NULL ORDER BY w.created_at, w.rowid LIMIT 1",
                    params![task_id, agent_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(sql::err)?;
            let Some((message, org)) = wait else { return Ok(None) };
            let n = tx.execute("UPDATE conference_waits SET answered_at = ?3 WHERE message_id = ?1 AND agent_id = ?2 AND answered_at IS NULL", params![message, agent_id, sql::ts(now)]).map_err(sql::err)?;
            Ok((n == 1).then_some(org))
        })
    }

    /// The room for a company.
    pub fn room_view(&self, org_id: &str) -> Result<RoomView> {
        self.read(|c| {
            load_org(c, org_id)?;
            let mut stmt = c.prepare(&format!("SELECT * FROM ({SELECT} WHERE m.org_id = ?1 ORDER BY m.created_at DESC, m.rowid DESC LIMIT 200) ORDER BY created_at, seq")).map_err(sql::err)?;
            let messages = stmt.query_map([org_id], row_to_message).map_err(sql::err)?.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)?;
            let mut stmt = c
                .prepare("SELECT DISTINCT a.name FROM conference_waits w JOIN conference_messages m ON m.id = w.message_id JOIN agents a ON a.id = w.agent_id WHERE m.org_id = ?1 AND w.answered_at IS NULL ORDER BY a.name")
                .map_err(sql::err)?;
            let waiting_on = stmt.query_map([org_id], |r| r.get(0)).map_err(sql::err)?.collect::<rusqlite::Result<Vec<String>>>().map_err(sql::err)?;
            Ok(RoomView { messages, waiting_on })
        })
    }
}
