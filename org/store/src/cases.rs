//! Cases (`cases`, `case_handoffs`, `server/src/services/case-handoffs.ts`; features
//! `cases/browse`, `cases/structure`, `cases/history`, `cases/task-links`, `cases/handoffs`).
//! Rules are `org_core::cases`.
//!
//! A handoff moves the same primary task to another agent, and names the version it
//! read, so two people can't hand a case off past each other. It's refused while a run
//! holds the task. History is the Ledger, on the case's own entity.
//!
//! Kite's rule: documents stay on tasks and the
//! case lists them, with no case-owned copies. Reusable workflow prompts aren't ported;
//! a phase is a free name for now.

use org_core::cases::{check_fields, clean_case_type, flatten_fields, CaseStatus, FieldRow};
use org_core::{
    Actor, AgentStatus, Id, OrgError, Result, Task, TaskOrigin, TaskPriority, TaskStatus, Timestamp,
};
use rusqlite::{
    params, params_from_iter, types::Value as Sql, Connection, OptionalExtension, Row, Transaction,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::tasks::{
    add_comment_in_tx, create_task_in_tx, load_task, row_to_task, transition_in_tx, NewTask,
};
use crate::work::load_project;
use crate::OrgStore;

/// A structured record of ongoing work.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Case {
    pub id: Id,
    pub org_id: Id,
    /// `KIT-C7`.
    pub identifier: String,
    pub case_type: String,
    pub title: String,
    pub summary: Option<String>,
    pub status: CaseStatus,
    pub fields: Value,
    pub project_id: Option<Id>,
    pub parent_case_id: Option<Id>,
    /// The task that moves between agents.
    pub work_task_id: Option<Id>,
    pub phase: Option<String>,
    /// Bumped by each handoff.
    pub handoff_version: i64,
    pub created_by: Actor,
    pub completed_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// What creating a case takes.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewCase {
    pub org_id: Id,
    pub case_type: String,
    pub title: String,
    pub summary: Option<String>,
    pub fields: Option<Value>,
    pub project_id: Option<Id>,
    pub parent_case_id: Option<Id>,
    pub phase: Option<String>,
    /// Give the first task to this agent right away.
    pub kickoff_agent_id: Option<Id>,
    /// What that first task asks. Required with `kickoff_agent_id`.
    pub kickoff_request: Option<String>,
}

/// Case fields to change; absent ones stay as they are.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CasePatch {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub status: Option<CaseStatus>,
    pub fields: Option<Value>,
}

/// List filters.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaseQuery {
    pub org_id: Id,
    /// Empty = any. Closed cases show only when asked for.
    pub statuses: Vec<CaseStatus>,
    pub case_type: Option<String>,
    pub project_id: Option<Id>,
    /// Matches identifier, title or summary.
    pub search: Option<String>,
}

/// A row in the Cases list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseRow {
    #[serde(flatten)]
    pub case: Case,
    pub owner_name: Option<String>,
    pub project_name: Option<String>,
}

/// A task from the case's point of view.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseTask {
    pub id: Id,
    pub identifier: String,
    pub title: String,
    pub status: TaskStatus,
    pub assignee_name: Option<String>,
    /// The primary task, as opposed to one that's only linked.
    pub primary: bool,
}

/// A document on one of the case's tasks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseDocument {
    pub task_id: Id,
    pub task_identifier: String,
    pub document_id: Id,
    pub key: String,
    pub title: Option<String>,
    pub revision: i64,
}

/// One move of the case between agents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseHandoff {
    pub id: Id,
    pub version: i64,
    /// Names as they were at the time.
    pub from_name: Option<String>,
    pub to_name: String,
    pub phase: Option<String>,
    pub note: Option<String>,
    pub created_at: Timestamp,
}

/// A handoff an agent asked for, waiting for its run to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedHandoff {
    pub case_id: Id,
    pub to_agent: Id,
    pub phase: Option<String>,
    pub note: Option<String>,
    pub version: i64,
    pub actor: Actor,
}

/// Everything a case's page draws. History comes from the Ledger.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseDetail {
    #[serde(flatten)]
    pub case: Case,
    pub field_rows: Vec<FieldRow>,
    pub parent: Option<Case>,
    pub children: Vec<Case>,
    pub tasks: Vec<CaseTask>,
    pub documents: Vec<CaseDocument>,
    pub handoffs: Vec<CaseHandoff>,
}

fn row_to_case(r: &Row<'_>) -> rusqlite::Result<Case> {
    Ok(Case {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        identifier: r.get("identifier")?,
        case_type: r.get("case_type")?,
        title: r.get("title")?,
        summary: r.get("summary")?,
        status: sql::get_enum(r, "status", CaseStatus::parse)?,
        fields: sql::get_json(r, "fields")?,
        project_id: r.get("project_id")?,
        parent_case_id: r.get("parent_case_id")?,
        work_task_id: r.get("work_task_id")?,
        phase: r.get("phase")?,
        handoff_version: r.get("handoff_version")?,
        created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
        completed_at: sql::get_ts_opt(r, "completed_at")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

pub(crate) fn load_case(c: &Connection, id: &str) -> Result<Case> {
    c.query_row("SELECT * FROM cases WHERE id = ?1", [id], row_to_case)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Case"))
}

fn clean_title(title: &str) -> Result<String> {
    let t = title.trim();
    if t.is_empty() {
        return Err(OrgError::invalid("A case needs a title"));
    }
    Ok(t.to_string())
}

/// Attach a task as the case's primary work, and link it.
fn set_primary(tx: &Transaction<'_>, now: Timestamp, case_id: &str, task_id: &str) -> Result<()> {
    tx.execute(
        "UPDATE cases SET work_task_id = ?2, updated_at = ?3 WHERE id = ?1",
        params![case_id, task_id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    tx.execute(
        "INSERT OR IGNORE INTO case_tasks (case_id, task_id, created_at) VALUES (?1, ?2, ?3)",
        params![case_id, task_id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    Ok(())
}

impl OrgStore {
    /// Create a case, with its first task if a kickoff is given: both or neither.
    pub fn create_case(&self, actor: &Actor, new: NewCase) -> Result<Case> {
        let title = clean_title(&new.title)?;
        let case_type = clean_case_type(&new.case_type)?;
        let fields = new.fields.clone().unwrap_or_else(|| json!({}));
        check_fields(&fields)?;
        self.write(|tx, now| {
            let org = load_org(tx, &new.org_id)?;
            if let Some(p) = &new.project_id {
                if load_project(tx, p)?.org_id != org.id {
                    return Err(OrgError::invalid("That project belongs to another org"));
                }
            }
            if let Some(p) = &new.parent_case_id {
                if load_case(tx, p)?.org_id != org.id {
                    return Err(OrgError::invalid("That parent case belongs to another org"));
                }
            }
            let number: i64 = tx.query_row("SELECT COALESCE(MAX(number), 0) + 1 FROM cases WHERE org_id = ?1", [&org.id], |r| r.get(0)).map_err(sql::err)?;
            let identifier = format!("{}-C{number}", org.task_prefix);
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO cases (id, org_id, number, identifier, case_type, title, summary, status, fields, project_id, parent_case_id, phase, created_by_type, created_by_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'active', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
                params![id, org.id, number, identifier, case_type, title, new.summary, fields.to_string(), new.project_id, new.parent_case_id, new.phase, actor.type_str(), actor.id_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&org.id, actor, "case.created", "case", &id).details(json!({ "identifier": identifier, "title": title })))?;
            if let Some(agent) = &new.kickoff_agent_id {
                let request = new.kickoff_request.as_deref().map(str::trim).filter(|r| !r.is_empty()).ok_or_else(|| OrgError::invalid("Say what the first task is"))?;
                let task = create_task_in_tx(
                    tx,
                    now,
                    actor,
                    NewTask { org_id: org.id.clone(), title: crate::tasks::title_from_prompt(request), description: Some(request.to_string()), project_id: new.project_id.clone(), priority: Some(TaskPriority::Medium), assignee_agent_id: Some(agent.clone()), origin: Some(TaskOrigin::Manual), ..Default::default() },
                )?
                .task;
                set_primary(tx, now, &id, &task.id)?;
            }
            load_case(tx, &id)
        })
    }

    /// Change a case. Closing stamps when; reopening clears it. A closed case's
    /// work isn't touched: closing a record isn't cancelling a task.
    pub fn update_case(&self, actor: &Actor, id: &Id, p: CasePatch) -> Result<Case> {
        if let Some(f) = &p.fields {
            check_fields(f)?;
        }
        let title = p.title.as_deref().map(clean_title).transpose()?;
        self.write(|tx, now| {
            let c = load_case(tx, id)?;
            let status = p.status.unwrap_or(c.status);
            let completed = if status.is_closed() { c.completed_at.or(Some(now)) } else { None };
            let fields = p.fields.clone().unwrap_or_else(|| c.fields.clone());
            tx.execute(
                "UPDATE cases SET title = ?2, summary = ?3, status = ?4, fields = ?5, completed_at = ?6, updated_at = ?7 WHERE id = ?1",
                params![id, title.clone().unwrap_or_else(|| c.title.clone()), p.summary.clone().or(c.summary.clone()), status.as_str(), fields.to_string(), sql::ts_opt(completed), sql::ts(now)],
            )
            .map_err(sql::err)?;
            let changed_fields: Vec<&String> = match (fields.as_object(), c.fields.as_object()) {
                (Some(new), Some(old)) => new.keys().chain(old.keys()).filter(|k| new.get(*k) != old.get(*k)).collect(),
                _ => Vec::new(),
            };
            ledger::record(tx, now, Entry::new(&c.org_id, actor, "case.updated", "case", id).details(json!({ "from": c.status, "to": status, "fields": changed_fields })))?;
            load_case(tx, id)
        })
    }

    /// Set or clear a case's parent. A case can't end up under itself.
    pub fn set_case_parent(&self, actor: &Actor, id: &Id, parent: Option<&Id>) -> Result<Case> {
        self.write(|tx, now| {
            let c = load_case(tx, id)?;
            let mut at = parent.cloned();
            while let Some(p) = at {
                if p == *id {
                    return Err(OrgError::invalid("A case can't be under itself"));
                }
                let up = load_case(tx, &p)?;
                if up.org_id != c.org_id {
                    return Err(OrgError::invalid("That parent case belongs to another org"));
                }
                at = up.parent_case_id;
            }
            tx.execute(
                "UPDATE cases SET parent_case_id = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, parent, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&c.org_id, actor, "case.parent_set", "case", id)
                    .details(json!({ "parentId": parent })),
            )?;
            load_case(tx, id)
        })
    }

    /// Link a task to a case. The first one linked becomes its primary work.
    pub fn link_case_task(&self, actor: &Actor, case_id: &Id, task_id: &Id) -> Result<()> {
        self.write(|tx, now| {
            let c = load_case(tx, case_id)?;
            let t = load_task(tx, task_id)?;
            if t.org_id != c.org_id {
                return Err(OrgError::invalid("That task belongs to another org"));
            }
            tx.execute("INSERT OR IGNORE INTO case_tasks (case_id, task_id, created_at) VALUES (?1, ?2, ?3)", params![case_id, task_id, sql::ts(now)]).map_err(sql::err)?;
            if c.work_task_id.is_none() {
                set_primary(tx, now, case_id, task_id)?;
            }
            ledger::record(tx, now, Entry::new(&c.org_id, actor, "case.task_linked", "case", case_id).details(json!({ "identifier": t.identifier })))
        })
    }

    /// Remove a link. The primary task stays, because handoffs depend on it.
    pub fn unlink_case_task(&self, actor: &Actor, case_id: &Id, task_id: &Id) -> Result<()> {
        self.write(|tx, now| {
            let c = load_case(tx, case_id)?;
            if c.work_task_id.as_deref() == Some(task_id.as_str()) {
                return Err(OrgError::conflict("That's this case's primary task", None));
            }
            let t = load_task(tx, task_id)?;
            tx.execute(
                "DELETE FROM case_tasks WHERE case_id = ?1 AND task_id = ?2",
                params![case_id, task_id],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&c.org_id, actor, "case.task_unlinked", "case", case_id)
                    .details(json!({ "identifier": t.identifier })),
            )
        })
    }

    /// Move the case's primary task to another agent, for the next phase. `version` is
    /// what the caller read; a stale one is a conflict. Refused while a run holds the
    /// task, or if it's finished. The task goes back to ready, for its new owner.
    pub fn hand_off_case(
        &self,
        actor: &Actor,
        case_id: &Id,
        to_agent: &Id,
        phase: Option<&str>,
        note: Option<&str>,
        version: i64,
    ) -> Result<Case> {
        self.write(|tx, now| {
            let c = load_case(tx, case_id)?;
            if c.status.is_closed() {
                return Err(OrgError::conflict(format!("{} is closed", c.identifier), None));
            }
            if c.handoff_version != version {
                return Err(OrgError::conflict("Someone handed this case off while you were looking. Look again.", None));
            }
            let task_id = c.work_task_id.clone().ok_or_else(|| OrgError::invalid("This case has no primary task to hand off"))?;
            let t = load_task(tx, &task_id)?;
            if t.status.is_terminal() {
                return Err(OrgError::conflict(format!("{} is finished, so there's nothing to hand off", t.identifier), None));
            }
            if t.checkout_run_id.is_some() || t.execution_run_id.is_some() {
                return Err(OrgError::conflict(format!("{} is being worked on. Stop it or wait until it ends.", t.identifier), None));
            }
            let to = load_agent(tx, to_agent)?;
            if to.org_id != c.org_id {
                return Err(OrgError::invalid("That agent belongs to another org"));
            }
            if matches!(to.status, AgentStatus::Terminated | AgentStatus::PendingApproval) {
                return Err(OrgError::conflict(format!("{} can't take work", to.name), None));
            }
            let from = t.assignee_agent_id.as_ref().map(|a| load_agent(tx, a)).transpose()?;
            if from.as_ref().is_some_and(|f| f.id == to.id) && phase == c.phase.as_deref() {
                return Err(OrgError::invalid(format!("{} already has this", to.name)));
            }
            let guarded = tx
                .execute("UPDATE cases SET handoff_version = handoff_version + 1, phase = ?3, updated_at = ?4 WHERE id = ?1 AND handoff_version = ?2", params![case_id, version, phase.or(c.phase.as_deref()), sql::ts(now)])
                .map_err(sql::err)?;
            if guarded == 0 {
                return Err(OrgError::conflict("Someone handed this case off first", None));
            }
            tx.execute("UPDATE tasks SET assignee_agent_id = ?2, assignee_user_id = NULL, updated_at = ?3 WHERE id = ?1", params![task_id, to.id, sql::ts(now)]).map_err(sql::err)?;
            tx.execute(
                "INSERT INTO case_handoffs (id, case_id, version, from_name, to_agent_id, to_name, phase, note, actor_type, actor_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![sql::new_id(), case_id, version + 1, from.as_ref().map(|f| f.name.clone()), to.id, to.name, phase, note, actor.type_str(), actor.id_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            let body = format!("Handed to {}{}{}", to.name, phase.map_or(String::new(), |p| format!(" for {p}")), note.map(str::trim).filter(|n| !n.is_empty()).map_or(".".to_string(), |n| format!(": {n}")));
            add_comment_in_tx(tx, now, actor, &task_id, &body, None)?;
            // Ready for its new owner, from wherever it had stopped.
            match t.status {
                TaskStatus::Backlog | TaskStatus::Blocked => {
                    transition_in_tx(tx, now, actor, &task_id, TaskStatus::Todo, None)?;
                }
                TaskStatus::InReview => {
                    transition_in_tx(tx, now, actor, &task_id, TaskStatus::InProgress, None)?;
                }
                _ => {}
            }
            ledger::record(tx, now, Entry::new(&c.org_id, actor, "case.handed_off", "case", case_id).agent(&to.id).details(json!({ "to": to.name, "phase": phase, "version": version + 1 })))?;
            load_case(tx, case_id)
        })
    }

    /// An agent asks to hand a case off. It's kept until that run ends: the task can't
    /// move while the run holds it, and the agent still has to finish its turn.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_case_handoff(
        &self,
        actor: &Actor,
        run_id: &str,
        case_id: &Id,
        to_agent: &Id,
        phase: Option<&str>,
        note: Option<&str>,
        version: i64,
    ) -> Result<()> {
        self.write(|tx, now| {
            let c = load_case(tx, case_id)?;
            if load_agent(tx, to_agent)?.org_id != c.org_id {
                return Err(OrgError::invalid("That agent belongs to another org"));
            }
            tx.execute(
                "INSERT INTO case_handoff_queue (run_id, case_id, to_agent_id, phase, note, version, actor_type, actor_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (run_id) DO UPDATE SET to_agent_id = excluded.to_agent_id, phase = excluded.phase, note = excluded.note",
                params![run_id, case_id, to_agent, phase, note, version, actor.type_str(), actor.id_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&c.org_id, actor, "case.handoff_requested", "case", case_id).run(run_id).details(json!({ "toAgentId": to_agent, "phase": phase })))
        })
    }

    /// The handoff a run asked for, removing it, so it applies once.
    pub fn take_case_handoff(&self, run_id: &str) -> Result<Option<QueuedHandoff>> {
        self.write(|tx, _| {
            let q = tx
                .query_row("SELECT case_id, to_agent_id, phase, note, version, actor_type, actor_id FROM case_handoff_queue WHERE run_id = ?1", [run_id], |r| {
                    Ok(QueuedHandoff { case_id: r.get("case_id")?, to_agent: r.get("to_agent_id")?, phase: r.get("phase")?, note: r.get("note")?, version: r.get("version")?, actor: sql::get_actor(r, "actor_type", "actor_id")? })
                })
                .optional()
                .map_err(sql::err)?;
            tx.execute("DELETE FROM case_handoff_queue WHERE run_id = ?1", [run_id]).map_err(sql::err)?;
            Ok(q)
        })
    }

    /// The org's cases, most recently changed first, up to 300. With no status
    /// asked for, closed ones stay out of the way.
    pub fn cases(&self, q: &CaseQuery) -> Result<Vec<CaseRow>> {
        let mut clauses = vec!["c.org_id = ?".to_string()];
        let mut args: Vec<Sql> = vec![q.org_id.clone().into()];
        if q.statuses.is_empty() {
            clauses.push("c.status NOT IN ('done', 'cancelled')".into());
        } else {
            clauses.push(format!(
                "c.status IN ({})",
                vec!["?"; q.statuses.len()].join(", ")
            ));
            args.extend(q.statuses.iter().map(|s| Sql::from(s.as_str().to_string())));
        }
        if let Some(t) = &q.case_type {
            clauses.push("c.case_type = ?".into());
            args.push(t.clone().into());
        }
        if let Some(p) = &q.project_id {
            clauses.push("c.project_id = ?".into());
            args.push(p.clone().into());
        }
        if let Some(s) = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let like = format!(
                "%{}%",
                s.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            clauses.push("(c.identifier LIKE ? ESCAPE '\\' OR c.title LIKE ? ESCAPE '\\' OR c.summary LIKE ? ESCAPE '\\')".into());
            args.extend([like.clone().into(), like.clone().into(), like.into()]);
        }
        let text = format!(
            "SELECT c.*, a.name AS owner_name, p.name AS project_name FROM cases c
             LEFT JOIN tasks t ON t.id = c.work_task_id LEFT JOIN agents a ON a.id = t.assignee_agent_id LEFT JOIN projects p ON p.id = c.project_id
             WHERE {} ORDER BY c.updated_at DESC, c.id DESC LIMIT 300",
            clauses.join(" AND ")
        );
        self.read(|c| {
            let mut stmt = c.prepare(&text).map_err(sql::err)?;
            let rows = stmt
                .query_map(params_from_iter(args), |r| {
                    Ok(CaseRow {
                        case: row_to_case(r)?,
                        owner_name: r.get("owner_name")?,
                        project_name: r.get("project_name")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// The case types this org has used, for the filter.
    pub fn case_types(&self, org_id: &str) -> Result<Vec<String>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT DISTINCT case_type FROM cases WHERE org_id = ?1 ORDER BY case_type",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], |r| r.get(0)).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One case's page: details, relatives, tasks, their documents, handoffs.
    pub fn case_detail(&self, id: &str) -> Result<CaseDetail> {
        self.read(|c| {
            let case = load_case(c, id)?;
            let parent = case.parent_case_id.as_deref().map(|p| load_case(c, p)).transpose()?;
            let mut stmt = c.prepare("SELECT * FROM cases WHERE parent_case_id = ?1 ORDER BY number").map_err(sql::err)?;
            let children: Vec<Case> = stmt.query_map([id], row_to_case).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            let mut stmt = c
                .prepare("SELECT t.id, t.identifier, t.title, t.status, a.name AS assignee FROM case_tasks l JOIN tasks t ON t.id = l.task_id LEFT JOIN agents a ON a.id = t.assignee_agent_id WHERE l.case_id = ?1 ORDER BY t.number")
                .map_err(sql::err)?;
            let primary = case.work_task_id.clone();
            let tasks: Vec<CaseTask> = stmt
                .query_map([id], |r| {
                    let task_id: String = r.get("id")?;
                    Ok(CaseTask { primary: primary.as_deref() == Some(task_id.as_str()), id: task_id, identifier: r.get("identifier")?, title: r.get("title")?, status: sql::get_enum(r, "status", TaskStatus::parse)?, assignee_name: r.get("assignee")? })
                })
                .map_err(sql::err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(sql::err)?;
            let mut stmt = c
                .prepare("SELECT d.task_id, t.identifier, d.id, d.key, d.title, d.revision FROM documents d JOIN case_tasks l ON l.task_id = d.task_id JOIN tasks t ON t.id = d.task_id WHERE l.case_id = ?1 ORDER BY t.number, d.key")
                .map_err(sql::err)?;
            let documents: Vec<CaseDocument> = stmt
                .query_map([id], |r| Ok(CaseDocument { task_id: r.get(0)?, task_identifier: r.get(1)?, document_id: r.get(2)?, key: r.get(3)?, title: r.get(4)?, revision: r.get(5)? }))
                .map_err(sql::err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(sql::err)?;
            let mut stmt = c.prepare("SELECT id, version, from_name, to_name, phase, note, created_at FROM case_handoffs WHERE case_id = ?1 ORDER BY version DESC").map_err(sql::err)?;
            let handoffs: Vec<CaseHandoff> = stmt
                .query_map([id], |r| Ok(CaseHandoff { id: r.get("id")?, version: r.get("version")?, from_name: r.get("from_name")?, to_name: r.get("to_name")?, phase: r.get("phase")?, note: r.get("note")?, created_at: sql::get_ts(r, "created_at")? }))
                .map_err(sql::err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(sql::err)?;
            Ok(CaseDetail { field_rows: flatten_fields(&case.fields), case, parent, children, tasks, documents, handoffs })
        })
    }

    /// The cases a task belongs to, from the task's side.
    pub fn task_cases(&self, task_id: &str) -> Result<Vec<Case>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT k.* FROM cases k JOIN case_tasks l ON l.case_id = k.id WHERE l.task_id = ?1 ORDER BY k.number").map_err(sql::err)?;
            let rows = stmt.query_map([task_id], row_to_case).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// The tasks linked to a case, in full.
    pub fn case_tasks(&self, case_id: &str) -> Result<Vec<Task>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT t.* FROM tasks t JOIN case_tasks l ON l.task_id = t.id WHERE l.case_id = ?1 ORDER BY t.number").map_err(sql::err)?;
            let rows = stmt.query_map([case_id], row_to_task).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
