//! Runs (`heartbeat_runs`; features `runs-adapters/runs`,
//! `activity/runs`). A run is one wake of one agent, usually on one task.
//! Its transcript lives in an `agent-store` chat (`chat_id`).
//!
//! - **Queue** ([`OrgStore::queue_run`]) admits the run against every
//!   budget it falls under and reserves its estimate; a run that would pass
//!   a hard limit isn't created, and the refusal is in the Ledger.
//! - **Start / finish** move the run and its agent together in one
//!   transaction: the agent is `running` while any run of it runs, then
//!   `idle`, or `error` if the run failed. An agent paused mid-run stays
//!   paused. Finishing releases the reservation; costs arrive separately
//!   through `record_cost`.

use org_core::budget::Admission;
use org_core::{
    Actor, AgentStatus, Id, Money, OrgError, Result, Run, RunSource, RunStatus, Timestamp,
};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::load_agent;
use crate::budgets::admission_in_tx;
use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::load_task;
use crate::OrgStore;

/// What queuing a run takes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRun {
    pub agent_id: Id,
    #[serde(default)]
    pub task_id: Option<Id>,
    pub source: RunSource,
    /// Expected cost, reserved against budgets until the run finishes.
    #[serde(default)]
    pub estimate: Money,
}

/// What queuing did: the run, or why the budget refused it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedRun {
    /// `None` when the budget refused it.
    pub run: Option<Run>,
    pub admission: Admission,
    /// Plain-language reason when refused or near the limit.
    pub note: Option<String>,
}

/// Filters for run lists.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RunQuery {
    pub org_id: Id,
    pub agent_id: Option<Id>,
    pub task_id: Option<Id>,
    pub statuses: Vec<RunStatus>,
    pub before: Option<Timestamp>,
    pub limit: Option<u32>,
}

pub(crate) fn row_to_run(r: &Row<'_>) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        agent_id: r.get("agent_id")?,
        task_id: r.get("task_id")?,
        source: sql::get_enum(r, "source", RunSource::parse)?,
        status: sql::get_enum(r, "status", RunStatus::parse)?,
        chat_id: r.get("chat_id")?,
        error: r.get("error")?,
        cost: sql::get_money(r, "cost_micros")?,
        input_tokens: r.get("input_tokens")?,
        output_tokens: r.get("output_tokens")?,
        started_at: sql::get_ts_opt(r, "started_at")?,
        finished_at: sql::get_ts_opt(r, "finished_at")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

pub(crate) fn load_run(conn: &Connection, id: &str) -> Result<Run> {
    conn.query_row("SELECT * FROM runs WHERE id = ?1", [id], row_to_run)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Run"))
}

impl OrgStore {
    /// Queue a run if the budgets admit it, reserving its estimate.
    pub fn queue_run(&self, actor: &Actor, new: NewRun) -> Result<QueuedRun> {
        if new.estimate.micros() < 0 {
            return Err(OrgError::invalid("An estimate can't be negative"));
        }
        self.write(|tx, now| {
            let agent = load_agent(tx, &new.agent_id)?;
            match agent.status {
                AgentStatus::Idle | AgentStatus::Running => {}
                AgentStatus::Paused => return Err(OrgError::invalid(format!("{} is paused; resume it to start work", agent.name))),
                AgentStatus::Error => return Err(OrgError::invalid(format!("{} is in an error state; check its last run", agent.name))),
                AgentStatus::PendingApproval => return Err(OrgError::invalid(format!("{} is waiting for hire approval", agent.name))),
                AgentStatus::Terminated => return Err(OrgError::invalid(format!("{} was terminated", agent.name))),
            }
            let task = new.task_id.as_deref().map(|t| load_task(tx, t)).transpose()?;
            if task.as_ref().is_some_and(|t| t.org_id != agent.org_id) {
                return Err(OrgError::invalid("That task belongs to another org"));
            }
            // One live run per task (also a partial unique index, v47).
            if let Some(t) = &task {
                let live: Option<String> = tx
                    .query_row("SELECT id FROM runs WHERE task_id = ?1 AND status IN ('queued', 'running') LIMIT 1", [&t.id], |r| r.get(0))
                    .optional()
                    .map_err(sql::err)?;
                if let Some(holder) = live {
                    return Err(OrgError::conflict(format!("{} already has a run in progress ({holder})", t.identifier), t.assignee_agent_id.clone()));
                }
            }
            let project_id = task.as_ref().and_then(|t| t.project_id.clone());
            let (admission, policy) = admission_in_tx(tx, now, &agent.org_id, &agent.id, project_id.as_deref(), new.estimate)?;
            if let Admission::Blocked { limit, committed } = admission {
                let note = format!(
                    "Not started: {}'s budget of {limit} would be exceeded ({committed} already spent or reserved)",
                    policy.as_ref().map(|p| p.scope.as_str()).unwrap_or("a")
                );
                ledger::record(
                    tx,
                    now,
                    Entry::new(&agent.org_id, actor, "run.blocked_by_budget", "agent", &agent.id)
                        .agent(&agent.id)
                        .details(json!({ "taskId": new.task_id, "estimate": new.estimate, "limit": limit, "committed": committed })),
                )?;
                return Ok(QueuedRun { run: None, admission, note: Some(note) });
            }
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO runs (id, org_id, agent_id, task_id, source, status, reserved_micros, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 'queued', ?6, ?7)",
                params![id, agent.org_id, agent.id, new.task_id, new.source.as_str(), new.estimate.micros(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&agent.org_id, actor, "run.queued", "run", &id).agent(&agent.id).run(&id).details(json!({ "taskId": new.task_id, "source": new.source })),
            )?;
            let note = (admission == Admission::AllowedNearLimit).then(|| "This run brings spend close to the budget limit".to_string());
            Ok(QueuedRun { run: Some(load_run(tx, &id)?), admission, note })
        })
    }

    /// The process started; `chat_id` is its transcript in `agent-store`.
    pub fn start_run(&self, run_id: &Id, chat_id: Option<&str>) -> Result<Run> {
        self.write(|tx, now| {
            let run = load_run(tx, run_id)?;
            if run.status != RunStatus::Queued {
                return Err(OrgError::conflict(format!("This run is already {}", run.status), None));
            }
            let agent = load_agent(tx, &run.agent_id)?;
            if !matches!(agent.status, AgentStatus::Idle | AgentStatus::Running) {
                return Err(OrgError::invalid(format!("{} is {} and can't start a run", agent.name, agent.status)));
            }
            tx.execute(
                "UPDATE runs SET status = 'running', chat_id = COALESCE(?2, chat_id), started_at = ?3 WHERE id = ?1",
                params![run_id, chat_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            tx.execute("UPDATE agents SET status = 'running', last_run_at = ?2, updated_at = ?2 WHERE id = ?1", params![agent.id, sql::ts(now)])
                .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&run.org_id, &Actor::System, "run.started", "run", run_id).agent(&agent.id).run(run_id))?;
            load_run(tx, run_id)
        })
    }

    /// `status` must be a finished state. Idempotent for the same status.
    pub fn finish_run(&self, run_id: &Id, status: RunStatus, error: Option<&str>) -> Result<Run> {
        self.write(|tx, now| finish_run_in_tx(tx, now, run_id, status, error))
    }

    /// Make each agent's stored status agree with its runs (audit P2-5): an
    /// agent marked `running` with no running run goes `idle`, and an `idle`
    /// agent with a running run goes `running`. Paused, error, terminated and
    /// pending agents are left alone. Each fix is a Ledger row; returns the
    /// agents that changed.
    pub fn reconcile_agent_status(&self) -> Result<Vec<Id>> {
        self.write(|tx, now| {
            let fixes: Vec<(String, String, &'static str, &'static str)> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT a.id, a.org_id, a.status FROM agents a
                         WHERE (a.status = 'running' AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.agent_id = a.id AND r.status = 'running'))
                            OR (a.status = 'idle' AND EXISTS (SELECT 1 FROM runs r WHERE r.agent_id = a.id AND r.status = 'running'))",
                    )
                    .map_err(sql::err)?;
                let rows = stmt
                    .query_map([], |r| {
                        let status: String = r.get(2)?;
                        Ok(if status == "running" { (r.get(0)?, r.get(1)?, "running", "idle") } else { (r.get(0)?, r.get(1)?, "idle", "running") })
                    })
                    .map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            for (agent, org, from, to) in &fixes {
                tx.execute(
                    "UPDATE agents SET status = ?2, updated_at = ?3 WHERE id = ?1 AND status = ?4",
                    params![agent, to, sql::ts(now), from],
                )
                .map_err(sql::err)?;
                ledger::record(
                    tx,
                    now,
                    Entry::new(org, &Actor::System, "agent.status_reconciled", "agent", agent)
                        .agent(agent)
                        .details(json!({ "from": from, "to": to })),
                )?;
            }
            Ok(fixes.into_iter().map(|(agent, ..)| agent).collect())
        })
    }

    /// One run.
    pub fn run(&self, id: &str) -> Result<Run> {
        self.read(|c| load_run(c, id))
    }

    /// Newest first (Ledger → Runs; we page).
    pub fn runs(&self, q: &RunQuery) -> Result<Vec<Run>> {
        let mut clauses = vec!["org_id = ?".to_string()];
        let mut args: Vec<Value> = vec![q.org_id.clone().into()];
        if let Some(a) = &q.agent_id {
            clauses.push("agent_id = ?".into());
            args.push(a.clone().into());
        }
        if let Some(t) = &q.task_id {
            clauses.push("task_id = ?".into());
            args.push(t.clone().into());
        }
        if !q.statuses.is_empty() {
            clauses.push(format!(
                "status IN ({})",
                vec!["?"; q.statuses.len()].join(", ")
            ));
            args.extend(
                q.statuses
                    .iter()
                    .map(|s| Value::from(s.as_str().to_string())),
            );
        }
        if let Some(b) = q.before {
            clauses.push("created_at < ?".into());
            args.push(sql::ts(b).into());
        }
        args.push((q.limit.unwrap_or(200).clamp(1, 1000) as i64).into());
        let text = format!(
            "SELECT * FROM runs WHERE {} ORDER BY created_at DESC, rowid DESC LIMIT ?",
            clauses.join(" AND ")
        );
        self.read(|c| {
            let mut stmt = c.prepare(&text).map_err(sql::err)?;
            let rows = stmt
                .query_map(params_from_iter(args), row_to_run)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}

/// [`OrgStore::finish_run`] inside a caller's transaction, so finishing a run
/// and moving its task can commit together (no gap where the task looks free).
pub(crate) fn finish_run_in_tx(tx: &rusqlite::Transaction<'_>, now: Timestamp, run_id: &str, status: RunStatus, error: Option<&str>) -> Result<Run> {
    if !status.is_finished() {
        return Err(OrgError::invalid(
            "Finish a run with succeeded, failed, cancelled or timed_out",
        ));
    }
    let run = load_run(tx, run_id)?;

    if run.status.is_finished() {
        return if run.status == status { Ok(run) } else { Err(OrgError::conflict(format!("This run already ended as {}", run.status), None)) };
    }
    tx.execute(
        "UPDATE runs SET status = ?2, error = ?3, reserved_micros = 0, finished_at = ?4 WHERE id = ?1",
        params![run_id, status.as_str(), error, sql::ts(now)],
    )
    .map_err(sql::err)?;
    // The task is no longer being executed by this run (status is the
    // engine's call: review, retry or release).
    tx.execute(
        "UPDATE tasks SET checkout_run_id = NULL, execution_run_id = NULL, execution_locked_at = NULL, updated_at = ?2
         WHERE execution_run_id = ?1 OR checkout_run_id = ?1",
        params![run_id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    let agent = load_agent(tx, &run.agent_id)?;
    let others: i64 = tx
        .query_row("SELECT COUNT(*) FROM runs WHERE agent_id = ?1 AND status = 'running' AND id <> ?2", params![agent.id, run_id], |r| r.get(0))
        .map_err(sql::err)?;
    if agent.status == AgentStatus::Running && others == 0 {
        let (next, reason) = match status {
            RunStatus::Failed | RunStatus::TimedOut => (AgentStatus::Error, error.or(Some("The last run failed"))),
            _ => (AgentStatus::Idle, None),
        };
        tx.execute(
            "UPDATE agents SET status = ?2, error_reason = ?3, updated_at = ?4 WHERE id = ?1",
            params![agent.id, next.as_str(), reason, sql::ts(now)],
        )
        .map_err(sql::err)?;
    }
    ledger::record(
        tx,
        now,
        Entry::new(&run.org_id, &Actor::System, "run.finished", "run", run_id).agent(&agent.id).run(run_id).details(json!({ "status": status, "error": error })),
    )?;
    load_run(tx, run_id)
}
