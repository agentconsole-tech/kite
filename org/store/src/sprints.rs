//! Sprints: the Board's time-boxed commitments (design:
//! `plan/v2/12-sprints.md`). Rules live in [`org_core::sprints`]; this module
//! applies them with guarded SQL and writes the Ledger in the same transaction.
//!
//! Planning only: joining or leaving a sprint never changes a task's status,
//! assignee or lock, so the orchestrator keeps working exactly as before.
//!
//! Closing a sprint writes the result snapshot and, when the Board chooses one,
//! carries unfinished work into another planned sprint. Progress, spend and the
//! burndown are derived on read; the snapshot is the one piece of history kept.

use chrono::{Local, NaiveDate, TimeZone, Utc};
use org_core::sprints::{self, BurndownPoint, MAX_TASKS_PER_SPRINT};
use org_core::{Actor, Id, Money, OrgError, Result, Sprint, SprintStatus, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::load_task;
use crate::OrgStore;

/// What creating a sprint takes. A blank name becomes "Sprint N".
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSprint {
    pub org_id: Id,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub goal_id: Option<Id>,
    pub starts_on: NaiveDate,
    pub ends_on: NaiveDate,
    #[serde(default)]
    pub spend_cap: Option<Money>,
}

/// Sprint fields to change; `Some(None)` clears a field.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SprintPatch {
    pub name: Option<String>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub goal: Option<Option<String>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub goal_id: Option<Option<Id>>,
    pub starts_on: Option<NaiveDate>,
    pub ends_on: Option<NaiveDate>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub spend_cap: Option<Option<Money>>,
}

/// A sprint's tasks by status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SprintCounts {
    pub total: i64,
    pub backlog: i64,
    pub todo: i64,
    pub in_progress: i64,
    pub in_review: i64,
    pub blocked: i64,
    pub done: i64,
    pub cancelled: i64,
}

/// Everything the Sprints screen draws for one sprint.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SprintProgress {
    pub sprint: Sprint,
    pub counts: SprintCounts,
    /// Spend attributed to its tasks inside the sprint's window.
    pub spend: Money,
    /// Days until the last day; negative once it is past.
    pub days_left: i64,
    /// Active and past its last day: the Board still has to close it.
    pub ended: bool,
    /// Done as a share of the work that still counts (done + open).
    pub percent_done: i64,
    pub burndown: Vec<BurndownPoint>,
}

fn row_to_sprint(r: &Row<'_>) -> rusqlite::Result<Sprint> {
    Ok(Sprint {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        name: r.get("name")?,
        goal: r.get("goal")?,
        goal_id: r.get("goal_id")?,
        status: sql::get_enum(r, "status", SprintStatus::parse)?,
        starts_on: sql::get_date(r, "starts_on")?,
        ends_on: sql::get_date(r, "ends_on")?,
        spend_cap: r.get::<_, Option<i64>>("spend_cap_micros")?.map(Money),
        started_at: sql::get_ts_opt(r, "started_at")?,
        completed_at: sql::get_ts_opt(r, "completed_at")?,
        cancelled_at: sql::get_ts_opt(r, "cancelled_at")?,
        result_total: r.get("result_total")?,
        result_done: r.get("result_done")?,
        result_cancelled: r.get("result_cancelled")?,
        result_carried: r.get("result_carried")?,
        result_spend: r.get::<_, Option<i64>>("result_spend_micros")?.map(Money),
        created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

pub(crate) fn load_sprint(conn: &Connection, id: &str) -> Result<Sprint> {
    conn.query_row("SELECT * FROM sprints WHERE id = ?1", [id], row_to_sprint)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Sprint"))
}

/// Hidden bookkeeping (conversations, card refreshes, skill tests, map builds,
/// Kite's own planning task) is never committed work.
pub(crate) fn check_planable(task: &org_core::Task) -> Result<()> {
    if task.conversation_agent_id.is_some()
        || matches!(
            task.origin,
            org_core::TaskOrigin::StatusCard
                | org_core::TaskOrigin::SkillTest
                | org_core::TaskOrigin::MapBuild
                | org_core::TaskOrigin::Planning
        )
    {
        return Err(OrgError::invalid(format!(
            "{} is Kite's own bookkeeping and can't be planned into a sprint",
            task.identifier
        )));
    }
    Ok(())
}

/// Check a task's sprint change: a closed sprint is history, and a task can only
/// join a sprint that is still planned or active.
pub(crate) fn check_sprint_change(
    conn: &Connection,
    org_id: &str,
    old: Option<&str>,
    new: Option<&str>,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    if let Some(id) = old {
        let s = load_sprint(conn, id)?;
        if matches!(
            s.status,
            SprintStatus::Completed | SprintStatus::Cancelled
        ) {
            return Err(OrgError::invalid(format!(
                "{} is closed; its tasks can't be moved",
                s.name
            )));
        }
    }
    if let Some(id) = new {
        let s = load_sprint(conn, id)?;
        if s.org_id != org_id {
            return Err(OrgError::invalid("That sprint belongs to another org"));
        }
        if !matches!(s.status, SprintStatus::Planned | SprintStatus::Active) {
            return Err(OrgError::invalid(format!(
                "{} is closed; it can't take new work",
                s.name
            )));
        }
    }
    Ok(())
}

/// The company's one active sprint with progress, if there is one.
pub(crate) fn active_progress(
    conn: &Connection,
    org_id: &str,
    today: NaiveDate,
    now: Timestamp,
) -> Result<Option<SprintProgress>> {
    let sprint: Option<Sprint> = conn
        .query_row(
            "SELECT * FROM sprints WHERE org_id = ?1 AND status = 'active'",
            [org_id],
            row_to_sprint,
        )
        .optional()
        .map_err(sql::err)?;
    match sprint {
        Some(s) => Ok(Some(progress_in_tx(conn, s, today, now)?)),
        None => Ok(None),
    }
}

/// Today's calendar day where Kite runs.
pub(crate) fn local_date(now: Timestamp) -> NaiveDate {
    Local
        .from_utc_datetime(&now.naive_utc())
        .date_naive()
}

/// The UTC instant at which a local calendar day starts.
fn day_start_utc(date: NaiveDate) -> Timestamp {
    let naive = date.and_hms_opt(0, 0, 0).expect("midnight is a valid time");
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|| Utc.from_utc_datetime(&naive))
}

fn counts_in_tx(conn: &Connection, sprint_id: &str) -> Result<SprintCounts> {
    let mut stmt = conn
        .prepare("SELECT status, COUNT(*) FROM tasks WHERE sprint_id = ?1 GROUP BY status")
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([sprint_id], |r| {
            Ok((
                sql::get_enum(r, "status", TaskStatus::parse)?,
                r.get::<_, i64>(1)?,
            ))
        })
        .map_err(sql::err)?;
    let mut counts = SprintCounts::default();
    for row in rows {
        let (status, n) = row.map_err(sql::err)?;
        counts.total += n;
        match status {
            TaskStatus::Backlog => counts.backlog += n,
            TaskStatus::Todo => counts.todo += n,
            TaskStatus::InProgress => counts.in_progress += n,
            TaskStatus::InReview => counts.in_review += n,
            TaskStatus::Blocked => counts.blocked += n,
            TaskStatus::Done => counts.done += n,
            TaskStatus::Cancelled => counts.cancelled += n,
        }
    }
    Ok(counts)
}

/// What a sprint's tasks have cost inside its window. Costs are attributed
/// through the task, so an unassigned cost event never lands in a sprint.
fn spend_in_tx(conn: &Connection, sprint: &Sprint, now: Timestamp) -> Result<Money> {
    let start = sprint
        .started_at
        .unwrap_or_else(|| day_start_utc(sprint.starts_on));
    let end = sprint.completed_at.unwrap_or(now);
    if end <= start {
        return Ok(Money::ZERO);
    }
    conn.query_row(
        "SELECT COALESCE(SUM(c.cost_micros), 0) FROM cost_events c
         JOIN tasks t ON t.id = c.task_id
         WHERE t.sprint_id = ?1 AND c.occurred_at >= ?2 AND c.occurred_at < ?3",
        params![sprint.id, sql::ts(start), sql::ts(end)],
        |r| Ok(Money(r.get(0)?)),
    )
    .map_err(sql::err)
}

fn burndown_in_tx(conn: &Connection, sprint: &Sprint) -> Result<Vec<BurndownPoint>> {
    let mut stmt = conn
        .prepare("SELECT status, completed_at, cancelled_at FROM tasks WHERE sprint_id = ?1")
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([&sprint.id], |r| {
            Ok((
                sql::get_enum(r, "status", TaskStatus::parse)?,
                sql::get_ts_opt(r, "completed_at")?,
                sql::get_ts_opt(r, "cancelled_at")?,
            ))
        })
        .map_err(sql::err)?;
    let tasks = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)?;
    Ok(sprints::burndown(sprint.starts_on, sprint.ends_on, &tasks))
}

fn progress_in_tx(
    conn: &Connection,
    sprint: Sprint,
    today: NaiveDate,
    now: Timestamp,
) -> Result<SprintProgress> {
    let mut counts = counts_in_tx(conn, &sprint.id)?;
    // A closed sprint's open work has moved on. The snapshot is the truth for
    // its committed totals; the live rows are only the work that stayed.
    if sprint.status == SprintStatus::Completed {
        if let (Some(total), Some(done), Some(cancelled)) = (
            sprint.result_total,
            sprint.result_done,
            sprint.result_cancelled,
        ) {
            counts.total = total;
            counts.done = done;
            counts.cancelled = cancelled;
            // Open work was carried out; a later reopen is new work, not a
            // change to what this sprint committed.
            counts.backlog = 0;
            counts.todo = 0;
            counts.in_progress = 0;
            counts.in_review = 0;
            counts.blocked = 0;
        }
    }
    let spend = match (sprint.status, sprint.result_spend) {
        (SprintStatus::Completed, Some(frozen)) => frozen,
        _ => spend_in_tx(conn, &sprint, now)?,
    };
    let burndown = burndown_in_tx(conn, &sprint)?;
    let countable = counts.total - counts.cancelled;
    let percent_done = if countable > 0 {
        counts.done * 100 / countable
    } else {
        0
    };
    Ok(SprintProgress {
        days_left: (sprint.ends_on - today).num_days(),
        ended: sprint.status == SprintStatus::Active && today > sprint.ends_on,
        sprint,
        counts,
        spend,
        percent_done,
        burndown,
    })
}

fn has_live_run(conn: &Connection, sprint_id: &str) -> Result<Option<String>> {
    conn.query_row(
        "SELECT t.identifier FROM tasks t
         WHERE t.sprint_id = ?1 AND (
             t.checkout_run_id IS NOT NULL
             OR EXISTS (SELECT 1 FROM runs r WHERE r.task_id = t.id AND r.status IN ('queued', 'running'))
         ) LIMIT 1",
        [sprint_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(sql::err)
}

impl OrgStore {
    /// The org's sprints: active first, then planned by start, then finished.
    pub fn sprints(&self, org_id: &str) -> Result<Vec<Sprint>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT * FROM sprints WHERE org_id = ?1
                     ORDER BY CASE status WHEN 'active' THEN 0 WHEN 'planned' THEN 1 ELSE 2 END,
                              starts_on DESC, created_at DESC",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_sprint).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One sprint.
    pub fn sprint(&self, id: &str) -> Result<Sprint> {
        self.read(|c| load_sprint(c, id))
    }

    /// One sprint with its derived progress, using today's local date.
    pub fn sprint_progress(&self, id: &str) -> Result<SprintProgress> {
        let now = self.now();
        self.sprint_progress_on(id, local_date(now))
    }

    /// [`Self::sprint_progress`] with a fixed day, for tests and the engine.
    pub fn sprint_progress_on(&self, id: &str, today: NaiveDate) -> Result<SprintProgress> {
        let now = self.now();
        self.read(|c| {
            let sprint = load_sprint(c, id)?;
            progress_in_tx(c, sprint, today, now)
        })
    }

    /// Every sprint in the org, with progress. Reads once so the screen's
    /// numbers come from one moment.
    pub fn sprint_progresses(&self, org_id: &str) -> Result<Vec<SprintProgress>> {
        let now = self.now();
        let today = local_date(now);
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT * FROM sprints WHERE org_id = ?1
                     ORDER BY CASE status WHEN 'active' THEN 0 WHEN 'planned' THEN 1 ELSE 2 END,
                              starts_on DESC, created_at DESC",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_sprint).map_err(sql::err)?;
            let mut out = Vec::new();
            for row in rows {
                let sprint = row.map_err(sql::err)?;
                out.push(progress_in_tx(c, sprint, today, now)?);
            }
            Ok(out)
        })
    }

    /// Active sprints past their last day that haven't been reported yet, in
    /// every company that isn't archived. The check is the Ledger itself, so it
    /// stays correct across restarts without another column.
    pub fn sprints_ended(&self) -> Result<Vec<Sprint>> {
        let today = local_date(self.now());
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT s.* FROM sprints s
                     JOIN orgs o ON o.id = s.org_id
                     WHERE s.status = 'active' AND s.ends_on < ?1
                       AND o.archived_at IS NULL
                       AND NOT EXISTS (
                           SELECT 1 FROM ledger l
                           WHERE l.action = 'sprint.ended' AND l.entity_id = s.id)
                     ORDER BY s.ends_on, s.org_id",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([sql::date_opt(Some(today))], row_to_sprint)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Write the one `sprint.ended` Ledger entry for a sprint. Returns false
    /// when it was already written (a second tick, or two processes).
    pub fn record_sprint_ended(&self, sprint: &Sprint) -> Result<bool> {
        self.write(|tx, now| {
            let seen: bool = tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM ledger WHERE action = 'sprint.ended' AND entity_id = ?1)",
                    [&sprint.id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            if seen {
                return Ok(false);
            }
            ledger::record(
                tx,
                now,
                Entry::new(&sprint.org_id, &Actor::System, "sprint.ended", "sprint", &sprint.id)
                    .details(json!({ "name": sprint.name, "endsOn": sprint.ends_on })),
            )?;
            Ok(true)
        })
    }

    /// Create a planned sprint. A blank name becomes "Sprint N".
    pub fn create_sprint(&self, actor: &Actor, new: NewSprint) -> Result<Sprint> {
        self.write(|tx, now| {
            crate::orgs::load_org(tx, &new.org_id)?;
            crate::work::check_goal_link(tx, &new.org_id, new.goal_id.as_deref())?;
            let existing: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM sprints WHERE org_id = ?1",
                    [&new.org_id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            let name = if new.name.trim().is_empty() {
                sprints::default_name(existing as usize)
            } else {
                new.name.trim().to_string()
            };
            let goal = new
                .goal
                .as_deref()
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .map(str::to_string);
            sprints::validate(&name, new.starts_on, new.ends_on, goal.as_deref(), new.spend_cap)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO sprints (id, org_id, name, goal, goal_id, status, starts_on, ends_on,
                                      spend_cap_micros, created_by_type, created_by_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'planned', ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                params![
                    id,
                    new.org_id,
                    name,
                    goal,
                    new.goal_id,
                    sql::date_opt(Some(new.starts_on)),
                    sql::date_opt(Some(new.ends_on)),
                    new.spend_cap.map(|m| m.micros()),
                    actor.type_str(),
                    actor.id_str(),
                    sql::ts(now),
                ],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&new.org_id, actor, "sprint.created", "sprint", &id).details(json!({
                    "name": name,
                    "startsOn": new.starts_on,
                    "endsOn": new.ends_on,
                })),
            )?;
            load_sprint(tx, &id)
        })
    }

    /// Change a planned or active sprint. Active sprints keep their first day;
    /// their last day can only move forward. Closed sprints never change.
    pub fn update_sprint(&self, actor: &Actor, id: &Id, p: SprintPatch) -> Result<Sprint> {
        self.write(|tx, now| {
            let mut s = load_sprint(tx, id)?;
            if !matches!(s.status, SprintStatus::Planned | SprintStatus::Active) {
                return Err(OrgError::invalid(
                    "A sprint that has finished can't be changed",
                ));
            }
            let mut changed: Vec<&str> = Vec::new();
            if let Some(name) = p.name {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err(OrgError::invalid("A sprint needs a name"));
                }
                s.name = name;
                changed.push("name");
            }
            if let Some(goal) = p.goal {
                s.goal = goal
                    .as_deref()
                    .map(str::trim)
                    .filter(|g| !g.is_empty())
                    .map(str::to_string);
                changed.push("goal");
            }
            if let Some(goal_id) = p.goal_id {
                crate::work::check_goal_link(tx, &s.org_id, goal_id.as_deref())?;
                s.goal_id = goal_id;
                changed.push("goalId");
            }
            if let Some(start) = p.starts_on {
                if s.status == SprintStatus::Active && start != s.starts_on {
                    return Err(OrgError::invalid(
                        "A started sprint's first day can't move. Edit the last day instead.",
                    ));
                }
                s.starts_on = start;
                changed.push("startsOn");
            }
            if let Some(end) = p.ends_on {
                if s.status == SprintStatus::Active && end < local_date(now) {
                    return Err(OrgError::invalid(
                        "A running sprint can't end in the past",
                    ));
                }
                s.ends_on = end;
                changed.push("endsOn");
            }
            if let Some(cap) = p.spend_cap {
                s.spend_cap = cap;
                changed.push("spendCap");
            }
            if changed.is_empty() {
                return Ok(s);
            }
            sprints::validate(
                &s.name,
                s.starts_on,
                s.ends_on,
                s.goal.as_deref(),
                s.spend_cap,
            )?;
            tx.execute(
                "UPDATE sprints SET name = ?2, goal = ?3, goal_id = ?4, starts_on = ?5, ends_on = ?6,
                     spend_cap_micros = ?7, updated_at = ?8 WHERE id = ?1",
                params![
                    id,
                    s.name,
                    s.goal,
                    s.goal_id,
                    sql::date_opt(Some(s.starts_on)),
                    sql::date_opt(Some(s.ends_on)),
                    s.spend_cap.map(|m| m.micros()),
                    sql::ts(now),
                ],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "sprint.updated", "sprint", id)
                    .details(json!({ "changed": changed })),
            )?;
            load_sprint(tx, id)
        })
    }

    /// Start a planned sprint. One active sprint per company, enforced by the
    /// database as well as by this check.
    pub fn start_sprint(&self, actor: &Actor, id: &Id) -> Result<Sprint> {
        self.write(|tx, now| {
            let s = load_sprint(tx, id)?;
            let tasks: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM tasks WHERE sprint_id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            sprints::check_start(
                s.status,
                local_date(now),
                s.ends_on,
                tasks as usize,
            )?;
            let active: Option<(String, String)> = tx
                .query_row(
                    "SELECT id, name FROM sprints WHERE org_id = ?1 AND status = 'active' AND id <> ?2",
                    params![s.org_id, id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(sql::err)?;
            if let Some((_, name)) = active {
                return Err(OrgError::conflict(
                    format!("{name} is already the active sprint. Complete or cancel it first."),
                    None,
                ));
            }
            let moved = tx
                .execute(
                    "UPDATE sprints SET status = 'active', started_at = ?2, updated_at = ?2
                     WHERE id = ?1 AND status = 'planned'",
                    params![id, sql::ts(now)],
                )
                .map_err(|e| {
                    // The partial unique index is the last line of defence when
                    // two processes start a sprint at once.
                    if e.to_string().contains("UNIQUE") {
                        OrgError::conflict(
                            "Another sprint just became active. Complete or cancel it first.",
                            None,
                        )
                    } else {
                        sql::err(e)
                    }
                })?;
            if moved == 0 {
                return Err(OrgError::conflict(
                    "This sprint already moved. Look at it again.",
                    None,
                ));
            }
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "sprint.started", "sprint", id)
                    .details(json!({ "name": s.name, "tasks": tasks })),
            )?;
            load_sprint(tx, id)
        })
    }

    /// Close an active sprint. Unfinished work goes to `carryover_to` when the
    /// Board names a planned sprint, otherwise back to no sprint. A live run
    /// holds the close.
    pub fn complete_sprint(
        &self,
        actor: &Actor,
        id: &Id,
        carryover_to: Option<&Id>,
    ) -> Result<Sprint> {
        self.write(|tx, now| {
            let mut s = load_sprint(tx, id)?;
            if s.status != SprintStatus::Active {
                return Err(OrgError::invalid(
                    "Only a running sprint can be completed",
                ));
            }
            if let Some(identifier) = has_live_run(tx, id)? {
                return Err(OrgError::conflict(
                    format!("{identifier} is still running. Wait for it or stop it before closing the sprint."),
                    Some(identifier),
                ));
            }
            let carry_to = match carryover_to {
                Some(target) => {
                    let t = load_sprint(tx, target)?;
                    if t.org_id != s.org_id {
                        return Err(OrgError::invalid(
                            "Carry work into a sprint in the same org",
                        ));
                    }
                    sprints::check_carryover(&s.id, &t.id, t.status)?;
                    Some(t)
                }
                None => None,
            };
            let counts = counts_in_tx(tx, id)?;
            let spend = spend_in_tx(tx, &s, now)?;
            let carried = counts.total - counts.done - counts.cancelled;
            if let Some(target) = &carry_to {
                let there: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM tasks WHERE sprint_id = ?1",
                        [&target.id],
                        |r| r.get(0),
                    )
                    .map_err(sql::err)?;
                if there + carried > MAX_TASKS_PER_SPRINT as i64 {
                    return Err(OrgError::invalid(format!(
                        "{} already holds {there} tasks; carrying {carried} more would pass the {MAX_TASKS_PER_SPRINT}-task limit",
                        target.name
                    )));
                }
            }
            tx.execute(
                "UPDATE sprints SET status = 'completed', completed_at = ?2, updated_at = ?2,
                     result_total = ?3, result_done = ?4, result_cancelled = ?5,
                     result_carried = ?6, result_spend_micros = ?7
                 WHERE id = ?1 AND status = 'active'",
                params![
                    id,
                    sql::ts(now),
                    counts.total,
                    counts.done,
                    counts.cancelled,
                    carried,
                    spend.micros(),
                ],
            )
            .map_err(sql::err)?;
            match &carry_to {
                Some(target) => {
                    tx.execute(
                        "UPDATE tasks SET sprint_id = ?2, updated_at = ?3
                         WHERE sprint_id = ?1 AND status NOT IN ('done', 'cancelled')",
                        params![id, target.id, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                }
                None => {
                    tx.execute(
                        "UPDATE tasks SET sprint_id = NULL, updated_at = ?2
                         WHERE sprint_id = ?1 AND status NOT IN ('done', 'cancelled')",
                        params![id, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                }
            }
            s.status = SprintStatus::Completed;
            s.completed_at = Some(now);
            s.result_total = Some(counts.total);
            s.result_done = Some(counts.done);
            s.result_cancelled = Some(counts.cancelled);
            s.result_carried = Some(carried);
            s.result_spend = Some(spend);
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "sprint.completed", "sprint", id).details(json!({
                    "name": s.name,
                    "total": counts.total,
                    "done": counts.done,
                    "cancelled": counts.cancelled,
                    "carried": carried,
                    "spendMicros": spend.micros(),
                    "carryoverTo": carry_to.as_ref().map(|t| &t.id),
                })),
            )?;
            load_sprint(tx, id)
        })
    }

    /// Cancel a planned or active sprint. Its tasks leave it; done work stays done.
    pub fn cancel_sprint(&self, actor: &Actor, id: &Id) -> Result<Sprint> {
        self.write(|tx, now| {
            let s = load_sprint(tx, id)?;
            sprints::check_transition(s.status, SprintStatus::Cancelled)?;
            if s.status == SprintStatus::Active {
                if let Some(identifier) = has_live_run(tx, id)? {
                    return Err(OrgError::conflict(
                        format!("{identifier} is still running. Wait for it or stop it before cancelling the sprint."),
                        Some(identifier),
                    ));
                }
            }
            let released = tx
                .execute(
                    "UPDATE tasks SET sprint_id = NULL, updated_at = ?2 WHERE sprint_id = ?1",
                    params![id, sql::ts(now)],
                )
                .map_err(sql::err)?;
            tx.execute(
                "UPDATE sprints SET status = 'cancelled', cancelled_at = ?2, updated_at = ?2 WHERE id = ?1",
                params![id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "sprint.cancelled", "sprint", id)
                    .details(json!({ "name": s.name, "released": released })),
            )?;
            load_sprint(tx, id)
        })
    }

    /// Delete a sprint that never ran (planned) or was cancelled. Returns the
    /// number of tasks released.
    pub fn delete_sprint(&self, actor: &Actor, id: &Id) -> Result<usize> {
        self.write(|tx, now| {
            let s = load_sprint(tx, id)?;
            if !matches!(
                s.status,
                SprintStatus::Planned | SprintStatus::Cancelled
            ) {
                return Err(OrgError::invalid(
                    "A sprint that ran is history and can't be deleted",
                ));
            }
            let released = tx
                .execute(
                    "UPDATE tasks SET sprint_id = NULL, updated_at = ?2 WHERE sprint_id = ?1",
                    params![id, sql::ts(now)],
                )
                .map_err(sql::err)?;
            tx.execute("DELETE FROM sprints WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "sprint.deleted", "sprint", id)
                    .details(json!({ "name": s.name, "tasks": released })),
            )?;
            Ok(released)
        })
    }

    /// Commit tasks to a sprint. Hidden tasks (conversations, card refreshes,
    /// skill tests, map builds) can't be planned. Moving a task from another
    /// planned or active sprint is allowed; a closed sprint's tasks can't move.
    pub fn add_tasks_to_sprint(
        &self,
        actor: &Actor,
        sprint_id: &Id,
        task_ids: &[Id],
    ) -> Result<usize> {
        self.write(|tx, now| {
            let s = load_sprint(tx, sprint_id)?;
            if !matches!(s.status, SprintStatus::Planned | SprintStatus::Active) {
                return Err(OrgError::invalid(
                    "A closed sprint can't take new work",
                ));
            }
            let mut unique: Vec<Id> = Vec::new();
            for id in task_ids {
                if !unique.contains(id) {
                    unique.push(id.clone());
                }
            }
            if unique.is_empty() {
                return Ok(0);
            }
            let current: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM tasks WHERE sprint_id = ?1",
                    [sprint_id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            let mut added: Vec<Id> = Vec::new();
            for id in &unique {
                let t = load_task(tx, id)?;
                if t.org_id != s.org_id {
                    return Err(OrgError::not_found("Task"));
                }
                check_planable(&t)?;
                if t.sprint_id.as_deref() == Some(sprint_id.as_str()) {
                    continue;
                }
                if current as usize + added.len() + 1 > MAX_TASKS_PER_SPRINT {
                    return Err(OrgError::invalid(format!(
                        "A sprint can hold {MAX_TASKS_PER_SPRINT} tasks at most"
                    )));
                }
                check_sprint_change(tx, &s.org_id, t.sprint_id.as_deref(), Some(sprint_id))?;
                tx.execute(
                    "UPDATE tasks SET sprint_id = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, sprint_id, sql::ts(now)],
                )
                .map_err(sql::err)?;
                added.push(t.id);
            }
            if added.is_empty() {
                return Ok(0);
            }
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "sprint.tasks_added", "sprint", sprint_id)
                    .details(json!({ "count": added.len(), "taskIds": added })),
            )?;
            Ok(added.len())
        })
    }

    /// Take tasks out of their sprint. Refused for a closed sprint, whose
    /// membership is history.
    pub fn remove_tasks_from_sprint(
        &self,
        actor: &Actor,
        org_id: &Id,
        task_ids: &[Id],
    ) -> Result<usize> {
        self.write(|tx, now| {
            let mut unique: Vec<Id> = Vec::new();
            for id in task_ids {
                if !unique.contains(id) {
                    unique.push(id.clone());
                }
            }
            let mut removed: Vec<Id> = Vec::new();
            let mut first_sprint: Option<Id> = None;
            for id in &unique {
                let t = load_task(tx, id)?;
                if t.org_id != *org_id {
                    return Err(OrgError::not_found("Task"));
                }
                let Some(sprint_id) = t.sprint_id.clone() else {
                    continue;
                };
                if first_sprint.is_none() {
                    first_sprint = Some(sprint_id.clone());
                }
                let s = load_sprint(tx, &sprint_id)?;
                if matches!(
                    s.status,
                    SprintStatus::Completed | SprintStatus::Cancelled
                ) {
                    return Err(OrgError::invalid(format!(
                        "{} is closed; its tasks can't be moved",
                        s.name
                    )));
                }
                tx.execute(
                    "UPDATE tasks SET sprint_id = NULL, updated_at = ?2 WHERE id = ?1",
                    params![id, sql::ts(now)],
                )
                .map_err(sql::err)?;
                removed.push(t.id);
            }
            if removed.is_empty() {
                return Ok(0);
            }
            let entity = first_sprint.expect("a removed task names its sprint");
            ledger::record(
                tx,
                now,
                Entry::new(org_id, actor, "sprint.tasks_removed", "sprint", &entity)
                    .details(json!({ "count": removed.len(), "taskIds": removed })),
            )?;
            Ok(removed.len())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_helpers_are_sane() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        assert!(day_start_utc(d) <= day_start_utc(d + chrono::Duration::days(1)));
    }
}
