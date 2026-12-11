//! Flows: definitions, runs, and what failing leads to (plan/v2 04-roadmap M4). Rules are
//! `org_core::flows`; sending requests is `org_engine::flows`.
//!
//! A run is claimed by a guarded UPDATE, so a schedule and a click can't overlap. Finishing
//! writes the run, the flow's state, any task and the Ledger entry in one transaction. A
//! failure's Ledger entry is written only when a passing flow starts failing.

use agent_core::Recurrence;
use chrono::Duration;
use org_core::flows::{
    should_open_task, validate_steps, FlowKind, FlowStatus, FlowStep, FlowTrigger, StepResult,
};
use org_core::{Actor, Id, OrgError, Result, TaskOrigin, TaskPriority, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::tasks::{create_task_in_tx, load_task, NewTask};
use crate::OrgStore;

/// A claim older than this belongs to a run the app didn't live to finish.
const STALE_RUN_MINUTES: i64 = 15;

/// A saved flow and how it last went.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flow {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    pub kind: FlowKind,
    /// Where it sits on the Map, if anywhere.
    pub repo_path: Option<String>,
    pub from_node: Option<String>,
    pub to_node: Option<String>,
    pub steps: Vec<FlowStep>,
    /// `None` runs only when asked.
    pub recurrence: Option<Recurrence>,
    pub next_run_at: Option<Timestamp>,
    /// May a schedule send POST, PUT, PATCH or DELETE?
    pub allow_writes: bool,
    pub status: FlowStatus,
    pub failures_in_a_row: i64,
    pub last_run_at: Option<Timestamp>,
    pub open_task_id: Option<Id>,
    pub created_at: Timestamp,
}

/// What creating or changing a flow takes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowInput {
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: FlowKind,
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub from_node: Option<String>,
    #[serde(default)]
    pub to_node: Option<String>,
    pub steps: Vec<FlowStep>,
    #[serde(default)]
    pub recurrence: Option<Recurrence>,
    #[serde(default)]
    pub allow_writes: bool,
}

fn default_kind() -> FlowKind {
    FlowKind::Check
}

/// One past run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowRun {
    pub id: Id,
    pub trigger: FlowTrigger,
    pub passed: bool,
    pub steps: Vec<StepResult>,
    pub created_at: Timestamp,
}

fn row_to_flow(r: &Row<'_>) -> rusqlite::Result<Flow> {
    let steps: String = r.get("steps")?;
    let rec: Option<String> = r.get("recurrence")?;
    Ok(Flow {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        name: r.get("name")?,
        kind: sql::get_enum(r, "kind", FlowKind::parse)?,
        repo_path: r.get("repo_path")?,
        from_node: r.get("from_node")?,
        to_node: r.get("to_node")?,
        // An unreadable definition runs nothing, rather than something half-understood.
        steps: serde_json::from_str(&steps).unwrap_or_default(),
        recurrence: rec.and_then(|x| serde_json::from_str(&x).ok()),
        next_run_at: sql::get_ts_opt(r, "next_run_at")?,
        allow_writes: sql::get_bool(r, "allow_writes")?,
        status: sql::get_enum(r, "status", FlowStatus::parse)?,
        failures_in_a_row: r.get("failures_in_a_row")?,
        last_run_at: sql::get_ts_opt(r, "last_run_at")?,
        open_task_id: r.get("open_task_id")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn load_flow(c: &Connection, id: &str) -> Result<Flow> {
    c.query_row("SELECT * FROM flows WHERE id = ?1", [id], row_to_flow)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Flow"))
}

fn check_input(i: &FlowInput) -> Result<()> {
    if i.name.trim().is_empty() {
        return Err(OrgError::invalid("A flow needs a name"));
    }
    validate_steps(&i.steps, i.recurrence.is_some(), i.allow_writes)
}

fn next_run(rec: Option<&Recurrence>, now: Timestamp) -> Option<Timestamp> {
    rec.and_then(|r| r.next_after(now, now))
}

impl OrgStore {
    /// Save a new flow. Saving runs nothing.
    pub fn create_flow(&self, actor: &Actor, org_id: &Id, input: FlowInput) -> Result<Flow> {
        check_input(&input)?;
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO flows (id, org_id, name, kind, repo_path, from_node, to_node, steps, recurrence, next_run_at, allow_writes, status, failures_in_a_row, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'never', 0, ?12, ?12)",
                params![id, org_id, input.name.trim(), input.kind.as_str(), input.repo_path, input.from_node, input.to_node, json!(input.steps).to_string(), input.recurrence.as_ref().map(|r| json!(r).to_string()), sql::ts_opt(next_run(input.recurrence.as_ref(), now)), input.allow_writes, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "flow.created", "flow", &id).details(json!({ "name": input.name.trim() })))?;
            load_flow(tx, &id)
        })
    }

    /// Change a flow. Its schedule starts over from now, and its record of failures stays.
    pub fn update_flow(&self, actor: &Actor, id: &Id, input: FlowInput) -> Result<Flow> {
        check_input(&input)?;
        self.write(|tx, now| {
            let f = load_flow(tx, id)?;
            tx.execute(
                "UPDATE flows SET name = ?2, kind = ?3, repo_path = ?4, from_node = ?5, to_node = ?6, steps = ?7, recurrence = ?8, next_run_at = ?9, allow_writes = ?10, updated_at = ?11 WHERE id = ?1",
                params![id, input.name.trim(), input.kind.as_str(), input.repo_path, input.from_node, input.to_node, json!(input.steps).to_string(), input.recurrence.as_ref().map(|r| json!(r).to_string()), sql::ts_opt(next_run(input.recurrence.as_ref(), now)), input.allow_writes, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&f.org_id, actor, "flow.updated", "flow", id).details(json!({ "name": input.name.trim() })))?;
            load_flow(tx, id)
        })
    }

    /// Delete a flow and its runs. A task it opened stays: someone may be working on it.
    pub fn delete_flow(&self, actor: &Actor, id: &Id) -> Result<()> {
        self.write(|tx, now| {
            let f = load_flow(tx, id)?;
            tx.execute("DELETE FROM flows WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&f.org_id, actor, "flow.deleted", "flow", id)
                    .details(json!({ "name": f.name })),
            )
        })
    }

    /// The org's flows, by name.
    pub fn flows(&self, org_id: &str) -> Result<Vec<Flow>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM flows WHERE org_id = ?1 ORDER BY name")
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_flow).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One flow.
    pub fn flow(&self, id: &str) -> Result<Flow> {
        self.read(|c| load_flow(c, id))
    }

    /// A flow's runs, newest first.
    pub fn flow_runs(&self, id: &str) -> Result<Vec<FlowRun>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT id, trigger, passed, steps, created_at FROM flow_runs WHERE flow_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 30").map_err(sql::err)?;
            let rows = stmt
                .query_map([id], |r| {
                    let steps: String = r.get("steps")?;
                    Ok(FlowRun { id: r.get("id")?, trigger: sql::get_enum(r, "trigger", FlowTrigger::parse)?, passed: sql::get_bool(r, "passed")?, steps: serde_json::from_str(&steps).unwrap_or_default(), created_at: sql::get_ts(r, "created_at")? })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Make a flow due now, standing in for time passing in tests.
    #[doc(hidden)]
    pub fn flow_force_due_for_test(&self, id: &Id) -> Result<()> {
        self.write(|tx, now| {
            tx.execute(
                "UPDATE flows SET next_run_at = ?2 WHERE id = ?1",
                params![id, sql::ts(now - Duration::seconds(1))],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// Claim a flow to run now. One at a time; a claim left by a closed app expires.
    pub fn claim_flow(&self, id: &Id) -> Result<Flow> {
        self.write(|tx, now| {
            let stale = sql::ts(now - Duration::minutes(STALE_RUN_MINUTES));
            let got = tx.execute("UPDATE flows SET running_since = ?2 WHERE id = ?1 AND (running_since IS NULL OR running_since < ?3)", params![id, sql::ts(now), stale]).map_err(sql::err)?;
            if got == 0 {
                load_flow(tx, id)?;
                return Err(OrgError::conflict("This flow is already running", None));
            }
            load_flow(tx, id)
        })
    }

    /// Scheduled flows that are due, moved on to their next time by a guarded UPDATE so
    /// each firing runs once. Missed firings collapse into one. An archived
    /// company's flows wait (one firing after it's restored).
    pub fn take_due_flows(&self) -> Result<Vec<Id>> {
        self.write(|tx, now| {
            let mut stmt = tx.prepare("SELECT * FROM flows WHERE next_run_at IS NOT NULL AND next_run_at <= ?1 AND org_id IN (SELECT id FROM orgs WHERE archived_at IS NULL)").map_err(sql::err)?;
            let due: Vec<Flow> = stmt.query_map([sql::ts(now)], row_to_flow).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            drop(stmt);
            let mut out = Vec::new();
            for f in due {
                let was = f.next_run_at.map(sql::ts);
                let n = tx.execute("UPDATE flows SET next_run_at = ?2 WHERE id = ?1 AND next_run_at = ?3", params![f.id, sql::ts_opt(next_run(f.recurrence.as_ref(), now)), was]).map_err(sql::err)?;
                if n > 0 {
                    out.push(f.id);
                }
            }
            Ok(out)
        })
    }

    /// Record a finished run: its state, any task for the part's owner, and the Ledger
    /// entry when the flow changes between passing and failing.
    pub fn finish_flow_run(
        &self,
        id: &Id,
        trigger: FlowTrigger,
        steps: &[StepResult],
    ) -> Result<Flow> {
        let passed = !steps.is_empty() && steps.iter().all(|s| s.failures.is_empty());
        self.write(|tx, now| {
            let f = load_flow(tx, id)?;
            tx.execute("INSERT INTO flow_runs (id, flow_id, trigger, passed, steps, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![sql::new_id(), id, trigger.as_str(), passed, json!(steps).to_string(), sql::ts(now)]).map_err(sql::err)?;
            tx.execute("DELETE FROM flow_runs WHERE flow_id = ?1 AND id NOT IN (SELECT id FROM flow_runs WHERE flow_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 200)", [id]).map_err(sql::err)?;
            let failures = if passed { 0 } else { f.failures_in_a_row + 1 };
            let status = if passed { FlowStatus::Passed } else { FlowStatus::Failed };
            let open_task = match &f.open_task_id {
                Some(t) if !load_task(tx, t)?.status.is_terminal() => Some(t.clone()),
                _ => None,
            };
            let what = steps.iter().flat_map(|s| s.failures.iter().map(move |x| format!("- {}: {x}", s.name))).collect::<Vec<_>>().join("\n");
            let mut task_id = open_task.clone();
            let owner = match (&f.repo_path, f.to_node.as_ref().or(f.from_node.as_ref())) {
                (Some(repo), Some(node)) => tx
                    .query_row("SELECT agent_id FROM map_owners WHERE org_id = ?1 AND repo_path = ?2 AND node_id = ?3", params![f.org_id, repo, node], |r| r.get::<_, String>(0))
                    .optional()
                    .map_err(sql::err)?,
                _ => None,
            };
            let owner_agent = owner.as_deref().map(|o| load_agent(tx, o)).transpose()?;
            if !passed && should_open_task(f.kind, failures, open_task.is_some(), owner_agent.as_ref().map(|a| a.autonomy)) {
                let description = format!("The flow \"{}\" has failed {failures} times in a row.\n\nWhat failed:\n{what}\n\nFind out why and fix it if it's ours. Kite will run the flow again on its schedule, or the Board can run it from Work → Flows.", f.name);
                let created = create_task_in_tx(tx, now, &Actor::System, NewTask { org_id: f.org_id.clone(), title: format!("Fix failing flow: {}", f.name), description: Some(description), assignee_agent_id: owner.clone(), priority: Some(TaskPriority::High), origin: Some(TaskOrigin::Flow), ..Default::default() })?;
                task_id = Some(created.task.id);
            }
            tx.execute(
                "UPDATE flows SET status = ?2, failures_in_a_row = ?3, last_run_at = ?4, open_task_id = ?5, running_since = NULL, updated_at = ?4 WHERE id = ?1",
                params![id, status.as_str(), failures, sql::ts(now), task_id, ],
            )
            .map_err(sql::err)?;
            let action = match (f.status == FlowStatus::Failed, passed, f.kind) {
                (false, false, FlowKind::Check) => Some("flow.failed"),
                (false, false, FlowKind::Vendor) => Some("flow.degraded"),
                (true, true, _) => Some("flow.recovered"),
                _ => None,
            };
            if let Some(action) = action {
                ledger::record(tx, now, Entry::new(&f.org_id, &Actor::System, action, "flow", id).details(json!({ "name": f.name })))?;
            }
            load_flow(tx, id)
        })
    }
}
