//! Agent-built maps (`map_builds`, v56). Rules and task text are
//! `org_core::map_build`; Kite-native (no V1 org equivalent).
//!
//! A build is a hidden task (origin `map_build`) for one company agent, like a
//! status-card refresh: started by the Board, run once, never retried by
//! itself. One build per target (repo + kind + service) may be in flight; a
//! finished one keeps its document, so earlier maps stay readable and
//! restorable after a rebuild.

use org_core::map_build::{MapBuildKind, MapBuildState};
use org_core::{Actor, AgentStatus, Id, OrgError, Result, Task, TaskOrigin, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{create_task_in_tx, transition_in_tx, NewTask};
use crate::OrgStore;

/// One build of one map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapBuild {
    pub id: Id,
    pub org_id: Id,
    pub repo_path: String,
    pub kind: MapBuildKind,
    /// The service a data-flow build maps (its Map id or box id); `None` for system.
    pub service_id: Option<String>,
    pub service_label: Option<String>,
    pub agent_id: Id,
    pub task_id: Id,
    /// The key the agent must `diagram_put` under.
    pub document_key: String,
    /// Set once ready: the diagram document and the revision this build wrote.
    pub document_id: Option<Id>,
    pub revision: Option<i64>,
    /// The repo's commit when the build started, if it's a git checkout.
    pub commit: Option<String>,
    pub state: MapBuildState,
    /// Why it failed, worded for the Board.
    pub error: Option<String>,
    pub created_at: Timestamp,
    pub finished_at: Option<Timestamp>,
}

/// What a new build is about.
#[derive(Debug, Clone)]
pub struct NewMapBuild {
    pub org_id: Id,
    pub repo_path: String,
    pub project_id: Option<Id>,
    pub kind: MapBuildKind,
    pub service_id: Option<String>,
    pub service_label: Option<String>,
    pub agent_id: Id,
    pub document_key: String,
    pub commit: Option<String>,
    /// The task text (`org_core::map_build::request`).
    pub request: String,
    /// The hidden task's title, e.g. "Map: system design of Zero260".
    pub title: String,
}

const SELECT: &str = "SELECT id, org_id, repo_path, kind, service_id, service_label, agent_id, task_id, document_key, document_id, revision, commit_sha, state, error, created_at, finished_at FROM map_builds";

fn row_to_build(r: &Row<'_>) -> rusqlite::Result<MapBuild> {
    Ok(MapBuild {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        repo_path: r.get("repo_path")?,
        kind: sql::get_enum(r, "kind", MapBuildKind::parse)?,
        service_id: r.get("service_id")?,
        service_label: r.get("service_label")?,
        agent_id: r.get("agent_id")?,
        task_id: r.get("task_id")?,
        document_key: r.get("document_key")?,
        document_id: r.get("document_id")?,
        revision: r.get("revision")?,
        commit: r.get("commit_sha")?,
        state: sql::get_enum(r, "state", MapBuildState::parse)?,
        error: r.get("error")?,
        created_at: sql::get_ts(r, "created_at")?,
        finished_at: sql::get_ts_opt(r, "finished_at")?,
    })
}

fn load_build(conn: &Connection, id: &str) -> Result<MapBuild> {
    conn.query_row(&format!("{SELECT} WHERE id = ?1"), [id], row_to_build)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Map build"))
}

impl OrgStore {
    /// Start a build: the agent must be able to run now (idle or running), and
    /// no build of the same target may be in flight. Creates the hidden task
    /// assigned to the agent (in the repo's project, so it gets a worktree) and
    /// writes `map_build.started`. Board only.
    pub fn start_map_build(&self, actor: &Actor, new: NewMapBuild) -> Result<(MapBuild, Task)> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board builds maps"));
        }
        self.write(|tx, now| {
            let agent = load_agent(tx, &new.agent_id)?;
            if agent.org_id != new.org_id {
                return Err(OrgError::not_found("Agent"));
            }
            if agent.status != AgentStatus::Idle && agent.status != AgentStatus::Running {
                return Err(OrgError::conflict(format!("{} is {}, so this wouldn't run. Resume them or choose someone else.", agent.name, agent.status), None));
            }
            let busy: bool = tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM map_builds WHERE org_id = ?1 AND repo_path = ?2 AND kind = ?3 AND IFNULL(service_id, '') = IFNULL(?4, '') AND state = 'building')",
                    params![new.org_id, new.repo_path, new.kind.as_str(), new.service_id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            if busy {
                return Err(OrgError::conflict("This map is already being built", None));
            }
            let task = create_task_in_tx(
                tx,
                now,
                actor,
                NewTask {
                    org_id: new.org_id.clone(),
                    title: new.title.clone(),
                    description: Some(new.request.clone()),
                    project_id: new.project_id.clone(),
                    assignee_agent_id: Some(new.agent_id.clone()),
                    origin: Some(TaskOrigin::MapBuild),
                    ..Default::default()
                },
            )?
            .task;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO map_builds (id, org_id, repo_path, kind, service_id, service_label, agent_id, task_id, document_key, commit_sha, state, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'building', ?11)",
                params![id, new.org_id, new.repo_path, new.kind.as_str(), new.service_id, new.service_label, new.agent_id, task.id, new.document_key, new.commit, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&new.org_id, actor, "map_build.started", "map_build", &id)
                    .agent(&new.agent_id)
                    .details(json!({ "repo": new.repo_path, "kind": new.kind.as_str(), "service": new.service_label })),
            )?;
            Ok((load_build(tx, &id)?, task))
        })
    }

    /// A build's run ended: `Ok` is the document and revision it drew; `Err`
    /// says why it didn't. Closes the hidden task, frees an agent the failure
    /// left in `error` (a map going wrong shouldn't stop its other work) and
    /// writes `map_build.ready` or `map_build.failed`. Only a build still in
    /// flight moves; a second call does nothing.
    pub fn finish_map_build(&self, build_id: &str, result: std::result::Result<(Id, i64), &str>) -> Result<()> {
        self.write(|tx, now| {
            let build = load_build(tx, build_id)?;
            if build.state != MapBuildState::Building {
                return Ok(());
            }
            let at = sql::ts(now);
            let ok = result.is_ok();
            match &result {
                Ok((doc, rev)) => {
                    tx.execute("UPDATE map_builds SET state = 'ready', document_id = ?2, revision = ?3, error = NULL, finished_at = ?4 WHERE id = ?1", params![build_id, doc, rev, at]).map_err(sql::err)?;
                }
                Err(why) => {
                    tx.execute("UPDATE map_builds SET state = 'failed', error = ?2, finished_at = ?3 WHERE id = ?1", params![build_id, why, at]).map_err(sql::err)?;
                    tx.execute("UPDATE agents SET status = 'idle', error_reason = NULL, updated_at = ?2 WHERE id = ?1 AND status = 'error'", params![build.agent_id, at]).map_err(sql::err)?;
                }
            }
            let status: TaskStatus = tx
                .query_row("SELECT status FROM tasks WHERE id = ?1", [&build.task_id], |r| sql::get_enum(r, "status", TaskStatus::parse))
                .map_err(sql::err)?;
            if !status.is_terminal() {
                let to = if ok && status == TaskStatus::InProgress { TaskStatus::Done } else { TaskStatus::Cancelled };
                transition_in_tx(tx, now, &Actor::System, &build.task_id, to, None)?;
            }
            ledger::record(
                tx,
                now,
                Entry::new(&build.org_id, &Actor::System, if ok { "map_build.ready" } else { "map_build.failed" }, "map_build", build_id)
                    .agent(&build.agent_id),
            )
        })
    }

    /// A ready build's map was redrawn as a new revision of its document
    /// (`Engine::redraw_map_build`): point the build at it and write
    /// `map_build.redrawn`. Only a ready build moves.
    pub fn set_map_build_revision(&self, actor: &Actor, build_id: &str, revision: i64) -> Result<MapBuild> {
        self.write(|tx, now| {
            let build = load_build(tx, build_id)?;
            if build.state != MapBuildState::Ready {
                return Err(OrgError::conflict("Only a drawn map can be redrawn", None));
            }
            tx.execute("UPDATE map_builds SET revision = ?2 WHERE id = ?1", params![build_id, revision]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&build.org_id, actor, "map_build.redrawn", "map_build", build_id).details(json!({ "revision": revision })))?;
            load_build(tx, build_id)
        })
    }

    /// The build a hidden task belongs to.
    pub fn map_build_for_task(&self, task_id: &str) -> Result<Option<MapBuild>> {
        self.read(|c| c.query_row(&format!("{SELECT} WHERE task_id = ?1"), [task_id], row_to_build).optional().map_err(sql::err))
    }

    /// One build by id.
    pub fn map_build(&self, id: &str) -> Result<MapBuild> {
        self.read(|c| load_build(c, id))
    }

    /// A company's builds, newest first (all repos, or one), at most 200.
    pub fn map_builds(&self, org_id: &str, repo_path: Option<&str>) -> Result<Vec<MapBuild>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!("{SELECT} WHERE org_id = ?1 AND (?2 IS NULL OR repo_path = ?2) ORDER BY created_at DESC, rowid DESC LIMIT 200"))
                .map_err(sql::err)?;
            let rows = stmt.query_map(params![org_id, repo_path], row_to_build).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
