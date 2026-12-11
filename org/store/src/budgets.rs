//! Costs and budgets (`cost_events`, `budget_policies`,
//! `budget_incidents`; features `budgets-costs/*`; SPEC §6). Rules come from
//! `org_core::budget`.
//!
//! - **Scopes.** A cost counts against its org, its agent, and its task's
//!   project. Each scope can have one policy: a monthly UTC limit, a warn
//!   percentage and a hard-stop flag. Spend is summed from `cost_events` for
//!   the current window, so there are no counters to drift.
//! - **Recording a cost** opens an incident for each threshold it crosses
//!   (once per threshold per window). A hard stop also opens a
//!   `budget_override_required` approval and pauses the scope's agents in
//!   the same transaction: the incurring agent for agent and project
//!   budgets, every active agent for an org budget. Running agents come back
//!   in [`CostOutcome::agents_to_stop`](crate::budgets::CostOutcome::agents_to_stop) so the engine stops their process.
//! - **Admission** reserves a run's estimate before it starts
//!   (`runs.reserved_micros`) and refuses runs that would pass a hard limit.
//! - **Resolving** an incident (directly or by approving the override)
//!   can raise the limit and resumes agents it paused once the scope is back
//!   under its limit.

use org_core::agent_rules::PauseEffect;
use org_core::budget::{self, Admission, BudgetState, Limit, DEFAULT_WARN_PERCENT};
use org_core::{
    Actor, ApprovalType, BudgetIncident, BudgetPolicy, BudgetScope, BudgetThreshold, CostEvent, Id,
    IncidentStatus, Money, OrgError, Result, Timestamp,
};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::{load_agent, pause_in_tx};
use crate::approvals::insert_approval;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::tasks::load_task;
use crate::work::load_project;
use crate::OrgStore;

/// Marks agents paused by a budget, so resolving it resumes only those.
pub const BUDGET_PAUSE_REASON: &str = "Budget limit reached";

/// One turn's cost as reported by the runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewCost {
    pub agent_id: Id,
    #[serde(default)]
    pub run_id: Option<Id>,
    #[serde(default)]
    pub task_id: Option<Id>,
    pub provider: String,
    pub model: String,
    /// `false` when tokens were reported without a price.
    #[serde(default = "yes")]
    pub priced: bool,
    /// How it's paid; `None` = API.
    #[serde(default)]
    pub billing: Option<org_core::budget::Billing>,
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default)]
    pub output_tokens: i64,
    pub cost: Money,
}

fn yes() -> bool {
    true
}

/// What recording a cost caused.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostOutcome {
    pub event: CostEvent,
    pub incidents: Vec<BudgetIncident>,
    /// Agents that were running when a hard stop paused them.
    pub agents_to_stop: Vec<Id>,
}

/// A budget policy with this month's spend and reservations.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetLine {
    pub policy: BudgetPolicy,
    pub spent: Money,
    pub reserved: Money,
    pub state: BudgetState,
}

/// What the Board sets on a budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetInput {
    pub amount: Money,
    #[serde(default)]
    pub warn_percent: Option<u8>,
    #[serde(default)]
    pub hard_stop: Option<bool>,
}

/// Spend grouped by one dimension, for Ledger → Spend.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendRow {
    pub key: Option<String>,
    pub cost: Money,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub events: i64,
}

fn row_to_policy(r: &Row<'_>) -> rusqlite::Result<BudgetPolicy> {
    Ok(BudgetPolicy {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        scope: sql::get_enum(r, "scope", BudgetScope::parse)?,
        scope_id: r.get("scope_id")?,
        amount: sql::get_money(r, "amount_micros")?,
        warn_percent: r.get::<_, i64>("warn_percent")? as u8,
        hard_stop: sql::get_bool(r, "hard_stop")?,
        active: sql::get_bool(r, "active")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

fn row_to_incident(r: &Row<'_>) -> rusqlite::Result<BudgetIncident> {
    Ok(BudgetIncident {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        policy_id: r.get("policy_id")?,
        scope: sql::get_enum(r, "scope", BudgetScope::parse)?,
        scope_id: r.get("scope_id")?,
        threshold: sql::get_enum(r, "threshold", BudgetThreshold::parse)?,
        window_start: sql::get_ts(r, "window_start")?,
        window_end: sql::get_ts(r, "window_end")?,
        amount_limit: sql::get_money(r, "amount_limit_micros")?,
        amount_observed: sql::get_money(r, "amount_observed_micros")?,
        status: sql::get_enum(r, "status", IncidentStatus::parse)?,
        approval_id: r.get("approval_id")?,
        resolved_at: sql::get_ts_opt(r, "resolved_at")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn limit_of(p: &BudgetPolicy) -> Limit {
    Limit {
        amount: p.amount,
        warn_percent: p.warn_percent,
        hard_stop: p.hard_stop,
    }
}

fn scope_column(scope: BudgetScope) -> &'static str {
    match scope {
        BudgetScope::Org => "org_id",
        BudgetScope::Agent => "agent_id",
        BudgetScope::Project => "project_id",
    }
}

fn spend_in_window(
    conn: &Connection,
    scope: BudgetScope,
    scope_id: &str,
    start: Timestamp,
    end: Timestamp,
) -> Result<Money> {
    let col = scope_column(scope);
    conn.query_row(
        &format!("SELECT COALESCE(SUM(cost_micros), 0) FROM cost_events WHERE {col} = ?1 AND occurred_at >= ?2 AND occurred_at < ?3"),
        params![scope_id, sql::ts(start), sql::ts(end)],
        |r| Ok(Money(r.get(0)?)),
    )
    .map_err(sql::err)
}

/// Estimates held by runs that are queued or running in this scope.
fn reserved_in_scope(conn: &Connection, scope: BudgetScope, scope_id: &str) -> Result<Money> {
    let text = match scope {
        BudgetScope::Org => "SELECT COALESCE(SUM(reserved_micros), 0) FROM runs WHERE org_id = ?1 AND status IN ('queued', 'running')",
        BudgetScope::Agent => "SELECT COALESCE(SUM(reserved_micros), 0) FROM runs WHERE agent_id = ?1 AND status IN ('queued', 'running')",
        BudgetScope::Project => {
            "SELECT COALESCE(SUM(r.reserved_micros), 0) FROM runs r JOIN tasks t ON t.id = r.task_id
             WHERE t.project_id = ?1 AND r.status IN ('queued', 'running')"
        }
    };
    conn.query_row(text, [scope_id], |r| Ok(Money(r.get(0)?)))
        .map_err(sql::err)
}

fn active_policy(
    conn: &Connection,
    org_id: &str,
    scope: BudgetScope,
    scope_id: &str,
) -> Result<Option<BudgetPolicy>> {
    conn.query_row(
        "SELECT * FROM budget_policies WHERE org_id = ?1 AND scope = ?2 AND scope_id = ?3 AND active = 1",
        params![org_id, scope.as_str(), scope_id],
        row_to_policy,
    )
    .optional()
    .map_err(sql::err)
}

/// The policies a cost or run in (org, agent, project) falls under.
fn applicable_policies(
    conn: &Connection,
    org_id: &str,
    agent_id: &str,
    project_id: Option<&str>,
) -> Result<Vec<BudgetPolicy>> {
    let mut out = Vec::new();
    for (scope, id) in [
        (BudgetScope::Org, Some(org_id)),
        (BudgetScope::Agent, Some(agent_id)),
        (BudgetScope::Project, project_id),
    ] {
        if let Some(id) = id {
            if let Some(p) = active_policy(conn, org_id, scope, id)? {
                out.push(p);
            }
        }
    }
    Ok(out)
}

/// The most restrictive admission across every applicable policy.
pub(crate) fn admission_in_tx(
    conn: &Connection,
    now: Timestamp,
    org_id: &str,
    agent_id: &str,
    project_id: Option<&str>,
    estimate: Money,
) -> Result<(Admission, Option<BudgetPolicy>)> {
    let (start, end) = budget::month_window(now);
    let mut worst = (Admission::Allowed, None);
    for p in applicable_policies(conn, org_id, agent_id, project_id)? {
        let spent = spend_in_window(conn, p.scope, &p.scope_id, start, end)?;
        let reserved = reserved_in_scope(conn, p.scope, &p.scope_id)?;
        let a = budget::admit(&limit_of(&p), spent, reserved, estimate);
        let rank = |a: &Admission| match a {
            Admission::Allowed => 0,
            Admission::AllowedNearLimit => 1,
            Admission::Blocked { .. } => 2,
        };
        if rank(&a) > rank(&worst.0) {
            worst = (a, Some(p));
        }
    }
    Ok(worst)
}

fn scope_name(conn: &Connection, scope: BudgetScope, scope_id: &str) -> Result<String> {
    Ok(match scope {
        BudgetScope::Org => load_org(conn, scope_id)?.name,
        BudgetScope::Agent => load_agent(conn, scope_id)?.name,
        BudgetScope::Project => load_project(conn, scope_id)?.name,
    })
}

/// Agents a hard stop pauses (see module doc).
fn agents_in_scope(conn: &Connection, p: &BudgetPolicy, incurring_agent: &str) -> Result<Vec<Id>> {
    if p.scope != BudgetScope::Org {
        return Ok(vec![incurring_agent.to_string()]);
    }
    let mut stmt = conn
        .prepare(
            "SELECT id FROM agents WHERE org_id = ?1 AND status IN ('idle', 'running', 'error')",
        )
        .map_err(sql::err)?;
    let ids = stmt
        .query_map([&p.org_id], |r| r.get(0))
        .map_err(sql::err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql::err)?;
    Ok(ids)
}

impl OrgStore {
    /// Create or replace the policy for one scope (Board only).
    pub fn set_budget(
        &self,
        actor: &Actor,
        org_id: &Id,
        scope: BudgetScope,
        scope_id: &Id,
        input: BudgetInput,
    ) -> Result<BudgetPolicy> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board sets budgets"));
        }
        if input.amount.micros() < 0 {
            return Err(OrgError::invalid("A budget can't be negative"));
        }
        let warn = input.warn_percent.unwrap_or(DEFAULT_WARN_PERCENT);
        if !(1..=100).contains(&warn) {
            return Err(OrgError::invalid(
                "The warning level is a percentage from 1 to 100",
            ));
        }
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            let owner_org = match scope {
                BudgetScope::Org => org_id.clone(),
                BudgetScope::Agent => load_agent(tx, scope_id)?.org_id,
                BudgetScope::Project => load_project(tx, scope_id)?.org_id,
            };
            if owner_org != *org_id || (scope == BudgetScope::Org && scope_id != org_id) {
                return Err(OrgError::invalid("That budget scope belongs to another org"));
            }
            tx.execute(
                "INSERT INTO budget_policies (id, org_id, scope, scope_id, amount_micros, warn_percent, hard_stop, active, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?8)
                 ON CONFLICT (org_id, scope, scope_id) DO UPDATE SET
                     amount_micros = excluded.amount_micros, warn_percent = excluded.warn_percent,
                     hard_stop = excluded.hard_stop, active = 1, updated_at = excluded.updated_at",
                params![sql::new_id(), org_id, scope.as_str(), scope_id, input.amount.micros(), warn as i64, input.hard_stop.unwrap_or(true) as i64, sql::ts(now)],
            )
            .map_err(sql::err)?;
            let p = active_policy(tx, org_id, scope, scope_id)?.ok_or_else(|| OrgError::storage("budget policy vanished"))?;
            ledger::record(
                tx,
                now,
                Entry::new(org_id, actor, "budget.set", "budget_policy", &p.id)
                    .details(json!({ "scope": scope, "scopeId": scope_id, "amount": p.amount, "warnPercent": p.warn_percent, "hardStop": p.hard_stop })),
            )?;
            Ok(p)
        })
    }

    /// Record spend and apply budget consequences (see module doc).
    pub fn record_cost(&self, actor: &Actor, new: NewCost) -> Result<CostOutcome> {
        if new.cost.micros() < 0 || new.input_tokens < 0 || new.output_tokens < 0 {
            return Err(OrgError::invalid(
                "Costs and token counts can't be negative",
            ));
        }
        self.write(|tx, now| {
            let agent = load_agent(tx, &new.agent_id)?;
            let task = new.task_id.as_deref().map(|t| load_task(tx, t)).transpose()?;
            if task.as_ref().is_some_and(|t| t.org_id != agent.org_id) {
                return Err(OrgError::invalid("That task belongs to another org"));
            }
            let project_id = task.as_ref().and_then(|t| t.project_id.clone());
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO cost_events (id, org_id, agent_id, run_id, task_id, project_id, goal_id, billing_code, provider, model, priced,
                                          input_tokens, output_tokens, cost_micros, occurred_at, billing)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    id,
                    agent.org_id,
                    agent.id,
                    new.run_id,
                    new.task_id,
                    project_id,
                    task.as_ref().and_then(|t| t.goal_id.clone()),
                    task.as_ref().and_then(|t| t.billing_code.clone()),
                    new.provider,
                    new.model,
                    new.priced as i64,
                    new.input_tokens,
                    new.output_tokens,
                    new.cost.micros(),
                    sql::ts(now),
                    new.billing.unwrap_or(org_core::budget::Billing::Api).as_str(),
                ],
            )
            .map_err(sql::err)?;
            if let Some(run_id) = &new.run_id {
                tx.execute(
                    "UPDATE runs SET cost_micros = cost_micros + ?2, input_tokens = input_tokens + ?3, output_tokens = output_tokens + ?4 WHERE id = ?1",
                    params![run_id, new.cost.micros(), new.input_tokens, new.output_tokens],
                )
                .map_err(sql::err)?;
            }
            ledger::record(
                tx,
                now,
                Entry::new(&agent.org_id, actor, "cost.recorded", "cost_event", &id)
                    .agent(&agent.id)
                    .run_opt(new.run_id.as_deref())
                    .details(json!({ "cost": new.cost, "model": new.model, "inputTokens": new.input_tokens, "outputTokens": new.output_tokens })),
            )?;

            let (start, end) = budget::month_window(now);
            let mut incidents = Vec::new();
            let mut agents_to_stop = Vec::new();
            for p in applicable_policies(tx, &agent.org_id, &agent.id, project_id.as_deref())? {
                let after = spend_in_window(tx, p.scope, &p.scope_id, start, end)?;
                let before = Money(after.micros() - new.cost.micros());
                for threshold in budget::crossed(&limit_of(&p), before, after) {
                    let incident_id = sql::new_id();
                    let inserted = tx
                        .execute(
                            "INSERT OR IGNORE INTO budget_incidents (id, org_id, policy_id, scope, scope_id, threshold, window_start, window_end,
                                                                  amount_limit_micros, amount_observed_micros, status, created_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'open', ?11)",
                            params![
                                incident_id,
                                p.org_id,
                                p.id,
                                p.scope.as_str(),
                                p.scope_id,
                                threshold.as_str(),
                                sql::ts(start),
                                sql::ts(end),
                                p.amount.micros(),
                                after.micros(),
                                sql::ts(now),
                            ],
                        )
                        .map_err(sql::err)?;
                    if inserted == 0 {
                        continue;
                    }
                    let name = scope_name(tx, p.scope, &p.scope_id)?;
                    ledger::record(
                        tx,
                        now,
                        Entry::new(&p.org_id, &Actor::System, "budget.incident_opened", "budget_incident", &incident_id)
                            .agent(&agent.id)
                            .details(json!({ "threshold": threshold, "scope": p.scope, "name": name, "limit": p.amount, "observed": after })),
                    )?;
                    if threshold == BudgetThreshold::HardStop && p.hard_stop {
                        let approval = insert_approval(
                            tx,
                            now,
                            &p.org_id,
                            &Actor::System,
                            ApprovalType::BudgetOverrideRequired,
                            new.task_id.as_deref(),
                            json!({ "incidentId": incident_id, "scope": p.scope, "scopeId": p.scope_id, "name": name, "limit": p.amount, "observed": after }),
                        )?;
                        tx.execute("UPDATE budget_incidents SET approval_id = ?2 WHERE id = ?1", params![incident_id, approval.id]).map_err(sql::err)?;
                        for agent_id in agents_in_scope(tx, &p, &agent.id)? {
                            if pause_in_tx(tx, now, &Actor::System, &agent_id, BUDGET_PAUSE_REASON)? == PauseEffect::CancelRunThenPause
                                && !agents_to_stop.contains(&agent_id)
                            {
                                agents_to_stop.push(agent_id);
                            }
                        }
                    }
                    incidents.push(load_incident(tx, &incident_id)?);
                }
            }
            let event = tx.query_row("SELECT * FROM cost_events WHERE id = ?1", [&id], row_to_cost).map_err(sql::err)?;
            Ok(CostOutcome { event, incidents, agents_to_stop })
        })
    }

    /// Every active policy in the org with this month's spend and state.
    pub fn budget_overview(&self, org_id: &str) -> Result<Vec<BudgetLine>> {
        let now = self.now();
        self.read(|c| {
            let (start, end) = budget::month_window(now);
            let mut stmt = c
                .prepare("SELECT * FROM budget_policies WHERE org_id = ?1 AND active = 1 ORDER BY scope = 'org' DESC, scope, created_at")
                .map_err(sql::err)?;
            let policies: Vec<BudgetPolicy> =
                stmt.query_map([org_id], row_to_policy).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            policies
                .into_iter()
                .map(|p| {
                    let spent = spend_in_window(c, p.scope, &p.scope_id, start, end)?;
                    let reserved = reserved_in_scope(c, p.scope, &p.scope_id)?;
                    let state = budget::evaluate(&limit_of(&p), spent);
                    Ok(BudgetLine { policy: p, spent, reserved, state })
                })
                .collect()
        })
    }

    /// Budget incidents, newest first (only unresolved ones with `open_only`).
    pub fn budget_incidents(&self, org_id: &str, open_only: bool) -> Result<Vec<BudgetIncident>> {
        self.read(|c| {
            let text = if open_only {
                "SELECT * FROM budget_incidents WHERE org_id = ?1 AND status = 'open' ORDER BY created_at DESC"
            } else {
                "SELECT * FROM budget_incidents WHERE org_id = ?1 ORDER BY created_at DESC"
            };
            let mut stmt = c.prepare(text).map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_incident).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Board resolves an incident, optionally raising the limit.
    pub fn resolve_budget_incident(
        &self,
        actor: &Actor,
        incident_id: &Id,
        raise_to: Option<Money>,
    ) -> Result<BudgetIncident> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board resolves budget incidents",
            ));
        }
        self.write(|tx, now| {
            resolve_incident_in_tx(tx, now, actor, incident_id, raise_to)?;
            load_incident(tx, incident_id)
        })
    }

    /// Spend this month grouped by `agent`, `project`, `task`, `model`, `goal`,
    /// `code` (the task's billing code, inherited by subtasks; `None` = no code)
    /// or `billing` (`api` vs `subscription`). Biggest first.
    pub fn spend_by(&self, org_id: &str, dimension: &str) -> Result<Vec<SpendRow>> {
        let col = match dimension {
            "agent" => "agent_id",
            "project" => "project_id",
            "model" => "model",
            "goal" => "goal_id",
            "task" => "task_id",
            "code" => "billing_code",
            // `api` vs `subscription` (`org_core::budget::Billing`).
            "billing" => "billing",
            other => return Err(OrgError::invalid(format!("Can't group spend by {other}"))),
        };
        let (start, end) = budget::month_window(self.now());
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!(
                    "SELECT {col} AS k, SUM(cost_micros), SUM(input_tokens), SUM(output_tokens), COUNT(*) FROM cost_events
                     WHERE org_id = ?1 AND occurred_at >= ?2 AND occurred_at < ?3 GROUP BY {col} ORDER BY SUM(cost_micros) DESC"
                ))
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(params![org_id, sql::ts(start), sql::ts(end)], |r| {
                    Ok(SpendRow { key: r.get(0)?, cost: Money(r.get(1)?), input_tokens: r.get(2)?, output_tokens: r.get(3)?, events: r.get(4)? })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}

fn row_to_cost(r: &Row<'_>) -> rusqlite::Result<CostEvent> {
    Ok(CostEvent {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        agent_id: r.get("agent_id")?,
        run_id: r.get("run_id")?,
        task_id: r.get("task_id")?,
        project_id: r.get("project_id")?,
        goal_id: r.get("goal_id")?,
        billing_code: r.get("billing_code")?,
        provider: r.get("provider")?,
        model: r.get("model")?,
        priced: sql::get_bool(r, "priced")?,
        input_tokens: r.get("input_tokens")?,
        output_tokens: r.get("output_tokens")?,
        cost: sql::get_money(r, "cost_micros")?,
        occurred_at: sql::get_ts(r, "occurred_at")?,
    })
}

fn load_incident(conn: &Connection, id: &str) -> Result<BudgetIncident> {
    conn.query_row(
        "SELECT * FROM budget_incidents WHERE id = ?1",
        [id],
        row_to_incident,
    )
    .optional()
    .map_err(sql::err)?
    .ok_or_else(|| OrgError::not_found("Budget incident"))
}

/// Resolve, raise the limit if asked, and resume agents this budget paused
/// once the scope is back under its limit. Idempotent.
pub(crate) fn resolve_incident_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    incident_id: &str,
    raise_to: Option<Money>,
) -> Result<()> {
    let inc = load_incident(tx, incident_id)?;
    if inc.status == IncidentStatus::Resolved {
        return Ok(());
    }
    if let Some(amount) = raise_to {
        if amount <= inc.amount_limit {
            return Err(OrgError::invalid(format!(
                "Raise the limit above {}",
                inc.amount_limit
            )));
        }
        tx.execute(
            "UPDATE budget_policies SET amount_micros = ?2, updated_at = ?3 WHERE id = ?1",
            params![inc.policy_id, amount.micros(), sql::ts(now)],
        )
        .map_err(sql::err)?;
    }
    tx.execute(
        "UPDATE budget_incidents SET status = 'resolved', resolved_at = ?2 WHERE id = ?1",
        params![incident_id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(
            &inc.org_id,
            actor,
            "budget.incident_resolved",
            "budget_incident",
            incident_id,
        )
        .details(json!({ "raisedTo": raise_to })),
    )?;

    let policy = tx
        .query_row(
            "SELECT * FROM budget_policies WHERE id = ?1",
            [&inc.policy_id],
            row_to_policy,
        )
        .map_err(sql::err)?;
    let (start, end) = budget::month_window(now);
    let spent = spend_in_window(tx, policy.scope, &policy.scope_id, start, end)?;
    if matches!(
        budget::evaluate(&limit_of(&policy), spent),
        BudgetState::Exceeded { .. }
    ) {
        return Ok(());
    }
    let paused: Vec<String> = {
        let text = match policy.scope {
            BudgetScope::Org => "SELECT id FROM agents WHERE org_id = ?1 AND status = 'paused' AND pause_reason = ?2",
            _ => "SELECT id FROM agents WHERE id = ?1 AND status = 'paused' AND pause_reason = ?2",
        };
        let scope_key = if policy.scope == BudgetScope::Project {
            None
        } else {
            Some(policy.scope_id.clone())
        };
        match scope_key {
            Some(k) => {
                let mut stmt = tx.prepare(text).map_err(sql::err)?;
                let ids = stmt
                    .query_map(params![k, BUDGET_PAUSE_REASON], |r| r.get(0))
                    .map_err(sql::err)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(sql::err)?;
                ids
            }
            // Project budgets paused whichever agent incurred the spend; resume
            // agents paused for budget that have work in this project.
            None => {
                let mut stmt = tx
                    .prepare(
                        "SELECT DISTINCT a.id FROM agents a JOIN tasks t ON t.assignee_agent_id = a.id
                         WHERE t.project_id = ?1 AND a.status = 'paused' AND a.pause_reason = ?2",
                    )
                    .map_err(sql::err)?;
                let ids = stmt
                    .query_map(params![policy.scope_id, BUDGET_PAUSE_REASON], |r| r.get(0))
                    .map_err(sql::err)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(sql::err)?;
                ids
            }
        }
    };
    for agent_id in paused {
        tx.execute(
            "UPDATE agents SET status = 'idle', pause_reason = NULL, paused_at = NULL, updated_at = ?2 WHERE id = ?1",
            params![agent_id, sql::ts(now)],
        )
        .map_err(sql::err)?;
        ledger::record(
            tx,
            now,
            Entry::new(&inc.org_id, actor, "agent.resumed", "agent", &agent_id)
                .agent(&agent_id)
                .details(json!({ "reason": "Budget incident resolved" })),
        )?;
    }
    Ok(())
}

/// An unpriced cost (tokens without a price) whose run can be looked up again.
#[derive(Debug, Clone, PartialEq)]
pub struct UnpricedCost {
    pub cost_id: Id,
    pub agent_id: Id,
    pub run_id: Id,
    pub task_id: Option<Id>,
    pub chat_id: Id,
    pub provider: String,
    pub model: String,
    pub billing: org_core::budget::Billing,
}

impl OrgStore {
    /// An org's unpriced costs not yet recovered, with their run's chat.
    pub fn unpriced_costs(&self, org_id: &str) -> Result<Vec<UnpricedCost>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT e.id, e.agent_id, e.run_id, e.task_id, r.chat_id, e.provider, e.model, e.billing FROM cost_events e JOIN runs r ON r.id = e.run_id
                     WHERE e.org_id = ?1 AND e.priced = 0 AND e.recovered_at IS NULL AND r.chat_id IS NOT NULL ORDER BY e.occurred_at",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([org_id], |r| {
                    Ok(UnpricedCost {
                        cost_id: r.get(0)?,
                        agent_id: r.get(1)?,
                        run_id: r.get(2)?,
                        task_id: r.get(3)?,
                        chat_id: r.get(4)?,
                        provider: r.get(5)?,
                        model: r.get(6)?,
                        billing: sql::get_enum(r, "billing", org_core::budget::Billing::parse)?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Mark an unpriced cost as recovered (its price was recorded as a new event), with a Ledger entry.
    pub fn mark_cost_recovered(&self, actor: &Actor, cost_id: &Id, recovered: Money) -> Result<()> {
        self.write(|tx, now| {
            let org_id: String = tx
                .query_row(
                    "SELECT org_id FROM cost_events WHERE id = ?1",
                    [cost_id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            tx.execute(
                "UPDATE cost_events SET recovered_at = ?2 WHERE id = ?1 AND recovered_at IS NULL",
                params![cost_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&org_id, actor, "cost.recovered", "cost", cost_id)
                    .details(serde_json::json!({ "cost": recovered })),
            )?;
            Ok(())
        })
    }
}
