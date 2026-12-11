//! Plans, autonomy suggestions and the daily brief (plan/v2
//! 02-ux, 01-product §1.4; features `questions-and-approvals/plan-review`, `goals/*`).
//! Rules are `org_core::plans`.
//!
//! A plan is a `plan` approval on a **planning task** (origin `planning`). Approving
//! creates every task with its dependencies, and closes the planning task, in the
//! decision's own transaction: all or nothing, and a repeated click changes nothing.
//!
//! Kite differs from the plan's wording on the brief: it's computed from the Ledger,
//! not written by a routine. It costs nothing, can't invent anything, and is there
//! the moment Home opens.

use chrono::Duration;
use org_core::approval_rules::{is_open, Decision};
use org_core::plans::{
    autonomy_name, clean_results_needed, suggested_level, validate_items, Plan, PlanItem,
};
use org_core::{
    Actor, AgentStatus, Approval, ApprovalStatus, ApprovalType, Id, Money, OrgError, Result, Task,
    TaskOrigin, TaskStatus, Timestamp,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::Serialize;
use serde_json::json;

use crate::agents::{agents_in, load_agent};
use crate::approvals::{decide_in_tx, insert_approval, load_approval, row_to_approval};
use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{
    add_comment_in_tx, create_task_in_tx, load_task, row_to_task, transition_in_tx, NewTask,
};
use crate::OrgStore;

/// A goal in the tree, with what's happening under it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalRow {
    #[serde(flatten)]
    pub goal: org_core::Goal,
    /// Nesting under its parent, for indenting.
    pub depth: usize,
    pub owner_name: Option<String>,
    pub open_tasks: i64,
    pub done_tasks: i64,
    /// A planning task still working or waiting.
    pub planning_task: Option<PlanningState>,
}

/// Where a goal's planning stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanningState {
    pub task_id: Id,
    pub identifier: String,
    /// A plan is waiting in the Inbox.
    pub awaiting_approval: bool,
}

/// The last day in numbers and a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Brief {
    pub since: Timestamp,
    pub headline: String,
    /// `(identifier, title)` of work finished.
    pub done: Vec<BriefTask>,
    pub in_review: i64,
    pub failed_runs: i64,
    pub spend: Money,
    pub needs_you: i64,
    /// The notification line, decisions first ("3 decisions · $4.10 spent ·
    /// 2 tasks done"); `None` on a quiet day.
    pub line: Option<String>,
    /// Nothing happened, nothing was spent and nothing is waiting.
    pub quiet: bool,
}

/// The last morning brief that went out, as its notification said it, for the
/// Board pack card at the top of the Inbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SentBrief {
    pub sent_at: Timestamp,
    /// The notification's line (or the headline, for briefs sent before v59).
    pub line: String,
    pub headline: String,
    pub decisions: i64,
    pub spend: Money,
    pub in_review: i64,
    pub failed_runs: i64,
    /// Work finished in the brief's window, newest first (at most 5).
    pub done: Vec<BriefTask>,
    /// How many tasks finished in all.
    pub done_count: i64,
}

/// A finished task in the brief.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefTask {
    pub task_id: Id,
    pub identifier: String,
    pub title: String,
}

/// "This agent has earned more room", for the Board to accept or dismiss.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutonomySuggestion {
    pub agent_id: Id,
    pub agent_name: String,
    pub from_level: u8,
    pub to_level: u8,
    pub to_name: String,
    /// The record it's based on, in words.
    pub reason: String,
}

fn assignable(c: &Connection, org_id: &str) -> Result<Vec<Id>> {
    Ok(agents_in(c, org_id)?
        .into_iter()
        .filter(|a| {
            !matches!(
                a.status,
                AgentStatus::Terminated | AgentStatus::PendingApproval
            )
        })
        .map(|a| a.id)
        .collect())
}

fn plan_of(a: &Approval) -> Result<Plan> {
    if a.kind != ApprovalType::Plan {
        return Err(OrgError::invalid("That isn't a plan"));
    }
    serde_json::from_value(a.payload.clone())
        .map_err(|e| OrgError::storage(format!("This plan can't be read: {e}")))
}

fn payload(plan: &Plan) -> serde_json::Value {
    let mut v = serde_json::to_value(plan).unwrap_or_default();
    v["totalEstimate"] = json!(plan.total_estimate());
    v
}

fn open_plan(c: &Connection, task_id: &str) -> Result<Option<Approval>> {
    c.query_row("SELECT * FROM approvals WHERE task_id = ?1 AND type = 'plan' AND status IN ('pending', 'revision_requested') ORDER BY created_at DESC LIMIT 1", [task_id], row_to_approval).optional().map_err(sql::err)
}

/// Create the plan's tasks and close its planning task. Called by the decision's
/// transaction. A task that can't be created (say its agent was terminated since)
/// rolls the approval back, so the Board can fix the plan.
pub(crate) fn apply_plan_decision(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    a: &Approval,
    decision: Decision,
) -> Result<()> {
    let Some(planning) = &a.task_id else {
        return Ok(());
    };
    let t = load_task(tx, planning)?;
    if decision == Decision::Reject {
        if !t.status.is_terminal() {
            transition_in_tx(tx, now, actor, planning, TaskStatus::Cancelled, None)?;
        }
        // Rejected: its ghosts come off the Map.
        if let Some(g) = &t.goal_id {
            tx.execute("DELETE FROM map_proposals WHERE goal_id = ?1", [g])
                .map_err(sql::err)?;
            // Findings it took on are back to needing someone.
            tx.execute("UPDATE findings SET goal_id = NULL WHERE goal_id = ?1", [g])
                .map_err(sql::err)?;
        }
        return Ok(());
    }
    let plan = plan_of(a)?;
    validate_items(&plan.items, &assignable(tx, &a.org_id)?)
        .map_err(|e| OrgError::conflict(format!("This plan needs a fix first: {e}"), None))?;
    let mut created: Vec<Id> = Vec::with_capacity(plan.items.len());
    for item in &plan.items {
        let task = create_task_in_tx(
            tx,
            now,
            actor,
            NewTask {
                org_id: a.org_id.clone(),
                title: item.title.trim().to_string(),
                description: item.description.clone(),
                goal_id: Some(plan.goal_id.clone()),
                sprint_id: plan.sprint_id.clone(),
                project_id: t.project_id.clone(),
                priority: item.priority,
                assignee_agent_id: Some(item.assignee_agent_id.clone()),
                origin: Some(TaskOrigin::Plan),
                ..Default::default()
            },
        )?
        .task;
        for d in &item.depends_on {
            tx.execute("INSERT INTO task_blockers (org_id, task_id, blocked_by, created_at) VALUES (?1, ?2, ?3, ?4)", params![a.org_id, task.id, created[*d], sql::ts(now)]).map_err(sql::err)?;
        }
        created.push(task.id);
    }
    tx.execute(
        "UPDATE goals SET status = 'active', updated_at = ?2 WHERE id = ?1 AND status = 'planned'",
        params![plan.goal_id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    add_comment_in_tx(
        tx,
        now,
        actor,
        planning,
        &format!("Plan approved: {} tasks created.", created.len()),
        None,
    )?;
    if t.status == TaskStatus::Blocked {
        transition_in_tx(tx, now, actor, planning, TaskStatus::InProgress, None)?;
    }
    if !load_task(tx, planning)?.status.is_terminal() {
        transition_in_tx(tx, now, actor, planning, TaskStatus::Done, None)?;
    }
    Ok(())
}

impl OrgStore {
    /// Open a planning task for a goal, for its owner or the given lead. Refused
    /// if one is already open, so a double click can't start two.
    pub fn start_planning(
        &self,
        actor: &Actor,
        goal_id: &Id,
        lead: &Id,
        request: String,
        project_id: Option<Id>,
        sprint_id: Option<&Id>,
    ) -> Result<Task> {
        self.write(|tx, now| {
            let goal = crate::work::load_goal(tx, goal_id)?;
            if let Some(sprint) = sprint_id {
                crate::sprints::check_sprint_change(tx, &goal.org_id, None, Some(sprint))?;
                let s = crate::sprints::load_sprint(tx, sprint)?;
                if s.goal_id.as_ref().is_some_and(|linked| linked != goal_id) {
                    return Err(OrgError::invalid(
                        "That sprint is for a different goal",
                    ));
                }
            }
            let existing: Option<String> = tx
                .query_row("SELECT identifier FROM tasks WHERE goal_id = ?1 AND origin = 'planning' AND status NOT IN ('done', 'cancelled')", [goal_id], |r| r.get(0))
                .optional()
                .map_err(sql::err)?;
            if let Some(i) = existing {
                return Err(OrgError::conflict(format!("{i} is already planning this goal"), None));
            }
            if load_agent(tx, lead)?.org_id != goal.org_id {
                return Err(OrgError::invalid("That agent belongs to another org"));
            }
            let task = create_task_in_tx(
                tx,
                now,
                actor,
                NewTask { org_id: goal.org_id.clone(), title: format!("Plan: {}", goal.title), description: Some(request), goal_id: Some(goal_id.clone()), project_id, assignee_agent_id: Some(lead.clone()), origin: Some(TaskOrigin::Planning), ..Default::default() },
            )?
            .task;
            if let Some(sprint) = sprint_id {
                // A pointer only: the planning task is never committed work.
                tx.execute(
                    "UPDATE tasks SET plan_sprint_id = ?2 WHERE id = ?1",
                    params![task.id, sprint],
                )
                .map_err(sql::err)?;
            }
            Ok(task)
        })
    }

    /// An agent submits its plan from a planning task: new, or the next revision.
    pub fn submit_plan(
        &self,
        actor: &Actor,
        task_id: &Id,
        summary: &str,
        items: Vec<PlanItem>,
    ) -> Result<Approval> {
        self.write(|tx, now| {
            let t = load_task(tx, task_id)?;
            if t.origin != TaskOrigin::Planning {
                return Err(OrgError::invalid("Only a planning task can submit a plan"));
            }
            let goal_id = t.goal_id.clone().ok_or_else(|| OrgError::invalid("This planning task has no goal"))?;
            let goal = crate::work::load_goal(tx, &goal_id)?;
            let (sprint_id, sprint_name): (Option<Id>, Option<String>) = tx
                .query_row(
                    "SELECT t.plan_sprint_id, s.name FROM tasks t
                     LEFT JOIN sprints s ON s.id = t.plan_sprint_id
                     WHERE t.id = ?1",
                    [task_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(sql::err)?;
            if let Some(sprint) = &sprint_id {
                crate::sprints::check_sprint_change(tx, &t.org_id, None, Some(sprint))?;
            }
            validate_items(&items, &assignable(tx, &t.org_id)?)?;
            let existing = open_plan(tx, task_id)?;
            let revision = existing.as_ref().and_then(|a| plan_of(a).ok()).map_or(1, |p| p.revision + 1);
            let map_changes: Option<String> = tx.query_row("SELECT change FROM map_proposals WHERE goal_id = ?1", [&goal_id], |r| r.get(0)).optional().map_err(sql::err)?;
            let map_changes = map_changes.and_then(|c| serde_json::from_str(&c).ok());
            let plan = Plan { goal_id, goal_title: goal.title, summary: summary.trim().to_string(), revision, items, sprint_id, sprint_name, map_changes };
            match existing {
                Some(a) => {
                    tx.execute(
                        "UPDATE approvals SET status = 'pending', payload = ?2, decided_by = NULL, decision_note = NULL, decided_at = NULL, updated_at = ?3 WHERE id = ?1",
                        params![a.id, payload(&plan).to_string(), sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                    ledger::record(tx, now, Entry::new(&t.org_id, actor, "approval.resubmitted", "approval", &a.id).details(json!({ "revision": revision })))?;
                    load_approval(tx, &a.id)
                }
                None => insert_approval(tx, now, &t.org_id, actor, ApprovalType::Plan, Some(task_id), payload(&plan)),
            }
        })
    }

    /// The Board edits a plan before approving. `expected_revision` is what they
    /// were looking at; a stale one is a conflict.
    pub fn edit_plan(
        &self,
        actor: &Actor,
        approval_id: &Id,
        items: Vec<PlanItem>,
        expected_revision: i64,
    ) -> Result<Approval> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board can edit a plan under review",
            ));
        }
        self.write(|tx, now| {
            let a = load_approval(tx, approval_id)?;
            let mut plan = plan_of(&a)?;
            if a.status != ApprovalStatus::Pending {
                return Err(OrgError::conflict(
                    "This plan is no longer waiting for you",
                    None,
                ));
            }
            if plan.revision != expected_revision {
                return Err(OrgError::conflict(
                    "The plan changed while you were editing. Look it over again.",
                    None,
                ));
            }
            validate_items(&items, &assignable(tx, &a.org_id)?)?;
            plan.items = items;
            plan.revision += 1;
            tx.execute(
                "UPDATE approvals SET payload = ?2, updated_at = ?3 WHERE id = ?1",
                params![approval_id, payload(&plan).to_string(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&a.org_id, actor, "plan.edited", "approval", approval_id)
                    .details(json!({ "revision": plan.revision })),
            )?;
            load_approval(tx, approval_id)
        })
    }

    /// Approve or reject the exact revision the Board read. A repeat changes nothing.
    pub fn decide_plan(
        &self,
        actor: &Actor,
        approval_id: &Id,
        decision: Decision,
        note: Option<&str>,
        expected_revision: i64,
    ) -> Result<crate::approvals::Decided> {
        self.write(|tx, now| {
            let a = load_approval(tx, approval_id)?;
            let plan = plan_of(&a)?;
            if is_open(a.status) && plan.revision != expected_revision {
                return Err(OrgError::conflict(
                    "The plan changed while you were reading it. Look it over again.",
                    None,
                ));
            }
            decide_in_tx(tx, now, actor, approval_id, decision, note)
        })
    }

    /// Ask the planner to rework a plan: a comment it will read, and it's woken.
    pub fn request_plan_changes(
        &self,
        actor: &Actor,
        approval_id: &Id,
        note: &str,
    ) -> Result<Approval> {
        let note = note.trim();
        if note.is_empty() {
            return Err(OrgError::invalid("Say what should change"));
        }
        let a = self.request_revision(actor, approval_id, Some(note))?;
        plan_of(&a)?;
        let Some(task) = a.task_id.clone() else {
            return Ok(a);
        };
        self.write(|tx, now| {
            add_comment_in_tx(
                tx,
                now,
                actor,
                &task,
                &format!("Please change the plan: {note}"),
                None,
            )?;
            if load_task(tx, &task)?.status == TaskStatus::Blocked {
                transition_in_tx(tx, now, actor, &task, TaskStatus::Todo, None)?;
            }
            load_approval(tx, approval_id)
        })
    }

    /// The plan a planning task has open, if any. Its turn ending parks the task on this.
    pub fn open_plan(&self, task_id: &str) -> Result<Option<Approval>> {
        self.read(|c| open_plan(c, task_id))
    }

    /// Goals as a tree (children under parents), with counts and planning state.
    pub fn goal_rows(&self, org_id: &str) -> Result<Vec<GoalRow>> {
        let goals = self.goals(org_id)?;
        self.read(|c| {
            let names: std::collections::HashMap<Id, String> = agents_in(c, org_id)?.into_iter().map(|a| (a.id, a.name)).collect();
            let mut out = Vec::with_capacity(goals.len());
            fn walk(c: &Connection, parent: Option<&str>, depth: usize, goals: &[org_core::Goal], names: &std::collections::HashMap<Id, String>, out: &mut Vec<GoalRow>) -> Result<()> {
                for g in goals.iter().filter(|g| g.parent_id.as_deref() == parent) {
                    let (open, done): (i64, i64) = c
                        .query_row(
                            "SELECT COALESCE(SUM(status NOT IN ('done', 'cancelled')), 0), COALESCE(SUM(status = 'done'), 0) FROM tasks WHERE goal_id = ?1 AND origin <> 'planning' AND conversation_agent_id IS NULL",
                            [&g.id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .map_err(sql::err)?;
                    let planning = c.query_row("SELECT * FROM tasks WHERE goal_id = ?1 AND origin = 'planning' AND status NOT IN ('done', 'cancelled') LIMIT 1", [&g.id], row_to_task).optional().map_err(sql::err)?;
                    let planning_task = match planning {
                        Some(t) => Some(PlanningState { awaiting_approval: open_plan(c, &t.id)?.is_some_and(|a| a.status == ApprovalStatus::Pending), task_id: t.id, identifier: t.identifier }),
                        None => None,
                    };
                    out.push(GoalRow { owner_name: g.owner_agent_id.as_ref().and_then(|o| names.get(o).cloned()), goal: g.clone(), depth, open_tasks: open, done_tasks: done, planning_task });
                    walk(c, Some(&g.id), depth + 1, goals, names, out)?;
                }
                Ok(())
            }
            walk(c, None, 0, &goals, &names, &mut out)?;
            Ok(out)
        })
    }

    /// What happened since `since`, and what's waiting now.
    pub fn brief(&self, org_id: &str, since: Timestamp) -> Result<Brief> {
        let needs_you = self.dashboard(org_id)?.needs_you;
        self.read(|c| {
            let at = sql::ts(since);
            let mut stmt = c
                .prepare("SELECT id, identifier, title FROM tasks WHERE org_id = ?1 AND status = 'done' AND completed_at >= ?2 AND origin NOT IN ('planning', 'status_card', 'skill_test', 'map_build') AND conversation_agent_id IS NULL ORDER BY completed_at DESC LIMIT 20")
                .map_err(sql::err)?;
            let done: Vec<BriefTask> = stmt
                .query_map(params![org_id, at], |r| Ok(BriefTask { task_id: r.get(0)?, identifier: r.get(1)?, title: r.get(2)? }))
                .map_err(sql::err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(sql::err)?;
            let count = |q: &str| -> Result<i64> { c.query_row(q, params![org_id, at], |r| r.get(0)).map_err(sql::err) };
            let in_review: i64 = c.query_row("SELECT COUNT(*) FROM tasks WHERE org_id = ?1 AND status = 'in_review' AND conversation_agent_id IS NULL", [org_id], |r| r.get(0)).map_err(sql::err)?;
            let failed_runs = count("SELECT COUNT(*) FROM runs WHERE org_id = ?1 AND status IN ('failed', 'timed_out') AND finished_at >= ?2")?;
            let spend = Money(count("SELECT COALESCE(SUM(cost_micros), 0) FROM cost_events WHERE org_id = ?1 AND occurred_at >= ?2")?);
            let mut parts = Vec::new();
            let plural = |n: i64, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
            if !done.is_empty() {
                parts.push(format!("{} finished", plural(done.len() as i64, "task", "tasks")));
            }
            if in_review > 0 {
                parts.push(format!("{} to review", plural(in_review, "result", "results")));
            }
            if needs_you > 0 {
                parts.push(format!("{} for you", plural(needs_you, "decision", "decisions")));
            }
            if failed_runs > 0 {
                parts.push(format!("{} failed", plural(failed_runs, "run", "runs")));
            }
            let line = org_core::plans::brief_line(needs_you, spend, done.len() as i64, in_review, failed_runs);
            let quiet = line.is_none();
            let headline = if parts.is_empty() {
                if quiet { "Nothing new since yesterday.".to_string() } else { format!("{spend} spent, nothing finished yet.") }
            } else {
                format!("{}.", parts.join(", "))
            };
            Ok(Brief { since, headline, done, in_review, failed_runs, spend, needs_you, line, quiet })
        })
    }

    /// When the last brief went out for this org.
    pub fn last_brief_at(&self, org_id: &str) -> Result<Option<Timestamp>> {
        let raw: Option<String> = self.read(|c| c.query_row("SELECT created_at FROM ledger WHERE org_id = ?1 AND action = 'brief.sent' ORDER BY seq DESC LIMIT 1", [org_id], |r| r.get(0)).optional().map_err(sql::err))?;
        Ok(raw
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
            .map(|d| d.with_timezone(&chrono::Utc)))
    }

    /// Record that the morning brief went out (the notification comes from this entry).
    pub fn record_brief(&self, org_id: &Id, brief: &Brief) -> Result<()> {
        self.write(|tx, now| {
            ledger::record(
                tx,
                now,
                Entry::new(org_id, &Actor::System, "brief.sent", "org", org_id).details(json!({
                    "headline": brief.headline,
                    "line": brief.line,
                    "decisions": brief.needs_you,
                    "spend": brief.spend,
                    "inReview": brief.in_review,
                    "failedRuns": brief.failed_runs,
                    "doneCount": brief.done.len(),
                    "done": brief.done.iter().take(5).map(|t| json!({ "taskId": t.task_id, "identifier": t.identifier, "title": t.title })).collect::<Vec<_>>(),
                })),
            )
        })
    }

    /// The last morning brief that went out for this org, as it was sent; `None`
    /// before the first one.
    pub fn last_brief(&self, org_id: &str) -> Result<Option<SentBrief>> {
        let row: Option<(String, String)> = self.read(|c| {
            c.query_row(
                "SELECT created_at, details FROM ledger WHERE org_id = ?1 AND action = 'brief.sent' ORDER BY seq DESC LIMIT 1",
                [org_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(sql::err)
        })?;
        let Some((at, details)) = row else { return Ok(None) };
        let d: serde_json::Value = serde_json::from_str(&details).unwrap_or_default();
        let int = |k: &str| d.get(k).and_then(serde_json::Value::as_i64).unwrap_or(0);
        let text = |k: &str| d.get(k).and_then(serde_json::Value::as_str).map(str::to_string);
        let headline = text("headline").unwrap_or_default();
        let done: Vec<BriefTask> = d
            .get("done")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|t| {
                        Some(BriefTask {
                            task_id: t.get("taskId")?.as_str()?.to_string(),
                            identifier: t.get("identifier")?.as_str()?.to_string(),
                            title: t.get("title")?.as_str()?.to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Some(SentBrief {
            sent_at: chrono::DateTime::parse_from_rfc3339(&at).map(|d| d.with_timezone(&chrono::Utc)).map_err(|_| OrgError::storage("a brief's time is unreadable"))?,
            line: text("line").unwrap_or_else(|| headline.clone()),
            headline,
            decisions: int("decisions"),
            spend: Money(int("spend")),
            in_review: int("inReview"),
            failed_runs: int("failedRuns"),
            done_count: int("doneCount").max(done.len() as i64),
            done,
        }))
    }

    /// The last day's brief, for Home.
    pub fn brief_last_day(&self, org_id: &str) -> Result<Brief> {
        self.brief(org_id, self.now() - Duration::hours(24))
    }

    /// Agents whose clean record since their last rejection supports more autonomy,
    /// unless the Board already said no at this level with nothing rejected since.
    pub fn autonomy_suggestions(&self, org_id: &str) -> Result<Vec<AutonomySuggestion>> {
        self.read(|c| {
            let mut out = Vec::new();
            for a in agents_in(c, org_id)? {
                if matches!(a.status, AgentStatus::Terminated | AgentStatus::PendingApproval) || clean_results_needed(a.autonomy).is_none() {
                    continue;
                }
                // The last result the Board sent back or threw away, or a refused tool call.
                let rejected: Option<String> = c
                    .query_row(
                        "SELECT MAX(at) FROM (
                             SELECT l.created_at AS at FROM ledger l JOIN tasks t ON t.id = l.entity_id
                             WHERE l.action = 'task.status_changed' AND l.actor_type = 'board' AND t.assignee_agent_id = ?1
                               AND json_extract(l.details, '$.from') = 'in_review' AND json_extract(l.details, '$.to') IN ('in_progress', 'cancelled')
                             UNION ALL
                             SELECT decided_at FROM approvals WHERE type = 'tool_call' AND status = 'rejected' AND json_extract(payload, '$.agentId') = ?1)",
                        [&a.id],
                        |r| r.get(0),
                    )
                    .map_err(sql::err)?;
                let since = rejected.clone().unwrap_or_default();
                let clean: i64 = c
                    .query_row(
                        "SELECT COUNT(*) FROM tasks WHERE assignee_agent_id = ?1 AND status = 'done' AND completed_at > ?2 AND origin NOT IN ('planning', 'status_card', 'skill_test', 'map_build') AND conversation_agent_id IS NULL",
                        params![a.id, since],
                        |r| r.get(0),
                    )
                    .map_err(sql::err)?;
                let Some(to) = suggested_level(a.autonomy, clean) else { continue };
                let dismissed: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM autonomy_dismissals WHERE agent_id = ?1 AND to_level = ?2)", params![a.id, to as i64], |r| r.get(0)).map_err(sql::err)?;
                if dismissed {
                    continue;
                }
                out.push(AutonomySuggestion {
                    agent_name: a.name.clone(),
                    from_level: a.autonomy,
                    to_level: to,
                    to_name: autonomy_name(to).to_string(),
                    reason: format!("{clean} tasks accepted{} — move to {}?", if rejected.is_some() { " since the last rejection" } else { ", 0 rejected" }, autonomy_name(to)),
                    agent_id: a.id,
                });
            }
            Ok(out)
        })
    }

    /// "Not now": don't suggest this level for this agent again.
    pub fn dismiss_autonomy_suggestion(
        &self,
        actor: &Actor,
        agent_id: &Id,
        to_level: u8,
    ) -> Result<()> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board decides on autonomy"));
        }
        self.write(|tx, now| {
            let a = load_agent(tx, agent_id)?;
            tx.execute("INSERT OR IGNORE INTO autonomy_dismissals (agent_id, to_level, created_at) VALUES (?1, ?2, ?3)", params![agent_id, to_level as i64, sql::ts(now)]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&a.org_id, actor, "agent.autonomy_suggestion_dismissed", "agent", agent_id).agent(agent_id).details(json!({ "toLevel": to_level })))
        })
    }
}
