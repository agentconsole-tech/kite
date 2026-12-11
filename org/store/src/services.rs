//! Workspace services, store v40 (`workspaces/services`): dev
//! servers and other long-running commands in a task's worktree. A row holds
//! the command, its state, the supervised process handle and the URL it
//! printed; logs stay in the supervisor's memory. Rules are `org_core::services`.

use org_core::services::{check_service, ServiceStatus};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::{sql, OrgStore};

/// One service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceService {
    pub id: Id,
    pub org_id: Id,
    pub task_id: Id,
    pub name: String,
    pub command: String,
    pub status: ServiceStatus,
    /// The supervisor's handle while running.
    pub handle: Option<String>,
    pub url: Option<String>,
    pub exit_detail: Option<String>,
    pub started_at: Timestamp,
    pub stopped_at: Option<Timestamp>,
}

fn row_to_service(r: &Row<'_>) -> rusqlite::Result<WorkspaceService> {
    let status: String = r.get("status")?;
    Ok(WorkspaceService {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        name: r.get("name")?,
        command: r.get("command")?,
        status: ServiceStatus::parse(&status),
        handle: r.get("handle")?,
        url: r.get("url")?,
        exit_detail: r.get("exit_detail")?,
        started_at: sql::get_ts(r, "started_at")?,
        stopped_at: sql::get_ts_opt(r, "stopped_at")?,
    })
}

impl OrgStore {
    /// Record a started service (Board only), with a Ledger row.
    pub fn start_service_row(
        &self,
        actor: &Actor,
        task_id: &Id,
        name: &str,
        command: &str,
        handle: &str,
    ) -> Result<WorkspaceService> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board starts workspace services",
            ));
        }
        let (name, command) = check_service(name, command)?;
        self.write(|tx, now| {
            let org: String = tx.query_row("SELECT org_id FROM tasks WHERE id = ?1", [task_id], |r| r.get(0)).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Task"))?;
            let id = sql::new_id();
            tx.execute("INSERT INTO workspace_services (id, org_id, task_id, name, command, status, handle, started_at) VALUES (?1, ?2, ?3, ?4, ?5, 'running', ?6, ?7)", params![id, org, task_id, name, command, handle, sql::ts(now)]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&org, actor, "service.started", "task", task_id).details(json!({ "name": name, "command": command })))?;
            tx.query_row("SELECT * FROM workspace_services WHERE id = ?1", [&id], row_to_service).map_err(sql::err)
        })
    }

    /// A task's services, newest first.
    pub fn task_services(&self, task_id: &str) -> Result<Vec<WorkspaceService>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT * FROM workspace_services WHERE task_id = ?1 ORDER BY started_at DESC, rowid DESC").map_err(sql::err)?;
            let rows = stmt.query_map([task_id], row_to_service).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One service.
    pub fn service(&self, id: &str) -> Result<WorkspaceService> {
        self.read(|c| {
            c.query_row(
                "SELECT * FROM workspace_services WHERE id = ?1",
                [id],
                row_to_service,
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found("Service"))
        })
    }

    /// Remember the URL a running service printed (first one wins).
    pub fn set_service_url(&self, id: &str, url: &str) -> Result<()> {
        self.read(|c| {
            c.execute(
                "UPDATE workspace_services SET url = ?2 WHERE id = ?1 AND url IS NULL",
                params![id, url],
            )
            .map(|_| ())
            .map_err(sql::err)
        })
    }

    /// Mark a service ended (once): stopped by the Board, exited, or failed.
    pub fn end_service(
        &self,
        id: &str,
        status: ServiceStatus,
        detail: Option<&str>,
    ) -> Result<WorkspaceService> {
        let now = sql::ts(self.now());
        self.read(|c| {
            c.execute("UPDATE workspace_services SET status = ?2, exit_detail = ?3, stopped_at = ?4, handle = NULL WHERE id = ?1 AND status = 'running'", params![id, status.as_str(), detail, now]).map_err(sql::err)?;
            c.query_row("SELECT * FROM workspace_services WHERE id = ?1", [id], row_to_service).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Service"))
        })
    }

    /// Services still marked running (to reconcile after a restart, when no child survives).
    pub fn running_services(&self) -> Result<Vec<WorkspaceService>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM workspace_services WHERE status = 'running'")
                .map_err(sql::err)?;
            let rows = stmt.query_map([], row_to_service).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
