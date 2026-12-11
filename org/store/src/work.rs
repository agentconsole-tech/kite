//! Goals and projects (tables `goals`, `projects`; features
//! `goals/hierarchy`, `goals/alignment`, `goals/navigation`,
//! `projects/lifecycle`, `projects/defaults`). Goal parents and links are
//! checked by `org_core::goals`; every link stays inside one org.

use chrono::NaiveDate;
use org_core::goals::{self as goal_rules, GoalNode};
use org_core::{Actor, Goal, GoalLevel, GoalStatus, Id, OrgError, Project, ProjectStatus, Result};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::OrgStore;

/// What creating a goal takes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewGoal {
    pub org_id: Id,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub level: GoalLevel,
    #[serde(default)]
    pub parent_id: Option<Id>,
    #[serde(default)]
    pub owner_agent_id: Option<Id>,
    #[serde(default)]
    pub due_date: Option<NaiveDate>,
}

/// Goal fields to change.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoalPatch {
    pub title: Option<String>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub description: Option<Option<String>>,
    pub level: Option<GoalLevel>,
    pub status: Option<GoalStatus>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub parent_id: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub owner_agent_id: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub due_date: Option<Option<NaiveDate>>,
}

/// What creating a project takes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewProject {
    pub org_id: Id,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub goal_id: Option<Id>,
    #[serde(default)]
    pub lead_agent_id: Option<Id>,
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub target_date: Option<NaiveDate>,
}

/// Project fields to change.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectPatch {
    pub name: Option<String>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub description: Option<Option<String>>,
    pub status: Option<ProjectStatus>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub goal_id: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub lead_agent_id: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub repo_path: Option<Option<String>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub instructions: Option<Option<String>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub target_date: Option<Option<NaiveDate>>,
}

fn row_to_goal(r: &Row<'_>) -> rusqlite::Result<Goal> {
    Ok(Goal {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        title: r.get("title")?,
        description: r.get("description")?,
        level: sql::get_enum(r, "level", GoalLevel::parse)?,
        status: sql::get_enum(r, "status", GoalStatus::parse)?,
        parent_id: r.get("parent_id")?,
        owner_agent_id: r.get("owner_agent_id")?,
        due_date: sql::get_date_opt(r, "due_date")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

fn row_to_project(r: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        goal_id: r.get("goal_id")?,
        name: r.get("name")?,
        description: r.get("description")?,
        status: sql::get_enum(r, "status", ProjectStatus::parse)?,
        lead_agent_id: r.get("lead_agent_id")?,
        repo_path: r.get("repo_path")?,
        instructions: r.get("instructions")?,
        target_date: sql::get_date_opt(r, "target_date")?,
        paused_at: sql::get_ts_opt(r, "paused_at")?,
        archived_at: sql::get_ts_opt(r, "archived_at")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

pub(crate) fn load_goal(conn: &Connection, id: &str) -> Result<Goal> {
    conn.query_row("SELECT * FROM goals WHERE id = ?1", [id], row_to_goal)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Goal"))
}

pub(crate) fn load_project(conn: &Connection, id: &str) -> Result<Project> {
    conn.query_row("SELECT * FROM projects WHERE id = ?1", [id], row_to_project)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Project"))
}

fn goal_nodes(conn: &Connection, org_id: &str) -> Result<Vec<GoalNode>> {
    let mut stmt = conn
        .prepare("SELECT id, org_id, parent_id FROM goals WHERE org_id = ?1")
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([org_id], |r| {
            Ok(GoalNode {
                id: r.get(0)?,
                org_id: r.get(1)?,
                parent_id: r.get(2)?,
            })
        })
        .map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

/// A goal id given for work in `org_id` must exist in that org.
pub(crate) fn check_goal_link(
    conn: &Connection,
    org_id: &str,
    goal_id: Option<&str>,
) -> Result<()> {
    if let Some(g) = goal_id {
        let goal = load_goal(conn, g)?;
        goal_rules::validate_link(
            org_id,
            &GoalNode {
                id: goal.id,
                org_id: goal.org_id,
                parent_id: goal.parent_id,
            },
        )?;
    }
    Ok(())
}

pub(crate) fn check_agent_in_org(
    conn: &Connection,
    org_id: &str,
    agent_id: Option<&str>,
) -> Result<()> {
    if let Some(a) = agent_id {
        if load_agent(conn, a)?.org_id != org_id {
            return Err(OrgError::invalid("That agent belongs to another org"));
        }
    }
    Ok(())
}

fn non_empty(s: &str, what: &str) -> Result<String> {
    let t = s.trim();
    if t.is_empty() {
        Err(OrgError::invalid(format!("A {what} needs a name")))
    } else {
        Ok(t.to_string())
    }
}

impl OrgStore {
    /// Create a goal (its parent must be in the same org, no cycles).
    pub fn create_goal(&self, actor: &Actor, new: NewGoal) -> Result<Goal> {
        let title = non_empty(&new.title, "goal")?;
        self.write(|tx, now| {
            load_org(tx, &new.org_id)?;
            goal_rules::validate_parent(None, &new.org_id, new.parent_id.as_deref(), &goal_nodes(tx, &new.org_id)?)?;
            check_agent_in_org(tx, &new.org_id, new.owner_agent_id.as_deref())?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO goals (id, org_id, title, description, level, status, parent_id, owner_agent_id, due_date, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'planned', ?6, ?7, ?8, ?9, ?9)",
                params![id, new.org_id, title, new.description, new.level.as_str(), new.parent_id, new.owner_agent_id, sql::date_opt(new.due_date), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&new.org_id, actor, "goal.created", "goal", &id).details(json!({ "title": title, "level": new.level })))?;
            load_goal(tx, &id)
        })
    }

    /// Change a goal.
    pub fn update_goal(&self, actor: &Actor, id: &Id, p: GoalPatch) -> Result<Goal> {
        self.write(|tx, now| {
            let mut g = load_goal(tx, id)?;
            if let Some(t) = p.title {
                g.title = non_empty(&t, "goal")?;
            }
            if let Some(v) = p.description {
                g.description = v;
            }
            if let Some(v) = p.level {
                g.level = v;
            }
            if let Some(v) = p.status {
                g.status = v;
            }
            if let Some(v) = p.parent_id {
                goal_rules::validate_parent(Some(id), &g.org_id, v.as_deref(), &goal_nodes(tx, &g.org_id)?)?;
                g.parent_id = v;
            }
            if let Some(v) = p.owner_agent_id {
                check_agent_in_org(tx, &g.org_id, v.as_deref())?;
                g.owner_agent_id = v;
            }
            if let Some(v) = p.due_date {
                g.due_date = v;
            }
            tx.execute(
                "UPDATE goals SET title = ?2, description = ?3, level = ?4, status = ?5, parent_id = ?6, owner_agent_id = ?7, due_date = ?8, updated_at = ?9 WHERE id = ?1",
                params![id, g.title, g.description, g.level.as_str(), g.status.as_str(), g.parent_id, g.owner_agent_id, sql::date_opt(g.due_date), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&g.org_id, actor, "goal.updated", "goal", id).details(json!({ "status": g.status })))?;
            load_goal(tx, id)
        })
    }

    /// One goal.
    pub fn goal(&self, id: &str) -> Result<Goal> {
        self.read(|c| load_goal(c, id))
    }

    /// The org's goals.
    pub fn goals(&self, org_id: &str) -> Result<Vec<Goal>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM goals WHERE org_id = ?1 ORDER BY created_at")
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_goal).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// The goal and its parents, top first ("why does this exist?").
    pub fn goal_ancestry(&self, goal_id: &str) -> Result<Vec<Goal>> {
        self.read(|c| {
            let goal = load_goal(c, goal_id)?;
            goal_rules::ancestry(goal_id, &goal_nodes(c, &goal.org_id)?)
                .iter()
                .map(|id| load_goal(c, id))
                .collect()
        })
    }

    /// Create a project.
    pub fn create_project(&self, actor: &Actor, new: NewProject) -> Result<Project> {
        let name = non_empty(&new.name, "project")?;
        self.write(|tx, now| {
            load_org(tx, &new.org_id)?;
            check_goal_link(tx, &new.org_id, new.goal_id.as_deref())?;
            check_agent_in_org(tx, &new.org_id, new.lead_agent_id.as_deref())?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO projects (id, org_id, goal_id, name, description, status, lead_agent_id, repo_path, instructions, target_date, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'backlog', ?6, ?7, ?8, ?9, ?10, ?10)",
                params![id, new.org_id, new.goal_id, name, new.description, new.lead_agent_id, new.repo_path, new.instructions, sql::date_opt(new.target_date), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&new.org_id, actor, "project.created", "project", &id).details(json!({ "name": name })))?;
            load_project(tx, &id)
        })
    }

    /// Change a project.
    pub fn update_project(&self, actor: &Actor, id: &Id, p: ProjectPatch) -> Result<Project> {
        self.write(|tx, now| update_project_in_tx(tx, now, actor, id, p))
    }

    /// Archive or restore a project (archived projects start no work).
    pub fn set_project_archived(&self, actor: &Actor, id: &Id, archived: bool) -> Result<Project> {
        self.write(|tx, now| {
            let proj = load_project(tx, id)?;
            if proj.archived_at.is_some() == archived {
                return Ok(proj);
            }
            tx.execute(
                "UPDATE projects SET archived_at = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, archived.then(|| sql::ts(now)), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    &proj.org_id,
                    actor,
                    if archived {
                        "project.archived"
                    } else {
                        "project.restored"
                    },
                    "project",
                    id,
                ),
            )?;
            load_project(tx, id)
        })
    }

    /// Delete a project and its project-scoped work. Tasks, their comments,
    /// documents and approvals cascade; routines are removed; cases and runs keep
    /// their history but lose the link (schema `ON DELETE SET NULL`).
    pub fn delete_project(&self, actor: &Actor, id: &Id) -> Result<usize> {
        self.write(|tx, now| {
            let proj = load_project(tx, id)?;
            let tasks: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM tasks WHERE project_id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            tx.execute("DELETE FROM routines WHERE project_id = ?1", [id])
                .map_err(sql::err)?;
            tx.execute("DELETE FROM tasks WHERE project_id = ?1", [id])
                .map_err(sql::err)?;
            tx.execute("DELETE FROM projects WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&proj.org_id, actor, "project.deleted", "project", id)
                    .details(json!({ "name": proj.name, "tasks": tasks })),
            )?;
            Ok(tasks as usize)
        })
    }

    /// One project.
    pub fn project(&self, id: &str) -> Result<Project> {
        self.read(|c| load_project(c, id))
    }

    /// Active projects first, then archived; each by name.
    pub fn projects(&self, org_id: &str) -> Result<Vec<Project>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM projects WHERE org_id = ?1 ORDER BY archived_at IS NOT NULL, name COLLATE NOCASE")
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_project).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}

fn update_project_in_tx(
    tx: &Transaction<'_>,
    now: org_core::Timestamp,
    actor: &Actor,
    id: &str,
    p: ProjectPatch,
) -> Result<Project> {
    let mut proj = load_project(tx, id)?;
    if let Some(n) = p.name {
        proj.name = non_empty(&n, "project")?;
    }
    if let Some(v) = p.description {
        proj.description = v;
    }
    if let Some(v) = p.status {
        proj.status = v;
    }
    if let Some(v) = p.goal_id {
        check_goal_link(tx, &proj.org_id, v.as_deref())?;
        proj.goal_id = v;
    }
    if let Some(v) = p.lead_agent_id {
        check_agent_in_org(tx, &proj.org_id, v.as_deref())?;
        proj.lead_agent_id = v;
    }
    if let Some(v) = p.repo_path {
        proj.repo_path = v;
    }
    if let Some(v) = p.instructions {
        proj.instructions = v;
    }
    if let Some(v) = p.target_date {
        proj.target_date = v;
    }
    tx.execute(
        "UPDATE projects SET name = ?2, description = ?3, status = ?4, goal_id = ?5, lead_agent_id = ?6, repo_path = ?7, instructions = ?8, target_date = ?9, updated_at = ?10 WHERE id = ?1",
        params![id, proj.name, proj.description, proj.status.as_str(), proj.goal_id, proj.lead_agent_id, proj.repo_path, proj.instructions, sql::date_opt(proj.target_date), sql::ts(now)],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(&proj.org_id, actor, "project.updated", "project", id)
            .details(json!({ "status": proj.status })),
    )?;
    load_project(tx, id)
}
