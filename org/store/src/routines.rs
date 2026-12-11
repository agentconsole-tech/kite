//! Routines (tables `routines`, `routine_revisions`, `routine_triggers`,
//! `routine_runs`; features `routines/*`, `activity/routine-audit`). Rules are
//! `org_core::routines`; this module keeps them:
//!
//! - **Definition**: title and request templates, agent, project, goal,
//!   priority, overlap and catch-up policies, variables (kept in sync with
//!   the `{{placeholders}}` on every save) and a folder. Every save is a
//!   numbered revision; any revision can be restored (as a new one).
//! - **Triggers**: schedules (`agent_core::Recurrence`). `next_run_at` is
//!   computed here; re-enabling a trigger or the routine recomputes it from
//!   now, so nothing fires for the time it was off.
//! - **Firing** ([`OrgStore::fire_routine`](crate::OrgStore::fire_routine), [`OrgStore::fire_due_routines`](crate::OrgStore::fire_due_routines)):
//!   inputs are resolved, the overlap policy decides, and the task and the run
//!   record are written in one transaction. A due trigger is claimed with a
//!   guarded UPDATE on its `next_run_at`, so two ticks can't fire it twice.
//!   A paused org or project records a skip and moves the trigger on.
//! - **History**: every firing is a `routine_runs` row with its outcome and
//!   task; the Ledger has `routine.*` entries (Audit filter "Routines").

use std::collections::BTreeMap;

use agent_core::Recurrence;
use org_core::routines::{
    self, CatchUpPolicy, ConcurrencyPolicy, Dispatch, RoutineRunStatus, RoutineSource,
    RoutineStatus, Variable,
};
use org_core::{Actor, Id, OrgError, Result, TaskOrigin, TaskPriority, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{create_task_in_tx, NewTask};
use crate::work::{check_agent_in_org, check_goal_link, load_project};
use crate::OrgStore;

/// What the Board edits: the routine's whole definition (also each revision's snapshot).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineDef {
    /// Task title template (`{{variables}}` allowed).
    pub title: String,
    /// The request: task description template.
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub assignee_agent_id: Option<Id>,
    #[serde(default)]
    pub project_id: Option<Id>,
    #[serde(default)]
    pub goal_id: Option<Id>,
    #[serde(default = "medium")]
    pub priority: TaskPriority,
    #[serde(default = "coalesce")]
    pub concurrency_policy: ConcurrencyPolicy,
    #[serde(default = "skip_missed")]
    pub catch_up_policy: CatchUpPolicy,
    /// Definitions for the placeholders; synced to the templates on save.
    #[serde(default)]
    pub variables: Vec<Variable>,
    /// Groups routines in the list.
    #[serde(default)]
    pub folder: Option<String>,
}

fn medium() -> TaskPriority {
    TaskPriority::Medium
}
fn coalesce() -> ConcurrencyPolicy {
    ConcurrencyPolicy::CoalesceIfActive
}
fn skip_missed() -> CatchUpPolicy {
    CatchUpPolicy::SkipMissed
}

/// A schedule on a routine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trigger {
    pub id: Id,
    pub routine_id: Id,
    pub label: Option<String>,
    pub enabled: bool,
    pub recurrence: Recurrence,
    /// The schedule in words (local time).
    pub description: String,
    /// `None` when disabled or when a one-off has passed.
    pub next_run_at: Option<Timestamp>,
    pub last_fired_at: Option<Timestamp>,
    /// Status of its latest firing.
    pub last_result: Option<RoutineRunStatus>,
    pub created_at: Timestamp,
}

/// One firing and what came of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineRun {
    pub id: Id,
    pub routine_id: Id,
    pub trigger_id: Option<Id>,
    pub source: RoutineSource,
    pub status: RoutineRunStatus,
    /// The routine revision it used.
    pub revision: i64,
    /// Resolved values, built-ins included.
    pub inputs: BTreeMap<String, String>,
    /// The task created (or coalesced into).
    pub task_id: Option<Id>,
    pub task_identifier: Option<String>,
    /// That task's status now (the run's outcome).
    pub task_status: Option<TaskStatus>,
    /// Why it was skipped or failed.
    pub reason: Option<String>,
    pub triggered_at: Timestamp,
}

/// A routine with its triggers and latest firing, ready to render.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Routine {
    pub id: Id,
    pub org_id: Id,
    #[serde(flatten)]
    pub def: RoutineDef,
    pub status: RoutineStatus,
    pub revision: i64,
    pub created_by: Actor,
    pub triggers: Vec<Trigger>,
    /// Soonest enabled trigger (none while paused or archived).
    pub next_run_at: Option<Timestamp>,
    pub last_run: Option<RoutineRun>,
    pub last_triggered_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// One saved version of a routine's definition.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineRevision {
    pub id: Id,
    pub routine_id: Id,
    pub revision: i64,
    pub snapshot: RoutineDef,
    pub actor: Actor,
    /// Set when this revision restored an older one.
    pub restored_from: Option<i64>,
    pub created_at: Timestamp,
}

fn bad_json(col: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        format!("bad JSON in {col}").into(),
    )
}

fn row_to_trigger(r: &Row<'_>) -> rusqlite::Result<Trigger> {
    let recurrence: Recurrence = serde_json::from_value(sql::get_json(r, "recurrence")?)
        .map_err(|_| bad_json("recurrence"))?;
    Ok(Trigger {
        id: r.get("id")?,
        routine_id: r.get("routine_id")?,
        label: r.get("label")?,
        enabled: sql::get_bool(r, "enabled")?,
        description: routines::describe_recurrence(&recurrence),
        recurrence,
        next_run_at: sql::get_ts_opt(r, "next_run_at")?,
        last_fired_at: sql::get_ts_opt(r, "last_fired_at")?,
        last_result: sql::get_enum_opt(r, "last_result", RoutineRunStatus::parse)?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

const RUN_SELECT: &str = "SELECT rr.*, t.identifier AS task_identifier, t.status AS task_status
     FROM routine_runs rr LEFT JOIN tasks t ON t.id = rr.task_id";

fn row_to_run(r: &Row<'_>) -> rusqlite::Result<RoutineRun> {
    let inputs: BTreeMap<String, String> =
        serde_json::from_value(sql::get_json(r, "inputs")?).map_err(|_| bad_json("inputs"))?;
    Ok(RoutineRun {
        id: r.get("id")?,
        routine_id: r.get("routine_id")?,
        trigger_id: r.get("trigger_id")?,
        source: sql::get_enum(r, "source", RoutineSource::parse)?,
        status: sql::get_enum(r, "status", RoutineRunStatus::parse)?,
        revision: r.get("revision")?,
        inputs,
        task_id: r.get("task_id")?,
        task_identifier: r.get("task_identifier")?,
        task_status: sql::get_enum_opt(r, "task_status", TaskStatus::parse)?,
        reason: r.get("reason")?,
        triggered_at: sql::get_ts(r, "triggered_at")?,
    })
}

fn def_of(r: &Row<'_>) -> rusqlite::Result<RoutineDef> {
    Ok(RoutineDef {
        title: r.get("title")?,
        description: r.get("description")?,
        assignee_agent_id: r.get("assignee_agent_id")?,
        project_id: r.get("project_id")?,
        goal_id: r.get("goal_id")?,
        priority: sql::get_enum(r, "priority", TaskPriority::parse)?,
        concurrency_policy: sql::get_enum(r, "concurrency_policy", ConcurrencyPolicy::parse)?,
        catch_up_policy: sql::get_enum(r, "catch_up_policy", CatchUpPolicy::parse)?,
        variables: serde_json::from_value(sql::get_json(r, "variables")?)
            .map_err(|_| bad_json("variables"))?,
        folder: r.get("folder")?,
    })
}

pub(crate) fn load(conn: &Connection, id: &str) -> Result<Routine> {
    let mut routine = conn
        .query_row("SELECT * FROM routines WHERE id = ?1", [id], |r| {
            Ok(Routine {
                id: r.get("id")?,
                org_id: r.get("org_id")?,
                def: def_of(r)?,
                status: sql::get_enum(r, "status", RoutineStatus::parse)?,
                revision: r.get("revision")?,
                created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
                triggers: Vec::new(),
                next_run_at: None,
                last_run: None,
                last_triggered_at: sql::get_ts_opt(r, "last_triggered_at")?,
                created_at: sql::get_ts(r, "created_at")?,
                updated_at: sql::get_ts(r, "updated_at")?,
            })
        })
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Routine"))?;
    let mut stmt = conn
        .prepare("SELECT * FROM routine_triggers WHERE routine_id = ?1 ORDER BY created_at")
        .map_err(sql::err)?;
    routine.triggers = stmt
        .query_map([id], row_to_trigger)
        .map_err(sql::err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql::err)?;
    routine.next_run_at = if routine.status == RoutineStatus::Active {
        routine
            .triggers
            .iter()
            .filter(|t| t.enabled)
            .filter_map(|t| t.next_run_at)
            .min()
    } else {
        None
    };
    routine.last_run = conn
        .query_row(&format!("{RUN_SELECT} WHERE rr.routine_id = ?1 ORDER BY rr.triggered_at DESC, rr.rowid DESC LIMIT 1"), [id], row_to_run)
        .optional()
        .map_err(sql::err)?;
    Ok(routine)
}

pub(crate) fn board_only(actor: &Actor) -> Result<()> {
    if !actor.is_human() {
        return Err(OrgError::forbidden("Only the Board manages routines"));
    }
    Ok(())
}

/// Validate and normalize a definition for `org_id` (variables synced to the templates).
fn normalize(conn: &Connection, org_id: &str, mut def: RoutineDef) -> Result<RoutineDef> {
    def.title = def.title.trim().to_string();
    if def.title.is_empty() {
        return Err(OrgError::invalid("A routine needs a title"));
    }
    def.description = def
        .description
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty());
    def.folder = def
        .folder
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty());
    check_agent_in_org(conn, org_id, def.assignee_agent_id.as_deref())?;
    if let Some(p) = &def.project_id {
        if load_project(conn, p)?.org_id != org_id {
            return Err(OrgError::invalid("That project belongs to another org"));
        }
    }
    check_goal_link(conn, org_id, def.goal_id.as_deref())?;
    let templates: Vec<&str> = [Some(def.title.as_str()), def.description.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    def.variables = routines::sync_variables(&templates, &def.variables);
    routines::validate_variables(&def.variables)?;
    Ok(def)
}

fn write_def(tx: &Transaction<'_>, id: &str, def: &RoutineDef, now: Timestamp) -> Result<()> {
    tx.execute(
        "UPDATE routines SET title = ?2, description = ?3, assignee_agent_id = ?4, project_id = ?5, goal_id = ?6, priority = ?7,
             concurrency_policy = ?8, catch_up_policy = ?9, variables = ?10, folder = ?11, updated_at = ?12
         WHERE id = ?1",
        params![
            id,
            def.title,
            def.description,
            def.assignee_agent_id,
            def.project_id,
            def.goal_id,
            def.priority.as_str(),
            def.concurrency_policy.as_str(),
            def.catch_up_policy.as_str(),
            serde_json::to_string(&def.variables).unwrap_or_else(|_| "[]".into()),
            def.folder,
            sql::ts(now),
        ],
    )
    .map_err(sql::err)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn add_revision(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    org_id: &str,
    routine_id: &str,
    revision: i64,
    def: &RoutineDef,
    restored_from: Option<i64>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO routine_revisions (id, org_id, routine_id, revision, snapshot, actor_type, actor_id, restored_from, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            sql::new_id(),
            org_id,
            routine_id,
            revision,
            serde_json::to_string(def).map_err(|e| OrgError::invalid(e.to_string()))?,
            actor.type_str(),
            actor.id_str(),
            restored_from,
            sql::ts(now),
        ],
    )
    .map_err(sql::err)?;
    Ok(())
}

/// The next time a schedule fires after `after` (anchor = `after`, so every-N-hours keeps its grid).
fn next_after(r: &Recurrence, after: Timestamp) -> Option<Timestamp> {
    r.next_after(after, after)
}

/// Recompute every enabled trigger of a routine from `now` (re-enabled or reactivated).
fn reschedule(tx: &Transaction<'_>, now: Timestamp, routine_id: &str) -> Result<()> {
    let triggers: Vec<Trigger> = {
        let mut stmt = tx
            .prepare("SELECT * FROM routine_triggers WHERE routine_id = ?1")
            .map_err(sql::err)?;
        let rows = stmt
            .query_map([routine_id], row_to_trigger)
            .map_err(sql::err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
    };
    for t in triggers {
        let next = if t.enabled {
            next_after(&t.recurrence, now)
        } else {
            None
        };
        tx.execute(
            "UPDATE routine_triggers SET next_run_at = ?2, updated_at = ?3 WHERE id = ?1",
            params![t.id, sql::ts_opt(next), sql::ts(now)],
        )
        .map_err(sql::err)?;
    }
    Ok(())
}

/// One firing inside the caller's transaction. `inputs` errors on Run now are
/// returned (nothing saved); on a schedule they're recorded as a failed run.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fire_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    routine: &Routine,
    source: RoutineSource,
    trigger_id: Option<&str>,
    provided: &BTreeMap<String, Value>,
    skip_reason: Option<&str>,
    appendix: Option<&str>,
) -> Result<RoutineRun> {
    let record = |status: RoutineRunStatus,
                  inputs: &BTreeMap<String, String>,
                  task_id: Option<&str>,
                  reason: Option<&str>|
     -> Result<String> {
        let id = sql::new_id();
        tx.execute(
            "INSERT INTO routine_runs (id, org_id, routine_id, trigger_id, source, status, revision, inputs, task_id, reason, triggered_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                id,
                routine.org_id,
                routine.id,
                trigger_id,
                source.as_str(),
                status.as_str(),
                routine.revision,
                serde_json::to_string(inputs).unwrap_or_else(|_| "{}".into()),
                task_id,
                reason,
                sql::ts(now),
            ],
        )
        .map_err(sql::err)?;
        tx.execute(
            "UPDATE routines SET last_triggered_at = ?2 WHERE id = ?1",
            params![routine.id, sql::ts(now)],
        )
        .map_err(sql::err)?;
        if let Some(t) = trigger_id {
            tx.execute(
                "UPDATE routine_triggers SET last_fired_at = ?2, last_result = ?3 WHERE id = ?1",
                params![t, sql::ts(now), status.as_str()],
            )
            .map_err(sql::err)?;
        }
        ledger::record(
            tx,
            now,
            Entry::new(&routine.org_id, actor, "routine.fired", "routine", &routine.id)
                .agent_opt(routine.def.assignee_agent_id.as_deref())
                .details(json!({ "runId": id, "source": source, "status": status, "taskId": task_id, "reason": reason, "triggerId": trigger_id })),
        )?;
        Ok(id)
    };
    let load_run = |id: &str| {
        tx.query_row(&format!("{RUN_SELECT} WHERE rr.id = ?1"), [id], row_to_run)
            .map_err(sql::err)
    };

    if let Some(why) = skip_reason {
        let id = record(RoutineRunStatus::Skipped, &BTreeMap::new(), None, Some(why))?;
        return load_run(&id);
    }
    let inputs = match routines::resolve_inputs(&routine.def.variables, provided, now) {
        Ok(v) => v,
        Err(e) if source == RoutineSource::Manual => return Err(e),
        Err(e) => {
            let id = record(
                RoutineRunStatus::Failed,
                &BTreeMap::new(),
                None,
                Some(&e.to_string()),
            )?;
            return load_run(&id);
        }
    };
    // The routine's newest task that is still open, if any.
    let open: Option<String> = tx
        .query_row(
            "SELECT rr.task_id FROM routine_runs rr JOIN tasks t ON t.id = rr.task_id
             WHERE rr.routine_id = ?1 AND t.status NOT IN ('done', 'cancelled')
             ORDER BY rr.triggered_at DESC, rr.rowid DESC LIMIT 1",
            [&routine.id],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql::err)?;
    let id = match (
        routines::dispatch(routine.def.concurrency_policy, open.is_some()),
        open,
    ) {
        (Dispatch::Coalesce, Some(task)) => record(
            RoutineRunStatus::Coalesced,
            &inputs,
            Some(&task),
            Some("The previous task is still open"),
        )?,
        (Dispatch::Skip, Some(task)) => record(
            RoutineRunStatus::Skipped,
            &inputs,
            Some(&task),
            Some("The previous task is still open"),
        )?,
        _ => {
            let created = create_task_in_tx(
                tx,
                now,
                actor,
                NewTask {
                    org_id: routine.org_id.clone(),
                    title: routines::interpolate(&routine.def.title, &inputs),
                    description: match (
                        routine
                            .def
                            .description
                            .as_deref()
                            .map(|d| routines::interpolate(d, &inputs)),
                        appendix,
                    ) {
                        (Some(d), Some(a)) => Some(format!("{d}\n\n{a}")),
                        (d, a) => d.or_else(|| a.map(str::to_string)),
                    },
                    project_id: routine.def.project_id.clone(),
                    goal_id: routine.def.goal_id.clone(),
                    priority: Some(routine.def.priority),
                    assignee_agent_id: routine.def.assignee_agent_id.clone(),
                    origin: Some(TaskOrigin::Routine),
                    ..Default::default()
                },
            );
            match created {
                Ok(c) => record(
                    RoutineRunStatus::TaskCreated,
                    &inputs,
                    Some(&c.task.id),
                    c.warning.as_deref(),
                )?,
                Err(e) if source == RoutineSource::Manual => return Err(e),
                Err(e) => record(
                    RoutineRunStatus::Failed,
                    &inputs,
                    None,
                    Some(&e.to_string()),
                )?,
            }
        }
    };
    load_run(&id)
}

impl OrgStore {
    /// Create a routine (revision 1). Variables are synced to its placeholders.
    pub fn create_routine(&self, actor: &Actor, org_id: &Id, def: RoutineDef) -> Result<Routine> {
        board_only(actor)?;
        self.write(|tx, now| {
            crate::orgs::load_org(tx, org_id)?;
            let def = normalize(tx, org_id, def)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO routines (id, org_id, title, created_by_type, created_by_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                params![id, org_id, def.title, actor.type_str(), actor.id_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            write_def(tx, &id, &def, now)?;
            add_revision(tx, now, actor, org_id, &id, 1, &def, None)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "routine.created", "routine", &id).details(json!({ "title": def.title })))?;
            load(tx, &id)
        })
    }

    /// One routine.
    pub fn routine(&self, id: &str) -> Result<Routine> {
        self.read(|c| load(c, id))
    }

    /// The org's routines, by folder then title (archived ones only on request).
    pub fn routines(&self, org_id: &str, include_archived: bool) -> Result<Vec<Routine>> {
        self.read(|c| {
            let text = if include_archived {
                "SELECT id FROM routines WHERE org_id = ?1 ORDER BY COALESCE(folder, ''), title"
            } else {
                "SELECT id FROM routines WHERE org_id = ?1 AND status <> 'archived' ORDER BY COALESCE(folder, ''), title"
            };
            let mut stmt = c.prepare(text).map_err(sql::err)?;
            let ids: Vec<String> = stmt.query_map([org_id], |r| r.get(0)).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            ids.iter().map(|id| load(c, id)).collect()
        })
    }

    /// Save a new definition as the next revision. `expected_revision` guards a stale editor.
    pub fn update_routine(
        &self,
        actor: &Actor,
        id: &Id,
        def: RoutineDef,
        expected_revision: Option<i64>,
    ) -> Result<Routine> {
        board_only(actor)?;
        self.write(|tx, now| {
            let r = load(tx, id)?;
            if expected_revision.is_some_and(|e| e != r.revision) {
                return Err(OrgError::conflict(
                    format!(
                        "This routine changed (now revision {}); reload and try again",
                        r.revision
                    ),
                    None,
                ));
            }
            let def = normalize(tx, &r.org_id, def)?;
            if def == r.def {
                return Ok(r);
            }
            let revision = r.revision + 1;
            write_def(tx, id, &def, now)?;
            tx.execute(
                "UPDATE routines SET revision = ?2 WHERE id = ?1",
                params![id, revision],
            )
            .map_err(sql::err)?;
            add_revision(tx, now, actor, &r.org_id, id, revision, &def, None)?;
            ledger::record(
                tx,
                now,
                Entry::new(&r.org_id, actor, "routine.updated", "routine", id)
                    .details(json!({ "revision": revision })),
            )?;
            load(tx, id)
        })
    }

    /// Saved versions, newest first.
    pub fn routine_revisions(&self, id: &str) -> Result<Vec<RoutineRevision>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT * FROM routine_revisions WHERE routine_id = ?1 ORDER BY revision DESC",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([id], |r| {
                    Ok(RoutineRevision {
                        id: r.get("id")?,
                        routine_id: r.get("routine_id")?,
                        revision: r.get("revision")?,
                        snapshot: serde_json::from_value(sql::get_json(r, "snapshot")?)
                            .map_err(|_| bad_json("snapshot"))?,
                        actor: sql::get_actor(r, "actor_type", "actor_id")?,
                        restored_from: r.get("restored_from")?,
                        created_at: sql::get_ts(r, "created_at")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Restore an older revision's definition (saved as a new revision).
    pub fn restore_routine_revision(
        &self,
        actor: &Actor,
        id: &Id,
        revision: i64,
    ) -> Result<Routine> {
        board_only(actor)?;
        self.write(|tx, now| {
            let r = load(tx, id)?;
            let snap: String = tx
                .query_row("SELECT snapshot FROM routine_revisions WHERE routine_id = ?1 AND revision = ?2", params![id, revision], |row| row.get(0))
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found(format!("Revision {revision}")))?;
            let def: RoutineDef = serde_json::from_str(&snap).map_err(|e| OrgError::storage(e.to_string()))?;
            // The old agent or project may be gone; the save checks that again.
            let def = normalize(tx, &r.org_id, def)?;
            let next = r.revision + 1;
            write_def(tx, id, &def, now)?;
            tx.execute("UPDATE routines SET revision = ?2 WHERE id = ?1", params![id, next]).map_err(sql::err)?;
            add_revision(tx, now, actor, &r.org_id, id, next, &def, Some(revision))?;
            ledger::record(tx, now, Entry::new(&r.org_id, actor, "routine.restored", "routine", id).details(json!({ "from": revision, "revision": next })))?;
            load(tx, id)
        })
    }

    /// Activate, pause or archive. Reactivating moves its schedules on from now.
    pub fn set_routine_status(
        &self,
        actor: &Actor,
        id: &Id,
        status: RoutineStatus,
    ) -> Result<Routine> {
        board_only(actor)?;
        self.write(|tx, now| {
            let r = load(tx, id)?;
            if r.status == status {
                return Ok(r);
            }
            tx.execute(
                "UPDATE routines SET status = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, status.as_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            if status == RoutineStatus::Active {
                reschedule(tx, now, id)?;
            }
            let action = match status {
                RoutineStatus::Active => "routine.activated",
                RoutineStatus::Paused => "routine.paused",
                RoutineStatus::Archived => "routine.archived",
            };
            ledger::record(tx, now, Entry::new(&r.org_id, actor, action, "routine", id))?;
            load(tx, id)
        })
    }

    /// Add a schedule; its first time is computed from now.
    pub fn add_routine_trigger(
        &self,
        actor: &Actor,
        routine_id: &Id,
        recurrence: Recurrence,
        label: Option<&str>,
    ) -> Result<Routine> {
        board_only(actor)?;
        recurrence.validate().map_err(OrgError::invalid)?;
        self.write(|tx, now| {
            let r = load(tx, routine_id)?;
            let next = next_after(&recurrence, now);
            if next.is_none() {
                return Err(OrgError::invalid("That time has already passed"));
            }
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO routine_triggers (id, org_id, routine_id, label, recurrence, next_run_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    id,
                    r.org_id,
                    routine_id,
                    label.map(str::trim).filter(|l| !l.is_empty()),
                    serde_json::to_string(&recurrence).map_err(|e| OrgError::invalid(e.to_string()))?,
                    sql::ts_opt(next),
                    sql::ts(now),
                ],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&r.org_id, actor, "routine.trigger_added", "routine", routine_id)
                    .details(json!({ "triggerId": id, "schedule": routines::describe_recurrence(&recurrence) })),
            )?;
            load(tx, routine_id)
        })
    }

    /// Turn a schedule on or off, or change it. Turning on (or changing) recomputes it from now.
    pub fn update_routine_trigger(
        &self,
        actor: &Actor,
        trigger_id: &Id,
        enabled: Option<bool>,
        recurrence: Option<Recurrence>,
    ) -> Result<Routine> {
        board_only(actor)?;
        if let Some(r) = &recurrence {
            r.validate().map_err(OrgError::invalid)?;
        }
        self.write(|tx, now| {
            let t = tx
                .query_row("SELECT * FROM routine_triggers WHERE id = ?1", [trigger_id], row_to_trigger)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Schedule"))?;
            let r = load(tx, &t.routine_id)?;
            let enabled = enabled.unwrap_or(t.enabled);
            let rec = recurrence.unwrap_or_else(|| t.recurrence.clone());
            let next = if enabled { next_after(&rec, now) } else { None };
            tx.execute(
                "UPDATE routine_triggers SET enabled = ?2, recurrence = ?3, next_run_at = ?4, updated_at = ?5 WHERE id = ?1",
                params![trigger_id, enabled, serde_json::to_string(&rec).map_err(|e| OrgError::invalid(e.to_string()))?, sql::ts_opt(next), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&r.org_id, actor, "routine.trigger_updated", "routine", &r.id)
                    .details(json!({ "triggerId": trigger_id, "enabled": enabled, "schedule": routines::describe_recurrence(&rec) })),
            )?;
            load(tx, &r.id)
        })
    }

    /// Delete a schedule (its past firings stay in History).
    pub fn delete_routine_trigger(&self, actor: &Actor, trigger_id: &Id) -> Result<Routine> {
        board_only(actor)?;
        self.write(|tx, now| {
            let routine_id: String = tx
                .query_row(
                    "SELECT routine_id FROM routine_triggers WHERE id = ?1",
                    [trigger_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Schedule"))?;
            let r = load(tx, &routine_id)?;
            tx.execute("DELETE FROM routine_triggers WHERE id = ?1", [trigger_id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    &r.org_id,
                    actor,
                    "routine.trigger_removed",
                    "routine",
                    &routine_id,
                )
                .details(json!({ "triggerId": trigger_id })),
            )?;
            load(tx, &routine_id)
        })
    }

    /// A routine's firings, newest first.
    pub fn routine_runs(&self, routine_id: &str, limit: u32) -> Result<Vec<RoutineRun>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!("{RUN_SELECT} WHERE rr.routine_id = ?1 ORDER BY rr.triggered_at DESC, rr.rowid DESC LIMIT ?2"))
                .map_err(sql::err)?;
            let rows = stmt.query_map(params![routine_id, limit.clamp(1, 500)], row_to_run).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Run now: fire with `inputs`. Works while paused (not archived); bad
    /// inputs are refused and nothing is saved.
    pub fn fire_routine(
        &self,
        actor: &Actor,
        routine_id: &Id,
        inputs: &BTreeMap<String, Value>,
    ) -> Result<RoutineRun> {
        board_only(actor)?;
        self.write(|tx, now| {
            let r = load(tx, routine_id)?;
            if r.status == RoutineStatus::Archived {
                return Err(OrgError::invalid(
                    "This routine is archived; restore it to run it",
                ));
            }
            fire_in_tx(
                tx,
                now,
                actor,
                &r,
                RoutineSource::Manual,
                None,
                inputs,
                None,
                None,
            )
        })
    }

    /// Make a routine's schedules due now, standing in for time passing in tests.
    #[doc(hidden)]
    pub fn routine_force_due_for_test(&self, routine_id: &str) -> Result<()> {
        self.write(|tx, now| {
            tx.execute(
                "UPDATE routine_triggers SET next_run_at = ?2 WHERE routine_id = ?1",
                params![routine_id, sql::ts(now - chrono::Duration::seconds(1))],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// Fire every due schedule of active routines. Each trigger is claimed by
    /// moving its `next_run_at` (guarded), then fired per its catch-up policy
    /// with default inputs; a paused org or project records one skip.
    pub fn fire_due_routines(&self) -> Result<Vec<RoutineRun>> {
        self.write(|tx, now| {
            let due: Vec<(Trigger, String)> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT tr.*, r.id AS rid FROM routine_triggers tr JOIN routines r ON r.id = tr.routine_id
                         WHERE tr.enabled = 1 AND r.status = 'active' AND tr.next_run_at IS NOT NULL AND tr.next_run_at <= ?1
                         ORDER BY tr.next_run_at, tr.created_at",
                    )
                    .map_err(sql::err)?;
                let rows = stmt.query_map([sql::ts(now)], |r| Ok((row_to_trigger(r)?, r.get("rid")?))).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            let mut fired = Vec::new();
            for (t, routine_id) in due {
                let Some(due_at) = t.next_run_at else { continue };
                let r = load(tx, &routine_id)?;
                let plan = routines::plan_fires(due_at, now, r.def.catch_up_policy, |c| next_after(&t.recurrence, c));
                let claimed = tx
                    .execute(
                        "UPDATE routine_triggers SET next_run_at = ?2, updated_at = ?3 WHERE id = ?1 AND next_run_at = ?4",
                        params![t.id, sql::ts_opt(plan.next_run_at), sql::ts(now), sql::ts(due_at)],
                    )
                    .map_err(sql::err)?;
                if claimed == 0 {
                    continue;
                }
                let org = crate::orgs::load_org(tx, &r.org_id)?;
                let org_paused = org.paused_at.is_some() || org.archived_at.is_some();
                let project_paused = match &r.def.project_id {
                    Some(p) => load_project(tx, p)?.paused_at.is_some(),
                    None => false,
                };
                let skip = if org_paused {
                    Some(if org.archived_at.is_some() { "The company is archived" } else { "The company is paused" })
                } else if project_paused {
                    Some("The project is paused")
                } else {
                    None
                };
                let count = if skip.is_some() { 1 } else { plan.count };
                for _ in 0..count {
                    fired.push(fire_in_tx(tx, now, &Actor::System, &r, RoutineSource::Schedule, Some(&t.id), &BTreeMap::new(), skip, None)?);
                }
            }
            Ok(fired)
        })
    }
}
