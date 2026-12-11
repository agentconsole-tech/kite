//! Status cards (`status_cards`; features `status-cards/*`). Rules are
//! `org_core::cases`.
//!
//! A refresh is a hidden task (origin `status_card`). Its success writes a new summary and
//! a history row. A failure records itself and **leaves the old summary in place, marked
//! as not current**, so a stale summary can't pass for a new one.

use org_core::cases::{CardRefresh, CardState};
use org_core::{Actor, AgentStatus, Id, OrgError, Result, Task, TaskOrigin, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::tasks::{create_task_in_tx, transition_in_tx, NewTask};
use crate::OrgStore;

/// A saved question and its latest answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusCard {
    pub id: Id,
    pub org_id: Id,
    pub title: String,
    pub prompt: String,
    /// Search text picking the work it watches; `None` watches nothing specific.
    pub query: Option<String>,
    pub agent_id: Id,
    pub agent_name: String,
    pub refresh: CardRefresh,
    pub state: CardState,
    /// From the last refresh that succeeded.
    pub summary: Option<String>,
    pub summary_at: Option<Timestamp>,
    /// Why the last refresh failed. While set, `summary` is older than that attempt.
    pub last_error: Option<String>,
    pub refreshing_task_id: Option<Id>,
    pub archived_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// What creating or changing a card takes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardInput {
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub query: Option<String>,
    pub agent_id: Id,
    pub refresh: CardRefresh,
}

/// One refresh, kept for comparing against the source work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CardUpdate {
    pub id: Id,
    pub succeeded: bool,
    /// The summary, or why it failed.
    pub text: String,
    /// The tasks it looked at, one line each.
    pub watched: Vec<String>,
    pub created_at: Timestamp,
}

const SELECT: &str =
    "SELECT s.*, a.name AS agent_name FROM status_cards s JOIN agents a ON a.id = s.agent_id";

fn row_to_card(r: &Row<'_>) -> rusqlite::Result<StatusCard> {
    Ok(StatusCard {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        title: r.get("title")?,
        prompt: r.get("prompt")?,
        query: r.get("query")?,
        agent_id: r.get("agent_id")?,
        agent_name: r.get("agent_name")?,
        refresh: sql::get_enum(r, "refresh", CardRefresh::parse)?,
        state: sql::get_enum(r, "state", CardState::parse)?,
        summary: r.get("summary")?,
        summary_at: sql::get_ts_opt(r, "summary_at")?,
        last_error: r.get("last_error")?,
        refreshing_task_id: r.get("refreshing_task_id")?,
        archived_at: sql::get_ts_opt(r, "archived_at")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn load_card(c: &Connection, id: &str) -> Result<StatusCard> {
    c.query_row(&format!("{SELECT} WHERE s.id = ?1"), [id], row_to_card)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Status card"))
}

fn check_input(c: &Connection, org_id: &str, i: &CardInput) -> Result<()> {
    if i.title.trim().is_empty() || i.prompt.trim().is_empty() {
        return Err(OrgError::invalid(
            "A status card needs a title and a question",
        ));
    }
    let agent = load_agent(c, &i.agent_id)?;
    if agent.org_id != org_id {
        return Err(OrgError::invalid("That agent belongs to another org"));
    }
    if matches!(
        agent.status,
        AgentStatus::Terminated | AgentStatus::PendingApproval
    ) {
        return Err(OrgError::invalid(format!("{} can't take work", agent.name)));
    }
    Ok(())
}

impl OrgStore {
    /// Save a new card. Creating one spends nothing: it refreshes when asked.
    pub fn create_status_card(
        &self,
        actor: &Actor,
        org_id: &Id,
        input: CardInput,
    ) -> Result<StatusCard> {
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            check_input(tx, org_id, &input)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO status_cards (id, org_id, title, prompt, query, agent_id, refresh, state, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'idle', ?8, ?8)",
                params![id, org_id, input.title.trim(), input.prompt.trim(), input.query.as_deref().map(str::trim).filter(|q| !q.is_empty()), input.agent_id, input.refresh.as_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "status_card.created", "status_card", &id).details(json!({ "title": input.title.trim() })))?;
            load_card(tx, &id)
        })
    }

    /// Change a card. The summary stays until the next refresh.
    pub fn update_status_card(
        &self,
        actor: &Actor,
        id: &Id,
        input: CardInput,
    ) -> Result<StatusCard> {
        self.write(|tx, now| {
            let card = load_card(tx, id)?;
            check_input(tx, &card.org_id, &input)?;
            tx.execute(
                "UPDATE status_cards SET title = ?2, prompt = ?3, query = ?4, agent_id = ?5, refresh = ?6, updated_at = ?7 WHERE id = ?1",
                params![id, input.title.trim(), input.prompt.trim(), input.query.as_deref().map(str::trim).filter(|q| !q.is_empty()), input.agent_id, input.refresh.as_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&card.org_id, actor, "status_card.updated", "status_card", id).details(json!({ "title": input.title.trim() })))?;
            load_card(tx, id)
        })
    }

    /// Archive or restore a card. Its summary and history stay. An archived card never refreshes.
    pub fn set_status_card_archived(
        &self,
        actor: &Actor,
        id: &Id,
        archived: bool,
    ) -> Result<StatusCard> {
        self.write(|tx, now| {
            let card = load_card(tx, id)?;
            tx.execute(
                "UPDATE status_cards SET archived_at = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, archived.then(|| sql::ts(now)), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    &card.org_id,
                    actor,
                    if archived {
                        "status_card.archived"
                    } else {
                        "status_card.restored"
                    },
                    "status_card",
                    id,
                ),
            )?;
            load_card(tx, id)
        })
    }

    /// The org's cards, live ones or archived ones.
    pub fn status_cards(&self, org_id: &str, archived: bool) -> Result<Vec<StatusCard>> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!("{SELECT} WHERE s.org_id = ?1 AND (s.archived_at IS NOT NULL) = ?2 ORDER BY s.created_at")).map_err(sql::err)?;
            let rows = stmt.query_map(params![org_id, archived], row_to_card).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One card.
    pub fn status_card(&self, id: &str) -> Result<StatusCard> {
        self.read(|c| load_card(c, id))
    }

    /// The card a refresh task belongs to, while it's refreshing.
    pub fn status_card_for_task(&self, task_id: &str) -> Result<Option<StatusCard>> {
        self.read(|c| {
            c.query_row(
                &format!("{SELECT} WHERE s.refreshing_task_id = ?1"),
                [task_id],
                row_to_card,
            )
            .optional()
            .map_err(sql::err)
        })
    }

    /// A card's refreshes, newest first.
    pub fn status_card_updates(&self, id: &str) -> Result<Vec<CardUpdate>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT id, succeeded, body, watched, created_at FROM status_card_updates WHERE card_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 30").map_err(sql::err)?;
            let rows = stmt
                .query_map([id], |r| {
                    let watched: String = r.get("watched")?;
                    Ok(CardUpdate { id: r.get("id")?, succeeded: sql::get_bool(r, "succeeded")?, text: r.get("body")?, watched: serde_json::from_str(&watched).unwrap_or_default(), created_at: sql::get_ts(r, "created_at")? })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Start a refresh: a hidden task for the card's agent, guarded so one card can't
    /// have two at once. `watched` is kept to show what it looked at.
    pub fn start_card_refresh(
        &self,
        actor: &Actor,
        id: &Id,
        request: String,
        watched: &[String],
    ) -> Result<Task> {
        self.write(|tx, now| {
            let card = load_card(tx, id)?;
            if card.archived_at.is_some() {
                return Err(OrgError::conflict("Restore this card to refresh it", None));
            }
            let agent = load_agent(tx, &card.agent_id)?;
            if agent.status != AgentStatus::Idle && agent.status != AgentStatus::Running {
                return Err(OrgError::conflict(format!("{} is {}, so this wouldn't run. Resume them or choose someone else.", agent.name, agent.status), None));
            }
            let task = create_task_in_tx(
                tx,
                now,
                actor,
                NewTask { org_id: card.org_id.clone(), title: format!("Status: {}", card.title), description: Some(request), assignee_agent_id: Some(card.agent_id.clone()), origin: Some(TaskOrigin::StatusCard), ..Default::default() },
            )?
            .task;
            let claimed = tx
                .execute(
                    "UPDATE status_cards SET state = 'refreshing', refreshing_task_id = ?2, pending_watched = ?3, updated_at = ?4 WHERE id = ?1 AND state <> 'refreshing'",
                    params![id, task.id, json!(watched).to_string(), sql::ts(now)],
                )
                .map_err(sql::err)?;
            if claimed == 0 {
                return Err(OrgError::conflict("This card is already refreshing", None));
            }
            ledger::record(tx, now, Entry::new(&card.org_id, actor, "status_card.refreshing", "status_card", id).agent(&card.agent_id))?;
            Ok(task)
        })
    }

    /// A refresh ended. Success writes the summary; failure keeps the old one and says
    /// why. Either way its hidden task closes, and an agent parked by the failure is
    /// freed: a summary going wrong shouldn't stop its other work.
    pub fn finish_card_refresh(
        &self,
        card_id: &Id,
        result: std::result::Result<&str, &str>,
    ) -> Result<()> {
        self.write(|tx, now| {
            let card = load_card(tx, card_id)?;
            let watched: Option<String> = tx.query_row("SELECT pending_watched FROM status_cards WHERE id = ?1", [card_id], |r| r.get(0)).map_err(sql::err)?;
            let (ok, body) = match result {
                Ok(text) if !text.trim().is_empty() => (true, text.trim()),
                Ok(_) => (false, "The agent finished without writing a summary"),
                Err(why) => (false, why),
            };
            let at = sql::ts(now);
            if ok {
                tx.execute("UPDATE status_cards SET state = 'idle', summary = ?2, summary_at = ?3, last_error = NULL, refreshing_task_id = NULL, last_attempt_at = ?3, updated_at = ?3 WHERE id = ?1", params![card_id, body, at]).map_err(sql::err)?;
            } else {
                tx.execute("UPDATE status_cards SET state = 'failed', last_error = ?2, refreshing_task_id = NULL, last_attempt_at = ?3, updated_at = ?3 WHERE id = ?1", params![card_id, body, at]).map_err(sql::err)?;
                tx.execute("UPDATE agents SET status = 'idle', error_reason = NULL, updated_at = ?2 WHERE id = ?1 AND status = 'error'", params![card.agent_id, at]).map_err(sql::err)?;
            }
            tx.execute("INSERT INTO status_card_updates (id, card_id, succeeded, body, watched, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![sql::new_id(), card_id, ok, body, watched.unwrap_or_else(|| "[]".into()), at]).map_err(sql::err)?;
            if let Some(task) = &card.refreshing_task_id {
                let status: TaskStatus = tx.query_row("SELECT status FROM tasks WHERE id = ?1", [task], |r| sql::get_enum(r, "status", TaskStatus::parse)).map_err(sql::err)?;
                if !status.is_terminal() {
                    let to = if ok && status == TaskStatus::InProgress { TaskStatus::Done } else { TaskStatus::Cancelled };
                    transition_in_tx(tx, now, &Actor::System, task, to, None)?;
                }
            }
            ledger::record(tx, now, Entry::new(&card.org_id, &Actor::System, if ok { "status_card.refreshed" } else { "status_card.failed" }, "status_card", card_id).agent(&card.agent_id))
        })
    }

    /// Daily cards (in companies that aren't archived) with when each last tried, for the tick.
    pub fn daily_status_cards(&self) -> Result<Vec<(StatusCard, Option<Timestamp>)>> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!("{SELECT} WHERE s.refresh = 'daily' AND s.archived_at IS NULL AND s.state <> 'refreshing' AND s.org_id IN (SELECT id FROM orgs WHERE archived_at IS NULL)")).map_err(sql::err)?;
            let rows = stmt.query_map([], |r| Ok((row_to_card(r)?, sql::get_ts_opt(r, "last_attempt_at")?))).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
