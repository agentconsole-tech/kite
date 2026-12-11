//! Tasks (`issues`, `issue_comments`, `issue_relations`,
//! `issue_create_idempotency_keys`; features `tasks/*`,
//! `task-coordination/delegation`, `task-coordination/dependencies`,
//! `task-coordination/signoff`; SPEC-implementation §8.2, §10.4.1).
//!
//! - **Create.** The org's counter is incremented in the same transaction,
//!   so `KIT-42` is never handed out twice. A task can start from a prompt
//!   alone: the title is the prompt's first line (a "short prompt
//!   slice as its initial title"). An idempotency key makes retries safe.
//! - **Status** goes through `org_core::task_rules`, and the write is guarded
//!   by `status_version`, so a stale editor gets a conflict instead of
//!   silently undoing someone else's change. `in_review → done` also checks
//!   the review policy.
//! - **Checkout** is one UPDATE whose WHERE clause *is* the rule; the pure
//!   `task_rules::check_checkout` only explains a refusal.
//! - **Blockers** (task A is blocked by B) reject cycles. When a blocker
//!   finishes, [`OrgStore::unblocked_by`] lists work that can now start.

use org_core::agent_rules::{self, Assignability};
use org_core::review_policy;
use org_core::task_rules::{self, DEFAULT_CHECKOUT_FROM};
use org_core::{
    Actor, Comment, Id, OrgError, Result, ReviewPolicy, Task, TaskOrigin, TaskPriority, TaskStatus,
    Timestamp,
};
use rusqlite::{
    params, params_from_iter, types::Value, Connection, OptionalExtension, Row, Transaction,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::work::{check_agent_in_org, check_goal_link, load_project};
use crate::OrgStore;

/// What creating a task takes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewTask {
    pub org_id: Id,
    /// May be empty when `description` is given.
    pub title: String,
    pub description: Option<String>,
    pub project_id: Option<Id>,
    pub goal_id: Option<Id>,
    /// The sprint this task is committed to, when it is being planned into one.
    pub sprint_id: Option<Id>,
    pub parent_id: Option<Id>,
    pub priority: Option<TaskPriority>,
    pub review_policy: Option<ReviewPolicy>,
    pub assignee_agent_id: Option<Id>,
    /// `me` = the Board.
    pub assignee_user_id: Option<Id>,
    /// Defaults to `todo` when assigned, `backlog` otherwise.
    pub status: Option<TaskStatus>,
    pub origin: Option<TaskOrigin>,
    pub billing_code: Option<String>,
    pub idempotency_key: Option<String>,
}

/// A created or patched task, with any warning for the Board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedTask {
    pub task: Task,
    /// True when an earlier create with the same idempotency key is returned.
    pub deduplicated: bool,
    /// Shown next to an inline Resume (e.g. "CTO is paused…").
    pub warning: Option<String>,
}

/// Task fields to change; `Some(None)` clears a field.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskPatch {
    pub title: Option<String>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub description: Option<Option<String>>,
    pub priority: Option<TaskPriority>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub review_policy: Option<Option<ReviewPolicy>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub project_id: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub goal_id: Option<Option<Id>>,
    /// `Some(None)` takes the task out of its sprint.
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub sprint_id: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub assignee_agent_id: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub assignee_user_id: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub billing_code: Option<Option<String>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub worktree_path: Option<Option<String>>,
}

/// List filters (Work → Tasks). Keyset paging on `(updated_at, id)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskQuery {
    pub org_id: Id,
    pub statuses: Vec<TaskStatus>,
    pub assignee_agent_id: Option<Id>,
    pub assignee_user_id: Option<Id>,
    pub project_id: Option<Id>,
    pub goal_id: Option<Id>,
    /// `Some(None)` = only tasks with no sprint; `None` = any sprint.
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub sprint_id: Option<Option<Id>>,
    /// `Some(None)` = top-level tasks only.
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub parent_id: Option<Option<Id>>,
    /// Matches identifier or title (case-insensitive substring).
    pub search: Option<String>,
    pub after: Option<TaskCursor>,
    pub limit: Option<u32>,
}

/// Keyset cursor for task lists (by `updated_at`, then id).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCursor {
    pub updated_at: Timestamp,
    pub id: Id,
}

/// One page of tasks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPage {
    pub tasks: Vec<Task>,
    pub next: Option<TaskCursor>,
}

pub(crate) fn row_to_task(r: &Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        identifier: r.get("identifier")?,
        number: r.get("number")?,
        project_id: r.get("project_id")?,
        goal_id: r.get("goal_id")?,
        sprint_id: r.get("sprint_id")?,
        parent_id: r.get("parent_id")?,
        title: r.get("title")?,
        description: r.get("description")?,
        status: sql::get_enum(r, "status", TaskStatus::parse)?,
        status_version: r.get("status_version")?,
        priority: sql::get_enum(r, "priority", TaskPriority::parse)?,
        review_policy: sql::get_enum_opt(r, "review_policy", ReviewPolicy::parse)?,
        assignee_agent_id: r.get("assignee_agent_id")?,
        assignee_user_id: r.get("assignee_user_id")?,
        created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
        origin: sql::get_enum(r, "origin", TaskOrigin::parse)?,
        request_depth: r.get("request_depth")?,
        billing_code: r.get("billing_code")?,
        checkout_run_id: r.get("checkout_run_id")?,
        execution_run_id: r.get("execution_run_id")?,
        execution_locked_at: sql::get_ts_opt(r, "execution_locked_at")?,
        worktree_path: r.get("worktree_path")?,
        started_at: sql::get_ts_opt(r, "started_at")?,
        completed_at: sql::get_ts_opt(r, "completed_at")?,
        cancelled_at: sql::get_ts_opt(r, "cancelled_at")?,
        conversation_agent_id: r.get("conversation_agent_id")?,
        handoff_from_id: r.get("handoff_from_id")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

pub(crate) fn row_to_comment(r: &Row<'_>) -> rusqlite::Result<Comment> {
    Ok(Comment {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        author: sql::get_actor(r, "author_type", "author_id")?,
        body: r.get("body")?,
        run_id: r.get("run_id")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

pub(crate) fn load_comment(conn: &Connection, id: &str) -> Result<Comment> {
    conn.query_row("SELECT * FROM comments WHERE id = ?1", [id], row_to_comment)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Comment"))
}

pub(crate) fn load_task(conn: &Connection, id: &str) -> Result<Task> {
    conn.query_row("SELECT * FROM tasks WHERE id = ?1", [id], row_to_task)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Task"))
}

/// First line of the prompt, at most 80 characters.
pub fn title_from_prompt(prompt: &str) -> String {
    let line = prompt
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut title: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        title = title.trim_end().to_string();
        title.push('…');
    }
    title
}

/// Warning (not an error) when work goes to a paused agent.
fn assignment_warning(
    conn: &Connection,
    org_id: &str,
    agent_id: Option<&str>,
) -> Result<Option<String>> {
    let Some(a) = agent_id else { return Ok(None) };
    let agent = load_agent(conn, a)?;
    if agent.org_id != org_id {
        return Err(OrgError::invalid("That agent belongs to another org"));
    }
    Ok(
        match agent_rules::check_assignable(agent.status, &agent.name)? {
            Assignability::Ok => None,
            Assignability::OkButPaused => Some(format!(
                "{} is paused and won't start this task until resumed",
                agent.name
            )),
        },
    )
}

fn check_parent(conn: &Connection, org_id: &str, parent_id: Option<&str>) -> Result<Option<Task>> {
    let Some(p) = parent_id else { return Ok(None) };
    let parent = load_task(conn, p)?;
    if parent.org_id != org_id {
        return Err(OrgError::invalid(
            "A subtask must be in the same org as its parent",
        ));
    }
    Ok(Some(parent))
}

fn check_project(conn: &Connection, org_id: &str, project_id: Option<&str>) -> Result<()> {
    if let Some(p) = project_id {
        if load_project(conn, p)?.org_id != org_id {
            return Err(OrgError::invalid("That project belongs to another org"));
        }
    }
    Ok(())
}

impl OrgStore {
    /// Create a task: next identifier from the org's counter, a title from the prompt
    /// if none is given, and a replay for a repeated idempotency key.
    pub fn create_task(&self, actor: &Actor, new: NewTask) -> Result<CreatedTask> {
        self.write(|tx, now| create_task_in_tx(tx, now, actor, new))
    }

    /// One task.
    pub fn task(&self, id: &str) -> Result<Task> {
        self.read(|c| load_task(c, id))
    }

    /// A task by identifier (e.g. `KITE-12`).
    pub fn task_by_identifier(&self, identifier: &str) -> Result<Task> {
        self.read(|c| {
            c.query_row(
                "SELECT * FROM tasks WHERE identifier = ?1",
                [identifier.trim().to_ascii_uppercase()],
                row_to_task,
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found("Task"))
        })
    }

    /// Tasks that still remember where their local worktree was.
    pub fn tasks_with_worktrees(&self) -> Result<usize> {
        self.read(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM tasks WHERE worktree_path IS NOT NULL",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as usize)
            .map_err(sql::err)
        })
    }

    /// Forget every task's worktree path, after the folders were cleaned. This is
    /// local-only state, so the tasks' `updated_at` and history don't move; a run
    /// prepares a fresh worktree and stores its path again.
    pub fn clear_worktree_paths(&self) -> Result<usize> {
        self.write(|tx, _now| {
            tx.execute(
                "UPDATE tasks SET worktree_path = NULL WHERE worktree_path IS NOT NULL",
                [],
            )
            .map_err(sql::err)
        })
    }

    /// Most recently touched first.
    pub fn tasks(&self, q: &TaskQuery) -> Result<TaskPage> {
        let limit = q.limit.unwrap_or(100).clamp(1, 500);
        // Conversations are tasks underneath, never in a task list.
        let mut clauses = vec![
            "org_id = ?".to_string(),
            "conversation_agent_id IS NULL".to_string(),
            "origin NOT IN ('status_card', 'skill_test', 'map_build')".to_string(),
        ];
        let mut args: Vec<Value> = vec![q.org_id.clone().into()];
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
        for (col, v) in [
            ("assignee_agent_id", &q.assignee_agent_id),
            ("assignee_user_id", &q.assignee_user_id),
            ("project_id", &q.project_id),
            ("goal_id", &q.goal_id),
        ] {
            if let Some(v) = v {
                clauses.push(format!("{col} = ?"));
                args.push(v.clone().into());
            }
        }
        match &q.sprint_id {
            Some(Some(s)) => {
                clauses.push("sprint_id = ?".into());
                args.push(s.clone().into());
            }
            Some(None) => clauses.push("sprint_id IS NULL".into()),
            None => {}
        }
        match &q.parent_id {
            Some(Some(p)) => {
                clauses.push("parent_id = ?".into());
                args.push(p.clone().into());
            }
            Some(None) => clauses.push("parent_id IS NULL".into()),
            None => {}
        }
        if let Some(s) = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let escaped = s
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            clauses.push("(identifier LIKE ? ESCAPE '\\' OR title LIKE ? ESCAPE '\\')".into());
            args.push(format!("%{escaped}%").into());
            args.push(format!("%{escaped}%").into());
        }
        if let Some(c) = &q.after {
            clauses.push("(updated_at < ? OR (updated_at = ? AND id < ?))".into());
            args.extend([
                sql::ts(c.updated_at).into(),
                sql::ts(c.updated_at).into(),
                c.id.clone().into(),
            ]);
        }
        args.push(((limit + 1) as i64).into());
        let text = format!(
            "SELECT * FROM tasks WHERE {} ORDER BY updated_at DESC, id DESC LIMIT ?",
            clauses.join(" AND ")
        );
        self.read(|c| {
            let mut stmt = c.prepare(&text).map_err(sql::err)?;
            let mut tasks: Vec<Task> = stmt
                .query_map(params_from_iter(args), row_to_task)
                .map_err(sql::err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(sql::err)?;
            let next = if tasks.len() > limit as usize {
                tasks.truncate(limit as usize);
                tasks.last().map(|t| TaskCursor {
                    updated_at: t.updated_at,
                    id: t.id.clone(),
                })
            } else {
                None
            };
            Ok(TaskPage { tasks, next })
        })
    }

    /// Change a task's fields (not its status: see `transition_task`).
    pub fn update_task(&self, actor: &Actor, id: &Id, p: TaskPatch) -> Result<CreatedTask> {
        self.write(|tx, now| {
            let mut t = load_task(tx, id)?;
            let mut changed = serde_json::Map::new();
            let mut warning = None;
            if let Some(v) = p.title {
                let v = v.trim().to_string();
                if v.is_empty() {
                    return Err(OrgError::invalid("A task needs a title"));
                }
                changed.insert("title".into(), json!(v));
                t.title = v;
            }
            if let Some(v) = p.description {
                changed.insert("description".into(), json!(v.is_some()));
                t.description = v;
            }
            if let Some(v) = p.priority {
                changed.insert("priority".into(), json!(v));
                t.priority = v;
            }
            if let Some(v) = p.review_policy {
                changed.insert("reviewPolicy".into(), json!(v));
                t.review_policy = v;
            }
            if let Some(v) = p.project_id {
                check_project(tx, &t.org_id, v.as_deref())?;
                changed.insert("projectId".into(), json!(v));
                t.project_id = v;
            }
            if let Some(v) = p.goal_id {
                check_goal_link(tx, &t.org_id, v.as_deref())?;
                changed.insert("goalId".into(), json!(v));
                t.goal_id = v;
            }
            if let Some(v) = p.sprint_id {
                if v.is_some() {
                    crate::sprints::check_planable(&t)?;
                }
                crate::sprints::check_sprint_change(tx, &t.org_id, t.sprint_id.as_deref(), v.as_deref())?;
                changed.insert("sprintId".into(), json!(v));
                t.sprint_id = v;
            }
            if let Some(v) = p.assignee_agent_id {
                if v != t.assignee_agent_id {
                    // Reassigning work an agent holds needs a release first.
                    if t.checkout_run_id.is_some() {
                        return Err(OrgError::conflict(format!("{} is checked out by a run; release it before reassigning", t.identifier), t.assignee_agent_id.clone()));
                    }
                    check_agent_in_org(tx, &t.org_id, v.as_deref())?;
                    warning = assignment_warning(tx, &t.org_id, v.as_deref())?;
                    changed.insert("assigneeAgentId".into(), json!(v));
                    t.assignee_agent_id = v;
                }
            }
            if let Some(v) = p.assignee_user_id {
                changed.insert("assigneeUserId".into(), json!(v));
                t.assignee_user_id = v;
            }
            if let Some(v) = p.billing_code {
                let v = org_core::task_rules::normalize_billing_code(v.as_deref())?;
                changed.insert("billingCode".into(), json!(v));
                t.billing_code = v;
            }
            if let Some(v) = p.worktree_path {
                changed.insert("worktreePath".into(), json!(v));
                t.worktree_path = v;
            }
            if changed.is_empty() {
                return Ok(CreatedTask { task: t, deduplicated: false, warning: None });
            }
            tx.execute(
                "UPDATE tasks SET title = ?2, description = ?3, priority = ?4, review_policy = ?5, project_id = ?6, goal_id = ?7,
                     sprint_id = ?8, assignee_agent_id = ?9, assignee_user_id = ?10, billing_code = ?11, worktree_path = ?12, updated_at = ?13
                 WHERE id = ?1",
                params![
                    id,
                    t.title,
                    t.description,
                    t.priority.as_str(),
                    t.review_policy.map(|p| p.as_str()),
                    t.project_id,
                    t.goal_id,
                    t.sprint_id,
                    t.assignee_agent_id,
                    t.assignee_user_id,
                    t.billing_code,
                    t.worktree_path,
                    sql::ts(now),
                ],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&t.org_id, actor, "task.updated", "task", id).agent_opt(t.assignee_agent_id.as_deref()).details(serde_json::Value::Object(changed)))?;
            Ok(CreatedTask { task: load_task(tx, id)?, deduplicated: false, warning })
        })
    }

    /// Change status. `expected_version` is the `statusVersion` the caller
    /// last saw; a mismatch means someone else changed it first.
    pub fn transition_task(
        &self,
        actor: &Actor,
        id: &Id,
        to: TaskStatus,
        expected_version: Option<i64>,
    ) -> Result<Task> {
        self.write(|tx, now| transition_in_tx(tx, now, actor, id, to, expected_version))
    }

    /// Atomic checkout (SPEC-implementation §10.4.1). `expected` defaults to
    /// todo/backlog/blocked/in_review. A task another run holds is refused,
    /// even for the same agent. On refusal the error names who holds it.
    pub fn checkout_task(
        &self,
        agent_id: &Id,
        task_id: &Id,
        run_id: &Id,
        expected: Option<&[TaskStatus]>,
    ) -> Result<Task> {
        let expected = expected.unwrap_or(DEFAULT_CHECKOUT_FROM);
        self.write(|tx, now| {
            let agent = load_agent(tx, agent_id)?;
            let in_list = sql::placeholders(expected.len(), 6);
            let text = format!(
                "UPDATE tasks SET assignee_agent_id = ?2, status = 'in_progress',
                     status_version = status_version + (status <> 'in_progress'),
                     started_at = COALESCE(started_at, ?4), checkout_run_id = ?3, execution_run_id = ?3, execution_locked_at = ?4, updated_at = ?4
                 WHERE id = ?1 AND org_id = ?5
                   AND (assignee_agent_id IS NULL OR assignee_agent_id = ?2)
                   AND (status IN ({in_list}) OR (status = 'in_progress' AND assignee_agent_id = ?2))
                   -- A live run's lock is never taken over, not even by the same agent.
                   AND (execution_run_id IS NULL OR execution_run_id = ?3)
                   AND (checkout_run_id IS NULL OR checkout_run_id = ?3)"
            );
            let mut args: Vec<Value> = vec![task_id.clone().into(), agent_id.clone().into(), run_id.clone().into(), sql::ts(now).into(), agent.org_id.clone().into()];
            args.extend(expected.iter().map(|s| Value::from(s.as_str().to_string())));
            let rows = tx.execute(&text, params_from_iter(args)).map_err(sql::err)?;
            let t = load_task(tx, task_id)?;
            if rows == 0 {
                if t.org_id != agent.org_id {
                    return Err(OrgError::not_found("Task"));
                }
                // Explain why with the pure rule (it refuses exactly when the SQL did).
                task_rules::check_checkout(t.status, t.assignee_agent_id.as_deref(), agent_id, expected)?;
                if let Some(holder) = t.execution_run_id.as_deref().or(t.checkout_run_id.as_deref()) {
                    return Err(OrgError::conflict(format!("{} is already being worked on by run {holder}", t.identifier), t.assignee_agent_id));
                }
                return Err(OrgError::conflict(format!("{} can't be checked out right now", t.identifier), t.assignee_agent_id));
            }
            ledger::record(tx, now, Entry::new(&t.org_id, &Actor::Agent(agent_id.clone()), "task.checked_out", "task", task_id).run(run_id))?;
            Ok(t)
        })
    }

    /// Release (SPEC §10.4.1): clears locks; unfinished work also gives up
    /// its agent, and `in_progress` goes back to `todo`. Refused (Conflict)
    /// while a queued or running run holds the task.
    pub fn release_task(&self, actor: &Actor, task_id: &Id) -> Result<Task> {
        self.write(|tx, now| release_in_tx(tx, now, actor, task_id))
    }

    /// Post on a task's thread. A Board comment also answers requests that give way to a reply.
    pub fn add_comment(
        &self,
        actor: &Actor,
        task_id: &Id,
        body: &str,
        run_id: Option<&str>,
    ) -> Result<Comment> {
        let body = body.trim();
        if body.is_empty() {
            return Err(OrgError::invalid("A comment can't be empty"));
        }
        self.write(|tx, now| add_comment_in_tx(tx, now, actor, task_id, body, run_id))
    }

    /// Oldest first.
    pub fn comments(&self, task_id: &str) -> Result<Vec<Comment>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM comments WHERE task_id = ?1 ORDER BY created_at, rowid")
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([task_id], row_to_comment)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Delete a comment the caller wrote. Only its author can delete it; the
    /// Ledger keeps the deletion (not the body) as the task's history.
    pub fn delete_comment(&self, actor: &Actor, comment_id: &Id) -> Result<Comment> {
        self.write(|tx, now| {
            let c = load_comment(tx, comment_id)?;
            if c.author != *actor {
                return Err(OrgError::forbidden(
                    "Only the person who wrote a comment can delete it",
                ));
            }
            tx.execute("DELETE FROM comments WHERE id = ?1", [comment_id])
                .map_err(sql::err)?;
            tx.execute(
                "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
                params![&c.task_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&c.org_id, actor, "task.comment_deleted", "task", &c.task_id)
                    .details(json!({ "commentId": &c.id })),
            )?;
            Ok(c)
        })
    }

    /// `task_id` can't finish before `blocked_by` (no cycles, same org).
    pub fn add_blocker(&self, actor: &Actor, task_id: &Id, blocked_by: &Id) -> Result<()> {
        if task_id == blocked_by {
            return Err(OrgError::invalid("A task can't block itself"));
        }
        self.write(|tx, now| {
            let t = load_task(tx, task_id)?;
            let b = load_task(tx, blocked_by)?;
            if t.org_id != b.org_id {
                return Err(OrgError::invalid("Blockers must be in the same org"));
            }
            // Adding this edge deadlocks when `blocked_by` already waits on
            // `task_id`, through *any* kind of wait: a dependency, a parked
            // parent's delegated child, or a review that needs the parent's
            // run. Checking dependencies alone let a blocker close a loop
            // through the other two (A parks on B's task, B is blocked by C,
            // and C is in review waiting on A).
            if crate::waits::waits_on(tx, blocked_by, task_id)? {
                return Err(OrgError::invalid(format!(
                    "That would deadlock: {} already waits on {} through other work.",
                    b.identifier, t.identifier
                )));
            }
            let inserted = tx
                .execute(
                    "INSERT OR IGNORE INTO task_blockers (org_id, task_id, blocked_by, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![t.org_id, task_id, blocked_by, sql::ts(now)],
                )
                .map_err(sql::err)?;
            if inserted > 0 {
                ledger::record(tx, now, Entry::new(&t.org_id, actor, "task.blocker_added", "task", task_id).details(json!({ "blockedBy": b.identifier })))?;
            }
            Ok(())
        })
    }

    /// Remove a dependency.
    pub fn remove_blocker(&self, actor: &Actor, task_id: &Id, blocked_by: &Id) -> Result<()> {
        self.write(|tx, now| {
            let t = load_task(tx, task_id)?;
            let removed = tx
                .execute(
                    "DELETE FROM task_blockers WHERE task_id = ?1 AND blocked_by = ?2",
                    params![task_id, blocked_by],
                )
                .map_err(sql::err)?;
            if removed > 0 {
                ledger::record(
                    tx,
                    now,
                    Entry::new(&t.org_id, actor, "task.blocker_removed", "task", task_id)
                        .details(json!({ "blockedBy": blocked_by })),
                )?;
            }
            Ok(())
        })
    }

    /// Unfinished tasks this one is waiting on.
    pub fn open_blockers(&self, task_id: &str) -> Result<Vec<Task>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT t.* FROM task_blockers b JOIN tasks t ON t.id = b.blocked_by
                     WHERE b.task_id = ?1 AND t.status NOT IN ('done', 'cancelled') ORDER BY t.number",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([task_id], row_to_task).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One task and every descendant, for a generated dependency map.
    /// `UNION` (not `ALL`) makes a malformed parent cycle terminate.
    pub fn task_tree(&self, root_id: &str) -> Result<Vec<Task>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "WITH RECURSIVE tree(id) AS (
                         SELECT ?1
                         UNION
                         SELECT t.id FROM tasks t JOIN tree ON t.parent_id = tree.id
                     )
                     SELECT t.* FROM tasks t JOIN tree ON t.id = tree.id ORDER BY t.number",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([root_id], row_to_task).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Blocker edges where both ends are inside `root_id`'s tree.
    pub fn blockers_in_tree(&self, root_id: &str) -> Result<Vec<(Id, Id)>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "WITH RECURSIVE tree(id) AS (
                         SELECT ?1
                         UNION
                         SELECT t.id FROM tasks t JOIN tree ON t.parent_id = tree.id
                     )
                     SELECT b.task_id, b.blocked_by FROM task_blockers b
                     JOIN tree a ON a.id = b.task_id
                     JOIN tree z ON z.id = b.blocked_by",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([root_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Tasks that were waiting on `finished_task_id` and now have no open
    /// blockers (the engine wakes their assignees).
    pub fn unblocked_by(&self, finished_task_id: &str) -> Result<Vec<Task>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT t.* FROM task_blockers b JOIN tasks t ON t.id = b.task_id
                     WHERE b.blocked_by = ?1 AND t.status NOT IN ('done', 'cancelled')
                       AND NOT EXISTS (
                           SELECT 1 FROM task_blockers b2 JOIN tasks o ON o.id = b2.blocked_by
                           WHERE b2.task_id = t.id AND o.status NOT IN ('done', 'cancelled'))
                     ORDER BY t.number",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([finished_task_id], row_to_task)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}

/// A status change inside the caller's transaction. Closing a task (done or
/// cancelled) also closes its open questions and confirmations.
/// Create a task inside the caller's transaction (see [`OrgStore::create_task`]).
pub(crate) fn create_task_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    new: NewTask,
) -> Result<CreatedTask> {
    let title = match new.title.trim() {
        "" => title_from_prompt(new.description.as_deref().unwrap_or("")),
        t => t.to_string(),
    };
    if title.is_empty() {
        return Err(OrgError::invalid(
            "Describe the task: give it a title or a request",
        ));
    }
    let org = load_org(tx, &new.org_id)?;
    // Same key + same request → the first task; different request → conflict.
    let request = serde_json::to_string(&json!({
        "title": title, "description": new.description, "projectId": new.project_id, "parentId": new.parent_id,
        "assigneeAgentId": new.assignee_agent_id, "assigneeUserId": new.assignee_user_id,
    }))
    .unwrap_or_default();
    if let Some(key) = &new.idempotency_key {
        let found: Option<(String, String)> = tx
            .query_row(
                "SELECT task_id, request FROM task_idempotency WHERE org_id = ?1 AND key = ?2",
                params![org.id, key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(sql::err)?;
        if let Some((task_id, earlier)) = found {
            if earlier != request {
                return Err(OrgError::conflict(
                    "This idempotency key was already used for a different task",
                    Some(task_id),
                ));
            }
            return Ok(CreatedTask {
                task: load_task(tx, &task_id)?,
                deduplicated: true,
                warning: None,
            });
        }
    }
    check_project(tx, &org.id, new.project_id.as_deref())?;
    check_goal_link(tx, &org.id, new.goal_id.as_deref())?;
    let parent = check_parent(tx, &org.id, new.parent_id.as_deref())?;
    let warning = assignment_warning(tx, &org.id, new.assignee_agent_id.as_deref())?;

    let status = new.status.unwrap_or(
        if new.assignee_agent_id.is_some() || new.assignee_user_id.is_some() {
            TaskStatus::Todo
        } else {
            TaskStatus::Backlog
        },
    );
    if !matches!(status, TaskStatus::Backlog | TaskStatus::Todo) {
        return Err(OrgError::invalid("New tasks start in backlog or todo"));
    }
    // Delegation depth and billing code follow the parent.
    let request_depth = match (&parent, actor) {
        (Some(p), Actor::Agent(_)) => p.request_depth + 1,
        _ => 0,
    };
    // Agent delegation is bounded in depth and in fan-out (the Board's isn't).
    if let (Some(p), Actor::Agent(_)) = (&parent, actor) {
        if request_depth > org_core::task_rules::MAX_REQUEST_DEPTH {
            return Err(OrgError::invalid(format!(
                "{} is already {} levels of delegation deep; finish it or ask the Board instead of delegating further",
                p.identifier, p.request_depth
            )));
        }
        let open: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM tasks WHERE parent_id = ?1 AND status NOT IN ('done', 'cancelled')",
                [&p.id],
                |r| r.get(0),
            )
            .map_err(sql::err)?;
        if open >= org_core::task_rules::MAX_OPEN_CHILDREN {
            return Err(OrgError::invalid(format!(
                "{} already has {open} open subtasks; let some finish before adding more",
                p.identifier
            )));
        }
    }
    let billing_code = org_core::task_rules::normalize_billing_code(new.billing_code.as_deref())?
        .or_else(|| parent.as_ref().and_then(|p| p.billing_code.clone()));
    let goal_id = new
        .goal_id
        .clone()
        .or_else(|| parent.as_ref().and_then(|p| p.goal_id.clone()));
    let project_id = new
        .project_id
        .clone()
        .or_else(|| parent.as_ref().and_then(|p| p.project_id.clone()));
    let sprint_id = new
        .sprint_id
        .clone()
        .or_else(|| parent.as_ref().and_then(|p| p.sprint_id.clone()));
    let origin = new.origin.unwrap_or(TaskOrigin::Manual);
    if sprint_id.is_some()
        && matches!(
            origin,
            TaskOrigin::StatusCard
                | TaskOrigin::SkillTest
                | TaskOrigin::MapBuild
                | TaskOrigin::Planning
        )
    {
        return Err(OrgError::invalid(
            "Kite's own bookkeeping can't be planned into a sprint",
        ));
    }
    if let Some(sprint) = sprint_id.as_deref() {
        crate::sprints::check_sprint_change(tx, &new.org_id, None, Some(sprint))?;
    }

    let number: i64 = tx
        .query_row(
            "UPDATE orgs SET task_counter = task_counter + 1 WHERE id = ?1 RETURNING task_counter",
            [&org.id],
            |r| r.get(0),
        )
        .map_err(sql::err)?;
    let identifier = format!("{}-{number}", org.task_prefix);
    let id = sql::new_id();
    tx.execute(
        "INSERT INTO tasks (id, org_id, number, identifier, project_id, goal_id, sprint_id, parent_id, title, description, status, priority,
                            review_policy, assignee_agent_id, assignee_user_id, created_by_type, created_by_id, origin, request_depth,
                            billing_code, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?21)",
        params![
            id,
            org.id,
            number,
            identifier,
            project_id,
            goal_id,
            sprint_id,
            new.parent_id,
            title,
            new.description,
            status.as_str(),
            new.priority.unwrap_or(TaskPriority::Medium).as_str(),
            new.review_policy.map(|p| p.as_str()),
            new.assignee_agent_id,
            new.assignee_user_id,
            actor.type_str(),
            actor.id_str(),
            origin.as_str(),
            request_depth,
            billing_code,
            sql::ts(now),
        ],
    )
    .map_err(sql::err)?;
    if let Some(key) = &new.idempotency_key {
        tx.execute(
            "INSERT INTO task_idempotency (org_id, key, task_id, request) VALUES (?1, ?2, ?3, ?4)",
            params![org.id, key, id, request],
        )
        .map_err(sql::err)?;
    }
    ledger::record(
        tx,
        now,
        Entry::new(&org.id, actor, "task.created", "task", &id)
            .agent_opt(new.assignee_agent_id.as_deref())
            .details(json!({ "identifier": identifier, "title": title, "origin": origin, "parentId": new.parent_id })),
    )?;
    Ok(CreatedTask {
        task: load_task(tx, &id)?,
        deduplicated: false,
        warning,
    })
}

/// A comment inside the caller's transaction. A person's comment also
/// expires questions that give way to a thread reply.
pub(crate) fn add_comment_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    task_id: &str,
    body: &str,
    run_id: Option<&str>,
) -> Result<Comment> {
    let t = load_task(tx, task_id)?;
    let id = sql::new_id();
    tx.execute(
        "INSERT INTO comments (id, org_id, task_id, author_type, author_id, body, run_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![id, t.org_id, task_id, actor.type_str(), actor.id_str(), body, run_id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    tx.execute(
        "UPDATE tasks SET updated_at = ?2 WHERE id = ?1",
        params![task_id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(&t.org_id, actor, "task.commented", "task", task_id)
            .run_opt(run_id)
            .details(json!({ "commentId": id })),
    )?;
    if actor.is_human() {
        crate::interactions::supersede_by_comment(tx, now, actor, &t, &id)?;
    }
    Ok(Comment {
        id,
        org_id: t.org_id,
        task_id: task_id.to_string(),
        author: actor.clone(),
        body: body.to_string(),
        run_id: run_id.map(Into::into),
        created_at: now,
    })
}

pub(crate) fn transition_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    id: &str,
    to: TaskStatus,
    expected_version: Option<i64>,
) -> Result<Task> {
    let t = load_task(tx, id)?;
    if let Some(v) = expected_version {
        if v != t.status_version {
            return Err(OrgError::conflict(
                format!(
                    "{} changed since you loaded it (now {})",
                    t.identifier, t.status
                ),
                None,
            ));
        }
    }
    let change = task_rules::transition(t.status, t.started_at, to, now)?;
    // Every way into Done is a sign-off, not only in_review → done: otherwise
    // in_review → in_progress → done would skip the task's review policy.
    if to == TaskStatus::Done && t.status != TaskStatus::Done {
        review_policy::check_signoff(t.review_policy, actor, &t.created_by)?;
    }
    // Reopening finished work is the Board's explicit call. An agent cannot
    // resurrect a done task on its own; it asks the Board instead.
    if t.status == TaskStatus::Done && !actor.is_human() {
        return Err(OrgError::forbidden("Only the Board can reopen a done task"));
    }
    let rows = tx
        .execute(
            "UPDATE tasks SET status = ?3, status_version = status_version + 1,
                 started_at = COALESCE(started_at, ?4),
                 completed_at = CASE WHEN ?5 THEN NULL ELSE COALESCE(?6, completed_at) END,
                 cancelled_at = COALESCE(?7, cancelled_at),
                 checkout_run_id = CASE WHEN ?8 THEN NULL ELSE checkout_run_id END,
                 execution_run_id = CASE WHEN ?8 THEN NULL ELSE execution_run_id END,
                 execution_locked_at = CASE WHEN ?8 THEN NULL ELSE execution_locked_at END,
                 delegation_wait_at = CASE WHEN ?3 = 'blocked' THEN delegation_wait_at ELSE NULL END,
                 updated_at = ?9
             WHERE id = ?1 AND status_version = ?2",
            params![
                id,
                t.status_version,
                change.status.as_str(),
                sql::ts_opt(change.set_started_at),
                change.clear_completed_at,
                sql::ts_opt(change.set_completed_at),
                sql::ts_opt(change.set_cancelled_at),
                change.clear_locks,
                sql::ts(now),
            ],
        )
        .map_err(sql::err)?;
    if rows == 0 {
        return Err(OrgError::conflict(
            format!(
                "{} changed while saving; reload and try again",
                t.identifier
            ),
            None,
        ));
    }
    ledger::record(
        tx,
        now,
        Entry::new(&t.org_id, actor, "task.status_changed", "task", id)
            .agent_opt(t.assignee_agent_id.as_deref())
            .details(json!({ "from": t.status, "to": to })),
    )?;
    if to.is_terminal() {
        crate::interactions::close_for_task(tx, now, actor, &t)?;
        crate::approval_waits::close_for_task(tx, now, actor, &t)?;
        crate::steering::drop_for_task(tx, now, id)?;
    }
    load_task(tx, id)
}

pub(crate) fn release_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    task_id: &str,
) -> Result<Task> {
    let t = load_task(tx, task_id)?;
    // Never pull a task out from under a run that is still working on it:
    // stop the run first (its end clears the lock).
    if let Some(holder) = t.execution_run_id.as_deref().or(t.checkout_run_id.as_deref()) {
        let live: bool = tx
            .query_row("SELECT status IN ('queued', 'running') FROM runs WHERE id = ?1", [holder], |r| r.get(0))
            .optional()
            .map_err(sql::err)?
            .unwrap_or(false);
        if live {
            return Err(OrgError::conflict(format!("{} has a run in progress; stop it before releasing the task", t.identifier), t.assignee_agent_id));
        }
    }
    let change = task_rules::release(t.status);
    let status = change.status.unwrap_or(t.status);
    tx.execute(
        "UPDATE tasks SET status = ?2, status_version = status_version + (?2 <> status),
             assignee_agent_id = CASE WHEN ?3 THEN NULL ELSE assignee_agent_id END,
             checkout_run_id = NULL, execution_run_id = NULL, execution_locked_at = NULL,
             delegation_wait_at = CASE WHEN ?2 = 'blocked' THEN delegation_wait_at ELSE NULL END,
             updated_at = ?4
         WHERE id = ?1",
        params![task_id, status.as_str(), change.clear_agent_assignee, sql::ts(now)],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(&t.org_id, actor, "task.released", "task", task_id)
            .agent_opt(t.assignee_agent_id.as_deref())
            .run_opt(t.checkout_run_id.as_deref())
            .details(json!({ "from": t.status, "to": status })),
    )?;
    load_task(tx, task_id)
}

#[cfg(test)]
mod tests {
    use super::title_from_prompt;

    #[test]
    fn titles_from_prompts() {
        assert_eq!(
            title_from_prompt("\n  Fix the login bug\nmore detail"),
            "Fix the login bug"
        );
        let long = "x".repeat(100);
        let t = title_from_prompt(&long);
        assert_eq!(t.chars().count(), 81);
        assert!(t.ends_with('…'));
        assert_eq!(title_from_prompt("   "), "");
    }
}
