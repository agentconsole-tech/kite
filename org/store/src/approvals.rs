//! Approvals (`approvals`, `approval_comments`; feature
//! `questions-and-approvals/governance`). Lifecycle rules come from
//! `org_core::approval_rules`; this module applies them and their side
//! effects in one transaction:
//!
//! - `hire_agent`: approve → the agent goes `pending_approval → paused`;
//!   reject → terminated.
//! - `budget_override_required`: approve → the budget incident is resolved,
//!   the limit is raised to `payload.raiseTo` (micro-dollars) when given,
//!   and agents paused by that incident are resumed if the scope is back
//!   under its limit.
//!
//! Every approval belongs to the Inbox (plan/v2 D4): the engine turns
//! `pending` and `revision_requested` approvals into Inbox items.

use org_core::approval_rules::{self, Applied, Decision};
use org_core::{
    Actor, AgentStatus, Approval, ApprovalStatus, ApprovalType, Id, OrgError, Result, Timestamp,
};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::Serialize;
use serde_json::{json, Value};

use crate::agents::load_agent;
use crate::budgets::resolve_incident_in_tx;
use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

/// A comment on an approval's discussion.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalComment {
    pub id: Id,
    pub approval_id: Id,
    pub author: Actor,
    pub body: String,
    pub created_at: Timestamp,
}

/// Outcome of a decision: the approval, and whether it changed (a repeated
/// identical decision is a no-op, not an error).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decided {
    pub approval: Approval,
    pub applied: bool,
}

pub(crate) fn row_to_approval(r: &Row<'_>) -> rusqlite::Result<Approval> {
    Ok(Approval {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        kind: sql::get_enum(r, "type", ApprovalType::parse)?,
        status: sql::get_enum(r, "status", ApprovalStatus::parse)?,
        requested_by: sql::get_actor(r, "requested_by_type", "requested_by_id")?,
        task_id: r.get("task_id")?,
        payload: sql::get_json(r, "payload")?,
        decision_note: r.get("decision_note")?,
        decided_by: r.get("decided_by")?,
        decided_at: sql::get_ts_opt(r, "decided_at")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

pub(crate) fn load_approval(conn: &Connection, id: &str) -> Result<Approval> {
    conn.query_row(
        "SELECT * FROM approvals WHERE id = ?1",
        [id],
        row_to_approval,
    )
    .optional()
    .map_err(sql::err)?
    .ok_or_else(|| OrgError::not_found("Approval"))
}

/// Create a pending approval inside an existing transaction.
pub(crate) fn insert_approval(
    tx: &Transaction<'_>,
    now: Timestamp,
    org_id: &str,
    requested_by: &Actor,
    kind: ApprovalType,
    task_id: Option<&str>,
    payload: Value,
) -> Result<Approval> {
    let id = sql::new_id();
    tx.execute(
        "INSERT INTO approvals (id, org_id, type, status, requested_by_type, requested_by_id, task_id, payload, created_at, updated_at)
         VALUES (?1, ?2, ?3, 'pending', ?4, ?5, ?6, ?7, ?8, ?8)",
        params![id, org_id, kind.as_str(), requested_by.type_str(), requested_by.id_str(), task_id, payload.to_string(), sql::ts(now)],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(org_id, requested_by, "approval.requested", "approval", &id)
            .details(json!({ "type": kind })),
    )?;
    load_approval(tx, &id)
}

fn set_status(
    tx: &Transaction<'_>,
    now: Timestamp,
    id: &str,
    status: ApprovalStatus,
    decided_by: Option<&str>,
    note: Option<&str>,
) -> Result<()> {
    let decided = !matches!(status, ApprovalStatus::Pending);
    tx.execute(
        "UPDATE approvals SET status = ?2, decided_by = ?3, decision_note = ?4,
             decided_at = CASE WHEN ?5 THEN ?6 ELSE NULL END, updated_at = ?6
         WHERE id = ?1",
        params![id, status.as_str(), decided_by, note, decided, sql::ts(now)],
    )
    .map_err(sql::err)?;
    Ok(())
}

fn apply_side_effects(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    a: &Approval,
    decision: Decision,
) -> Result<()> {
    match a.kind {
        ApprovalType::Plan => crate::plans::apply_plan_decision(tx, now, actor, a, decision)?,
        ApprovalType::HireAgent => {
            let Some(agent_id) = a.payload.get("agentId").and_then(Value::as_str) else {
                return Ok(());
            };
            let agent = load_agent(tx, agent_id)?;
            if agent.status != AgentStatus::PendingApproval {
                return Ok(());
            }
            let (status, action, reason) = match decision {
                Decision::Approve => (
                    AgentStatus::Paused,
                    "agent.hire_approved",
                    Some("New agents start paused"),
                ),
                Decision::Reject => (AgentStatus::Terminated, "agent.hire_rejected", None),
            };
            tx.execute(
                "UPDATE agents SET status = ?2, pause_reason = ?3, paused_at = CASE WHEN ?2 = 'paused' THEN ?4 ELSE NULL END, updated_at = ?4 WHERE id = ?1",
                params![agent_id, status.as_str(), reason, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&a.org_id, actor, action, "agent", agent_id)
                    .agent(agent_id)
                    .details(json!({ "approvalId": a.id })),
            )?;
        }
        ApprovalType::BudgetOverrideRequired if decision == Decision::Approve => {
            if let Some(incident_id) = a.payload.get("incidentId").and_then(Value::as_str) {
                let raise_to = a
                    .payload
                    .get("raiseTo")
                    .and_then(Value::as_i64)
                    .map(org_core::Money);
                resolve_incident_in_tx(tx, now, actor, incident_id, raise_to)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Apply a decision and its side effects inside the caller's transaction.
pub(crate) fn decide_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    id: &str,
    decision: Decision,
    note: Option<&str>,
) -> Result<Decided> {
    let a = load_approval(tx, id)?;
    match approval_rules::decide(a.status, decision, actor)? {
        Applied::Unchanged => Ok(Decided {
            approval: a,
            applied: false,
        }),
        Applied::Changed(status) => {
            set_status(tx, now, id, status, Some(actor.id_str()), note)?;
            ledger::record(
                tx,
                now,
                Entry::new(&a.org_id, actor, "approval.decided", "approval", id)
                    .details(json!({ "type": a.kind, "status": status, "note": note })),
            )?;
            apply_side_effects(tx, now, actor, &a, decision)?;
            Ok(Decided {
                approval: load_approval(tx, id)?,
                applied: true,
            })
        }
    }
}

impl OrgStore {
    /// A request for a Board decision (from an agent, the Board itself, or the system).
    pub fn request_approval(
        &self,
        actor: &Actor,
        org_id: &Id,
        kind: ApprovalType,
        task_id: Option<&str>,
        payload: Value,
    ) -> Result<Approval> {
        if kind == ApprovalType::HireAgent {
            return Err(OrgError::invalid(
                "Hire approvals are created by hiring an agent",
            ));
        }
        self.write(|tx, now| insert_approval(tx, now, org_id, actor, kind, task_id, payload))
    }

    /// One approval.
    pub fn approval(&self, id: &str) -> Result<Approval> {
        self.read(|c| load_approval(c, id))
    }

    /// Newest first; `open_only` = pending and revision requested.
    pub fn approvals(&self, org_id: &str, open_only: bool) -> Result<Vec<Approval>> {
        self.read(|c| {
            let sql_text = if open_only {
                "SELECT * FROM approvals WHERE org_id = ?1 AND status IN ('pending', 'revision_requested') ORDER BY created_at DESC"
            } else {
                "SELECT * FROM approvals WHERE org_id = ?1 ORDER BY created_at DESC"
            };
            let mut stmt = c.prepare(sql_text).map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_approval).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Board decision with its side effects (activate a hire, resume after a budget
    /// override). Repeating the same decision is a replay.
    pub fn decide_approval(
        &self,
        actor: &Actor,
        id: &Id,
        decision: Decision,
        note: Option<&str>,
    ) -> Result<Decided> {
        self.write(|tx, now| decide_in_tx(tx, now, actor, id, decision, note))
    }

    /// The Board asks the requester to revise.
    pub fn request_revision(&self, actor: &Actor, id: &Id, note: Option<&str>) -> Result<Approval> {
        self.write(|tx, now| {
            let a = load_approval(tx, id)?;
            let status = approval_rules::request_revision(a.status, actor)?;
            set_status(tx, now, id, status, Some(actor.id_str()), note)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    &a.org_id,
                    actor,
                    "approval.revision_requested",
                    "approval",
                    id,
                )
                .details(json!({ "note": note })),
            )?;
            load_approval(tx, id)
        })
    }

    /// The requester sends a revised request; `payload` replaces the old one when given.
    pub fn resubmit_approval(
        &self,
        actor: &Actor,
        id: &Id,
        payload: Option<Value>,
    ) -> Result<Approval> {
        self.write(|tx, now| {
            let a = load_approval(tx, id)?;
            if actor != &a.requested_by && !actor.is_human() {
                return Err(OrgError::forbidden("Only the requester or the Board can resubmit this approval"));
            }
            let status = approval_rules::resubmit(a.status)?;
            let payload = payload.unwrap_or(a.payload.clone());
            tx.execute(
                "UPDATE approvals SET status = ?2, payload = ?3, decided_by = NULL, decision_note = NULL, decided_at = NULL, updated_at = ?4 WHERE id = ?1",
                params![id, status.as_str(), payload.to_string(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&a.org_id, actor, "approval.resubmitted", "approval", id))?;
            load_approval(tx, id)
        })
    }

    /// Withdraw an open approval without a decision. Idempotent.
    pub fn cancel_approval(
        &self,
        actor: &Actor,
        id: &Id,
        reason: Option<&str>,
    ) -> Result<Approval> {
        self.write(|tx, now| {
            let a = load_approval(tx, id)?;
            if actor != &a.requested_by && !actor.is_human() && *actor != Actor::System {
                return Err(OrgError::forbidden(
                    "Only the requester or the Board can withdraw this approval",
                ));
            }
            if let Applied::Changed(status) = approval_rules::cancel(a.status) {
                set_status(tx, now, id, status, None, reason)?;
                ledger::record(
                    tx,
                    now,
                    Entry::new(&a.org_id, actor, "approval.cancelled", "approval", id)
                        .details(json!({ "reason": reason })),
                )?;
            }
            load_approval(tx, id)
        })
    }

    /// Add to an approval's discussion.
    pub fn comment_on_approval(
        &self,
        actor: &Actor,
        approval_id: &Id,
        body: &str,
    ) -> Result<ApprovalComment> {
        let body = body.trim();
        if body.is_empty() {
            return Err(OrgError::invalid("A comment can't be empty"));
        }
        self.write(|tx, now| {
            let a = load_approval(tx, approval_id)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO approval_comments (id, org_id, approval_id, author_type, author_id, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, a.org_id, approval_id, actor.type_str(), actor.id_str(), body, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&a.org_id, actor, "approval.commented", "approval", approval_id))?;
            Ok(ApprovalComment { id, approval_id: approval_id.clone(), author: actor.clone(), body: body.to_string(), created_at: now })
        })
    }

    /// An approval's discussion, oldest first.
    pub fn approval_comments(&self, approval_id: &str) -> Result<Vec<ApprovalComment>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM approval_comments WHERE approval_id = ?1 ORDER BY created_at, rowid")
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([approval_id], |r| {
                    Ok(ApprovalComment {
                        id: r.get("id")?,
                        approval_id: r.get("approval_id")?,
                        author: sql::get_actor(r, "author_type", "author_id")?,
                        body: r.get("body")?,
                        created_at: sql::get_ts(r, "created_at")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
