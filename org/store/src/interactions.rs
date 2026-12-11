//! Questions and confirmations on tasks (`issue_thread_interactions`
//! and `issue_question_response_deliveries`; features `questions-and-approvals/
//! {questions, dismiss-and-reopen, confirmations, audience, continuation}`,
//! `steering/approval-queue`). Rules are `org_core::interactions`; this module
//! applies them with SQL guards:
//!
//! - **Create** validates the request, replays a repeated idempotency key,
//!   and expires the asker's older pending request of the same kind on the
//!   same task (`superseded_by_newer_request`).
//! - **Resolve** checks the audience, validates the response, and settles
//!   with one `UPDATE … WHERE status = 'pending'`, so two tabs or a double
//!   click settle once. The same resolver re-sending the same response is a
//!   replay; anything else after settling is a conflict.
//! - **Delivery** (at least once): a settled request that wakes the asker gets
//!   a `pending` delivery row in the same transaction, and a blocked task is
//!   unblocked once nothing else is waiting. The engine claims the rows for
//!   the run it starts, puts the answers in its prompt, and confirms them
//!   after the prompt is sent (or releases them if it couldn't be). Claims
//!   left by a closed app go back to pending on open: if Kite closed between
//!   sending the prompt and confirming, the next run sees the answer again.
//!   An answer is never lost, and at worst repeated once per crash.
//! - A Board comment expires pending requests marked
//!   `supersede_on_board_comment` (the comment is the answer, and wakes the
//!   asker); closing the task closes its open requests and drops their
//!   undelivered answers.
//! - **Dismiss** hides a pending request from the Inbox without answering;
//!   **reopen** brings it back with its form intact.

use org_core::interactions::{
    self, Audience, ContinuationPolicy, InteractionKind, InteractionStatus, Request, Resolver,
    ResolverPolicy, Response,
};
use org_core::{Actor, Id, OrgError, Result, Task, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::Serialize;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{load_task, transition_in_tx};
use crate::OrgStore;

/// A request as the UI and the agent tools see it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Interaction {
    pub id: Id,
    pub org_id: Id,
    pub task_id: Id,
    pub task_identifier: String,
    pub task_title: String,
    pub kind: InteractionKind,
    pub status: InteractionStatus,
    pub request: Request,
    /// One line for lists.
    pub headline: String,
    pub continuation: ContinuationPolicy,
    pub resolver_policy: ResolverPolicy,
    pub supersede_on_board_comment: bool,
    pub created_by: Actor,
    /// The asking agent's name (`None` when a person asked).
    pub created_by_name: Option<String>,
    pub source_run_id: Option<Id>,
    pub addressee: Option<Actor>,
    pub response: Option<Response>,
    /// How it settled: answered, accepted, rejected, superseded_by_comment,
    /// superseded_by_newer_request, task_closed.
    pub outcome: Option<String>,
    pub outcome_ref: Option<Id>,
    /// The settled request in words (what the agent is told).
    pub summary: Option<String>,
    pub resolved_by: Option<Actor>,
    pub resolved_at: Option<Timestamp>,
    pub dismissed_at: Option<Timestamp>,
    /// `pending` | `claimed` | `delivered` | `dropped`; `None` when nothing is sent to the agent.
    pub delivery: Option<String>,
    /// Can the viewer resolve it now (open, and in its audience)?
    pub actionable: bool,
    /// Why the viewer can't, when it's open but not actionable.
    pub not_actionable_reason: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// What asking takes.
#[derive(Debug, Clone)]
pub struct NewInteraction {
    pub task_id: Id,
    pub request: Request,
    pub continuation: ContinuationPolicy,
    pub resolver_policy: ResolverPolicy,
    pub supersede_on_board_comment: bool,
    pub addressee: Option<Actor>,
    pub source_run_id: Option<Id>,
    pub idempotency_key: Option<String>,
}

/// What asking did.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedInteraction {
    pub interaction: Interaction,
    /// An earlier create with the same idempotency key was returned.
    pub replayed: bool,
    /// Older requests this one replaced.
    pub superseded: Vec<Id>,
}

/// What answering did.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedInteraction {
    pub interaction: Interaction,
    /// False when this was a replay of the same answer.
    pub applied: bool,
    /// The asker will be woken with the result.
    pub wakes: bool,
}

/// An answer handed to a run (claimed, not yet confirmed).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub interaction_id: Id,
    pub headline: String,
    /// What the agent is told.
    pub text: String,
}

const SELECT: &str = "SELECT i.*, t.identifier AS task_identifier, t.title AS task_title, a.name AS creator_name, d.status AS delivery_status
     FROM interactions i
     JOIN tasks t ON t.id = i.task_id
     LEFT JOIN agents a ON i.created_by_type = 'agent' AND a.id = i.created_by_id
     LEFT JOIN interaction_deliveries d ON d.interaction_id = i.id";

fn opt_actor(r: &Row<'_>, type_col: &str, id_col: &str) -> rusqlite::Result<Option<Actor>> {
    let t: Option<String> = r.get(type_col)?;
    if t.is_none() {
        return Ok(None);
    }
    sql::get_actor(r, type_col, id_col).map(Some)
}

fn bad_json(col: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        format!("bad JSON in {col}").into(),
    )
}

fn row_to_interaction(r: &Row<'_>, viewer: &Resolver<'_>) -> rusqlite::Result<Interaction> {
    let request: Request =
        serde_json::from_value(sql::get_json(r, "payload")?).map_err(|_| bad_json("payload"))?;
    let response: Option<Response> = r
        .get::<_, Option<String>>("response")?
        .map(|s| serde_json::from_str(&s).map_err(|_| bad_json("response")))
        .transpose()?;
    let status = sql::get_enum(r, "status", InteractionStatus::parse)?;
    let created_by = sql::get_actor(r, "created_by_type", "created_by_id")?;
    let addressee = opt_actor(r, "addressee_type", "addressee_id")?;
    let source_run_id: Option<String> = r.get("source_run_id")?;
    let resolver_policy = sql::get_enum(r, "resolver_policy", ResolverPolicy::parse)?;
    let outcome: Option<String> = r.get("outcome")?;
    let denial = interactions::resolve_audience(
        *viewer,
        Audience {
            created_by: &created_by,
            source_run_id: source_run_id.as_deref(),
            addressee: addressee.as_ref(),
            policy: resolver_policy,
        },
    )
    .err();
    let summary = match (&response, outcome.as_deref()) {
        (Some(resp), _) => Some(interactions::describe(&request, resp)),
        (None, Some("superseded_by_comment")) => {
            Some("The Board replied in the thread instead.".to_string())
        }
        (None, Some("superseded_by_newer_request")) => {
            Some("Replaced by a newer request.".to_string())
        }
        (None, Some("task_closed")) => Some("The task was closed before an answer.".to_string()),
        _ => None,
    };
    Ok(Interaction {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        task_identifier: r.get("task_identifier")?,
        task_title: r.get("task_title")?,
        kind: sql::get_enum(r, "kind", InteractionKind::parse)?,
        headline: request.headline(),
        request,
        continuation: sql::get_enum(r, "continuation_policy", ContinuationPolicy::parse)?,
        resolver_policy,
        supersede_on_board_comment: sql::get_bool(r, "supersede_on_board_comment")?,
        created_by_name: r.get("creator_name")?,
        created_by,
        source_run_id,
        addressee,
        response,
        outcome,
        outcome_ref: r.get("outcome_ref")?,
        summary,
        resolved_by: opt_actor(r, "resolved_by_type", "resolved_by_id")?,
        resolved_at: sql::get_ts_opt(r, "resolved_at")?,
        dismissed_at: sql::get_ts_opt(r, "dismissed_at")?,
        delivery: r.get("delivery_status")?,
        actionable: status.is_open() && denial.is_none(),
        not_actionable_reason: if status.is_open() {
            denial.map(|d| d.message().to_string())
        } else {
            None
        },
        status,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

/// Who is looking. An agent viewer is judged as if acting from a run
/// (the attention rule); the real run is checked when it resolves.
fn viewer_of(actor: &Actor) -> Resolver<'_> {
    match actor {
        Actor::Board(id) => Resolver::Board(id),
        Actor::Agent(id) => Resolver::Agent {
            id,
            run_id: Some("viewing"),
        },
        Actor::System => Resolver::System,
    }
}

fn load(conn: &Connection, id: &str, viewer: &Resolver<'_>) -> Result<Interaction> {
    conn.query_row(&format!("{SELECT} WHERE i.id = ?1"), [id], |r| {
        row_to_interaction(r, viewer)
    })
    .optional()
    .map_err(sql::err)?
    .ok_or_else(|| OrgError::not_found("Request"))
}

fn query(
    conn: &Connection,
    where_: &str,
    args: &[&dyn rusqlite::ToSql],
    viewer: &Resolver<'_>,
) -> Result<Vec<Interaction>> {
    let mut stmt = conn
        .prepare(&format!("{SELECT} WHERE {where_}"))
        .map_err(sql::err)?;
    let rows = stmt
        .query_map(args, |r| row_to_interaction(r, viewer))
        .map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

/// Settle one pending request without a response (superseded or closed).
/// Returns false when it was no longer pending.
fn settle_without_answer(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    i: &Interaction,
    status: InteractionStatus,
    outcome: &str,
    outcome_ref: Option<&str>,
) -> Result<bool> {
    let rows = tx
        .execute(
            "UPDATE interactions SET status = ?2, outcome = ?3, outcome_ref = ?4, resolved_by_type = ?5, resolved_by_id = ?6,
                 resolved_at = ?7, dismissed_at = NULL, updated_at = ?7
             WHERE id = ?1 AND status = 'pending'",
            params![i.id, status.as_str(), outcome, outcome_ref, actor.type_str(), actor.id_str(), sql::ts(now)],
        )
        .map_err(sql::err)?;
    if rows == 0 {
        return Ok(false);
    }
    let action = if status == InteractionStatus::Expired {
        "interaction.expired"
    } else {
        "interaction.closed"
    };
    ledger::record(
        tx,
        now,
        Entry::new(&i.org_id, actor, action, "interaction", &i.id)
            .details(json!({ "taskId": i.task_id, "outcome": outcome, "ref": outcome_ref })),
    )?;
    Ok(true)
}

fn queue_delivery(tx: &Transaction<'_>, now: Timestamp, i: &Interaction) -> Result<()> {
    tx.execute(
        "INSERT INTO interaction_deliveries (id, org_id, task_id, interaction_id, status, created_at) VALUES (?1, ?2, ?3, ?4, 'pending', ?5)
         ON CONFLICT (interaction_id) DO NOTHING",
        params![sql::new_id(), i.org_id, i.task_id, i.id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    Ok(())
}

/// A blocked task goes back to work once no request on it still waits for
/// an answer that would wake the agent.
fn unblock_if_nothing_waits(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    task_id: &str,
) -> Result<()> {
    let task = load_task(tx, task_id)?;
    if task.status != TaskStatus::Blocked {
        return Ok(());
    }
    let waiting: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM interactions WHERE task_id = ?1 AND status = 'pending' AND continuation_policy <> 'none'",
            [task_id],
            |r| r.get(0),
        )
        .map_err(sql::err)?;
    if waiting == 0 {
        transition_in_tx(tx, now, actor, task_id, TaskStatus::InProgress, None)?;
    }
    Ok(())
}

/// A person commented on the task: requests marked to give way to a comment
/// expire, and the comment wakes the asker.
pub(crate) fn supersede_by_comment(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    task: &Task,
    comment_id: &str,
) -> Result<()> {
    let viewer = Resolver::System;
    let open = query(
        tx,
        "i.task_id = ?1 AND i.status = 'pending' AND i.supersede_on_board_comment = 1",
        &[&task.id],
        &viewer,
    )?;
    let mut woke = false;
    for i in &open {
        if settle_without_answer(
            tx,
            now,
            actor,
            i,
            InteractionStatus::Expired,
            "superseded_by_comment",
            Some(comment_id),
        )? && interactions::wakes(i.continuation, InteractionStatus::Expired)
        {
            queue_delivery(tx, now, i)?;
            woke = true;
        }
    }
    if woke {
        unblock_if_nothing_waits(tx, now, actor, &task.id)?;
    }
    Ok(())
}

/// The task closed: open requests close, undelivered answers are dropped.
pub(crate) fn close_for_task(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    task: &Task,
) -> Result<()> {
    let viewer = Resolver::System;
    for i in query(
        tx,
        "i.task_id = ?1 AND i.status = 'pending'",
        &[&task.id],
        &viewer,
    )? {
        settle_without_answer(
            tx,
            now,
            actor,
            &i,
            InteractionStatus::Cancelled,
            "task_closed",
            None,
        )?;
    }
    tx.execute("UPDATE interaction_deliveries SET status = 'dropped' WHERE task_id = ?1 AND status IN ('pending', 'claimed')", [&task.id])
        .map_err(sql::err)?;
    Ok(())
}

/// Claims a closed app left behind go back to pending (their prompt may not have been sent).
pub(crate) fn release_stale_claims(tx: &Transaction<'_>) -> Result<()> {
    tx.execute("UPDATE interaction_deliveries SET status = 'pending', target_run_id = NULL WHERE status = 'claimed'", [])
        .map_err(sql::err)?;
    Ok(())
}

impl OrgStore {
    /// An agent (or the Board) asks on a task.
    pub fn create_interaction(
        &self,
        actor: &Actor,
        new: NewInteraction,
    ) -> Result<CreatedInteraction> {
        interactions::validate_request(&new.request)?;
        let payload =
            serde_json::to_string(&new.request).map_err(|e| OrgError::invalid(e.to_string()))?;
        let key = new
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_string);
        if key.as_ref().is_some_and(|k| k.chars().count() > 240) {
            return Err(OrgError::invalid(
                "The idempotency key is longer than 240 characters",
            ));
        }
        let viewer = viewer_of(actor);
        self.write(|tx, now| {
            let task = load_task(tx, &new.task_id)?;
            if task.status.is_terminal() {
                return Err(OrgError::invalid(format!("{} is {}; it can't take new questions", task.identifier, task.status)));
            }
            if let Some(Actor::Agent(addressed)) = &new.addressee {
                crate::work::check_agent_in_org(tx, &task.org_id, Some(addressed))?;
            }
            if let Some(k) = &key {
                let existing: Option<(String, String, String, String)> = tx
                    .query_row(
                        "SELECT id, payload, created_by_type, created_by_id FROM interactions WHERE task_id = ?1 AND idempotency_key = ?2",
                        params![task.id, k],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()
                    .map_err(sql::err)?;
                if let Some((id, old_payload, t, by)) = existing {
                    if old_payload == payload && t == actor.type_str() && by == actor.id_str() {
                        return Ok(CreatedInteraction { interaction: load(tx, &id, &viewer)?, replayed: true, superseded: Vec::new() });
                    }
                    return Err(OrgError::conflict("A different request already used this idempotency key", Some(id)));
                }
            }

            let id = sql::new_id();
            let kind = new.request.kind();
            // The asker's older open request of the same kind gives way.
            let older = query(
                tx,
                "i.task_id = ?1 AND i.status = 'pending' AND i.kind = ?2 AND i.created_by_type = ?3 AND i.created_by_id = ?4",
                &[&task.id, &kind.as_str(), &actor.type_str(), &actor.id_str()],
                &Resolver::System,
            )?;
            let mut superseded = Vec::new();
            for o in &older {
                if settle_without_answer(tx, now, actor, o, InteractionStatus::Expired, "superseded_by_newer_request", Some(&id))? {
                    superseded.push(o.id.clone());
                }
            }

            let (addr_type, addr_id) = match &new.addressee {
                Some(a) => (Some(a.type_str()), Some(a.id_str().to_string())),
                None => (None, None),
            };
            tx.execute(
                "INSERT INTO interactions (id, org_id, task_id, kind, status, continuation_policy, resolver_policy, supersede_on_board_comment,
                                           idempotency_key, created_by_type, created_by_id, source_run_id, addressee_type, addressee_id,
                                           payload, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)",
                params![
                    id,
                    task.org_id,
                    task.id,
                    kind.as_str(),
                    new.continuation.as_str(),
                    new.resolver_policy.as_str(),
                    new.supersede_on_board_comment,
                    key,
                    actor.type_str(),
                    actor.id_str(),
                    new.source_run_id,
                    addr_type,
                    addr_id,
                    payload,
                    sql::ts(now),
                ],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&task.org_id, actor, "interaction.created", "interaction", &id)
                    .run_opt(new.source_run_id.as_deref())
                    .details(json!({ "taskId": task.id, "kind": kind, "continuation": new.continuation, "superseded": superseded })),
            )?;
            Ok(CreatedInteraction { interaction: load(tx, &id, &viewer)?, replayed: false, superseded })
        })
    }

    /// One request, with `actionable` worked out for `viewer`.
    pub fn interaction(&self, viewer: &Actor, id: &str) -> Result<Interaction> {
        self.read(|c| load(c, id, &viewer_of(viewer)))
    }

    /// Every request on a task, oldest first (the thread shows settled ones too).
    pub fn task_interactions(&self, viewer: &Actor, task_id: &str) -> Result<Vec<Interaction>> {
        self.read(|c| {
            query(
                c,
                "i.task_id = ?1 ORDER BY i.created_at, i.rowid",
                &[&task_id],
                &viewer_of(viewer),
            )
        })
    }

    /// Open requests for the Inbox, newest first. Dismissed ones only on request.
    pub fn open_interactions(
        &self,
        viewer: &Actor,
        org_id: &str,
        include_dismissed: bool,
    ) -> Result<Vec<Interaction>> {
        let where_ = if include_dismissed {
            "i.org_id = ?1 AND i.status = 'pending' ORDER BY i.created_at DESC"
        } else {
            "i.org_id = ?1 AND i.status = 'pending' AND i.dismissed_at IS NULL ORDER BY i.created_at DESC"
        };
        self.read(|c| query(c, where_, &[&org_id], &viewer_of(viewer)))
    }

    /// Answer, accept or decline. Settles once.
    pub fn resolve_interaction(
        &self,
        who: Resolver<'_>,
        id: &str,
        response: &Response,
    ) -> Result<ResolvedInteraction> {
        let actor = who.actor();
        self.write(|tx, now| {
            let i = load(tx, id, &who)?;
            if let Err(d) = interactions::resolve_audience(
                who,
                Audience { created_by: &i.created_by, source_run_id: i.source_run_id.as_deref(), addressee: i.addressee.as_ref(), policy: i.resolver_policy },
            ) {
                return Err(d.into_error());
            }
            let normalized = interactions::validate_response(&i.request, response);
            if !i.status.is_open() {
                // Replay: the same resolver sending the same (valid) response.
                if let (Ok(n), Some(saved)) = (&normalized, &i.response) {
                    if n == saved && i.resolved_by.as_ref() == Some(&actor) {
                        return Ok(ResolvedInteraction { wakes: false, applied: false, interaction: i });
                    }
                }
                interactions::check_open(i.status)?;
            }
            let normalized = normalized?;
            let status = normalized.status();
            let body = serde_json::to_string(&normalized).map_err(|e| OrgError::invalid(e.to_string()))?;
            let rows = tx
                .execute(
                    "UPDATE interactions SET status = ?2, response = ?3, outcome = ?2, resolved_by_type = ?4, resolved_by_id = ?5,
                         resolved_at = ?6, dismissed_at = NULL, updated_at = ?6
                     WHERE id = ?1 AND status = 'pending'",
                    params![id, status.as_str(), body, actor.type_str(), actor.id_str(), sql::ts(now)],
                )
                .map_err(sql::err)?;
            if rows == 0 {
                return Err(OrgError::conflict("Someone else settled this request first; reload to see their answer", None));
            }
            let run_id = match who {
                Resolver::Agent { run_id, .. } => run_id,
                _ => None,
            };
            ledger::record(
                tx,
                now,
                Entry::new(&i.org_id, &actor, "interaction.resolved", "interaction", id)
                    .run_opt(run_id)
                    .agent_opt(match &i.created_by {
                        Actor::Agent(a) => Some(a.as_str()),
                        _ => None,
                    })
                    .details(json!({ "taskId": i.task_id, "status": status })),
            )?;
            let wakes = interactions::wakes(i.continuation, status);
            if wakes {
                queue_delivery(tx, now, &i)?;
                unblock_if_nothing_waits(tx, now, &actor, &i.task_id)?;
            }
            Ok(ResolvedInteraction { interaction: load(tx, id, &who)?, applied: true, wakes })
        })
    }

    /// Hide from the Inbox without answering. Board only; the request stays pending.
    pub fn dismiss_interaction(&self, actor: &Actor, id: &str) -> Result<Interaction> {
        self.set_dismissed(actor, id, true)
    }

    /// Bring a dismissed request back, form intact.
    pub fn reopen_interaction(&self, actor: &Actor, id: &str) -> Result<Interaction> {
        self.set_dismissed(actor, id, false)
    }

    fn set_dismissed(&self, actor: &Actor, id: &str, dismiss: bool) -> Result<Interaction> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board can dismiss or reopen a request",
            ));
        }
        let viewer = viewer_of(actor);
        self.write(|tx, now| {
            let i = load(tx, id, &viewer)?;
            interactions::check_open(i.status)?;
            if i.dismissed_at.is_some() == dismiss {
                return Ok(i);
            }
            let text = if dismiss {
                "UPDATE interactions SET dismissed_at = ?2, updated_at = ?2 WHERE id = ?1 AND status = 'pending'"
            } else {
                "UPDATE interactions SET dismissed_at = NULL, updated_at = ?2 WHERE id = ?1 AND status = 'pending'"
            };
            if tx.execute(text, params![id, sql::ts(now)]).map_err(sql::err)? == 0 {
                return Err(OrgError::conflict("This request was settled meanwhile; reload", None));
            }
            let action = if dismiss { "interaction.dismissed" } else { "interaction.reopened" };
            ledger::record(tx, now, Entry::new(&i.org_id, actor, action, "interaction", id).details(json!({ "taskId": i.task_id })))?;
            load(tx, id, &viewer)
        })
    }

    /// Hand the task's undelivered answers to `run_id` (the engine is about
    /// to start it). Guarded, so two runs can't both claim one answer.
    pub fn claim_deliveries(&self, task_id: &str, run_id: &str) -> Result<Vec<Delivery>> {
        self.write(|tx, _now| {
            tx.execute(
                "UPDATE interaction_deliveries SET status = 'claimed', target_run_id = ?2, attempts = attempts + 1
                 WHERE task_id = ?1 AND status = 'pending'",
                params![task_id, run_id],
            )
            .map_err(sql::err)?;
            let claimed = query(
                tx,
                "d.target_run_id = ?1 AND d.status = 'claimed' ORDER BY i.resolved_at, i.rowid",
                &[&run_id],
                &Resolver::System,
            )?;
            Ok(claimed
                .into_iter()
                .map(|i| Delivery { text: i.summary.clone().unwrap_or_default(), headline: i.headline, interaction_id: i.id })
                .collect())
        })
    }

    /// The run's prompt went out: its claimed answers are delivered.
    pub fn confirm_deliveries(&self, run_id: &str) -> Result<usize> {
        self.write(|tx, now| {
            let rows: Vec<(String, String, String)> = {
                let mut stmt = tx
                    .prepare("SELECT interaction_id, org_id, task_id FROM interaction_deliveries WHERE target_run_id = ?1 AND status = 'claimed'")
                    .map_err(sql::err)?;
                let rows = stmt.query_map([run_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            for (interaction_id, org_id, task_id) in &rows {
                tx.execute(
                    "UPDATE interaction_deliveries SET status = 'delivered', delivered_at = ?2 WHERE interaction_id = ?1 AND status = 'claimed'",
                    params![interaction_id, sql::ts(now)],
                )
                .map_err(sql::err)?;
                ledger::record(
                    tx,
                    now,
                    Entry::new(org_id, &Actor::System, "interaction.delivered", "interaction", interaction_id).run(run_id).details(json!({ "taskId": task_id })),
                )?;
            }
            Ok(rows.len())
        })
    }

    /// The run couldn't start: its claimed answers wait for the next one.
    pub fn release_deliveries(&self, run_id: &str) -> Result<()> {
        self.write(|tx, _| {
            tx.execute(
                "UPDATE interaction_deliveries SET status = 'pending', target_run_id = NULL WHERE target_run_id = ?1 AND status = 'claimed'",
                [run_id],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }
}
