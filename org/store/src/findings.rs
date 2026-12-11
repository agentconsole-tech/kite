//! Guard's findings over time (plan/v2 04-roadmap M3). A scan reports what it sees now;
//! this keeps each finding's life: new, still there, gone (resolved), back again, or
//! accepted by the Board (dismissed). Rules are `org_core::guard`.
//!
//! Nothing here can hold a secret: `agent_map::guard` reports a kind and a location.

use org_core::guard::{FindingSeverity, FindingStatus};
use org_core::{
    Actor, Id, OrgError, Result, Task, TaskOrigin, TaskPriority, TaskStatus, Timestamp,
};
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::{create_task_in_tx, load_task, NewTask};
use crate::OrgStore;

/// What a scan saw.
#[derive(Debug, Clone)]
pub struct SeenFinding {
    pub fingerprint: String,
    pub check: String,
    pub severity: FindingSeverity,
    pub title: String,
    pub detail: String,
    pub file: String,
    pub line: i64,
    pub node_id: Option<String>,
}

/// A finding as the Board sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub id: Id,
    pub org_id: Id,
    pub repo_path: String,
    pub check: String,
    pub severity: FindingSeverity,
    pub status: FindingStatus,
    pub title: String,
    pub detail: String,
    pub file: String,
    pub line: i64,
    pub node_id: Option<String>,
    pub task_id: Option<Id>,
    /// The task's identifier and status, when it has one.
    pub task_identifier: Option<String>,
    pub task_status: Option<TaskStatus>,
    /// A goal still in play has taken this on, so Guard won't start its own task.
    pub goal_id: Option<Id>,
    /// Open with nothing working on it: the Board should decide.
    pub needs_board: bool,
    pub note: Option<String>,
    pub first_seen_at: Timestamp,
    pub last_seen_at: Timestamp,
}

/// What a scan changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindingsDelta {
    pub new_red: usize,
    pub new_amber: usize,
    pub resolved: usize,
    pub reopened: usize,
}

const SELECT: &str = "SELECT f.*, t.identifier AS task_identifier, t.status AS task_status, g.status IN ('planned', 'active') AS goal_live FROM findings f LEFT JOIN tasks t ON t.id = f.task_id LEFT JOIN goals g ON g.id = f.goal_id";

fn row_to_finding(r: &Row<'_>) -> rusqlite::Result<Finding> {
    let status = sql::get_enum(r, "status", FindingStatus::parse)?;
    let severity = sql::get_enum(r, "severity", FindingSeverity::parse)?;
    let task_status = sql::get_enum_opt(r, "task_status", TaskStatus::parse)?;
    let claimed = r.get::<_, Option<bool>>("goal_live")?.unwrap_or(false);
    Ok(Finding {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        repo_path: r.get("repo_path")?,
        check: r.get("check_name")?,
        severity,
        status,
        title: r.get("title")?,
        detail: r.get("detail")?,
        file: r.get("file")?,
        line: r.get("line")?,
        node_id: r.get("node_id")?,
        task_id: r.get("task_id")?,
        task_identifier: r.get("task_identifier")?,
        goal_id: if claimed { r.get("goal_id")? } else { None },
        needs_board: status == FindingStatus::Open
            && !claimed
            && task_status.is_none_or(TaskStatus::is_terminal),
        task_status,
        note: r.get("note")?,
        first_seen_at: sql::get_ts(r, "first_seen_at")?,
        last_seen_at: sql::get_ts(r, "last_seen_at")?,
    })
}

impl OrgStore {
    /// Bring a repo's findings in line with what a scan just saw, in one transaction.
    pub fn record_findings(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo: &str,
        seen: &[SeenFinding],
    ) -> Result<FindingsDelta> {
        self.write(|tx, now| {
            let at = sql::ts(now);
            let mut delta = FindingsDelta::default();
            let existing: Vec<(Id, String, String)> = {
                let mut stmt = tx.prepare("SELECT id, fingerprint, status FROM findings WHERE org_id = ?1 AND repo_path = ?2").map_err(sql::err)?;
                let rows = stmt.query_map(params![org_id, repo], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            for s in seen {
                match existing.iter().find(|(_, fp, _)| *fp == s.fingerprint) {
                    Some((id, _, status)) => {
                        tx.execute(
                            "UPDATE findings SET severity = ?2, title = ?3, detail = ?4, file = ?5, line = ?6, node_id = ?7, last_seen_at = ?8 WHERE id = ?1",
                            params![id, s.severity.as_str(), s.title, s.detail, s.file, s.line, s.node_id, at],
                        )
                        .map_err(sql::err)?;
                        if status == FindingStatus::Resolved.as_str() {
                            // Back again: its old task is history, so it can get a new one.
                            tx.execute("UPDATE findings SET status = 'open', task_id = NULL WHERE id = ?1", [id]).map_err(sql::err)?;
                            ledger::record(tx, now, Entry::new(org_id, actor, "guard.reopened", "finding", id).details(json!({ "title": s.title })))?;
                            delta.reopened += 1;
                        }
                    }
                    None => {
                        tx.execute(
                            "INSERT INTO findings (id, org_id, repo_path, fingerprint, check_name, severity, status, title, detail, file, line, node_id, first_seen_at, last_seen_at)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'open', ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
                            params![sql::new_id(), org_id, repo, s.fingerprint, s.check, s.severity.as_str(), s.title, s.detail, s.file, s.line, s.node_id, at],
                        )
                        .map_err(sql::err)?;
                        match s.severity {
                            FindingSeverity::Red => delta.new_red += 1,
                            FindingSeverity::Amber => delta.new_amber += 1,
                        }
                    }
                }
            }
            for (id, fp, status) in &existing {
                if status == FindingStatus::Open.as_str() && !seen.iter().any(|s| s.fingerprint == *fp) {
                    tx.execute("UPDATE findings SET status = 'resolved', resolved_at = ?2 WHERE id = ?1", params![id, at]).map_err(sql::err)?;
                    ledger::record(tx, now, Entry::new(org_id, actor, "guard.resolved", "finding", id))?;
                    delta.resolved += 1;
                }
            }
            tx.execute("UPDATE map_snapshots SET guard_checked_at = ?3 WHERE org_id = ?1 AND repo_path = ?2", params![org_id, repo, at]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "guard.scanned", "org", org_id).details(json!({ "repo": repo, "newRed": delta.new_red, "newAmber": delta.new_amber, "resolved": delta.resolved })))?;
            if delta.new_red + delta.reopened > 0 {
                ledger::record(tx, now, Entry::new(org_id, actor, "guard.new_red", "org", org_id).details(json!({ "count": delta.new_red + delta.reopened, "repo": repo })))?;
            }
            Ok(delta)
        })
    }

    /// Findings that are open or dismissed, worst first. Resolved ones are history in the Ledger.
    pub fn findings(&self, org_id: &str) -> Result<Vec<Finding>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!("{SELECT} WHERE f.org_id = ?1 AND f.status <> 'resolved' ORDER BY f.status = 'dismissed', f.severity = 'amber', f.first_seen_at, f.fingerprint"))
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_finding).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One finding.
    pub fn finding(&self, id: &str) -> Result<Finding> {
        self.read(|c| {
            c.query_row(&format!("{SELECT} WHERE f.id = ?1"), [id], row_to_finding)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Finding"))
        })
    }

    /// Create the task that fixes a finding, once. Refused while a task is still on it.
    pub fn create_finding_task(
        &self,
        actor: &Actor,
        finding_id: &Id,
        assignee: &Id,
    ) -> Result<Task> {
        self.write(|tx, now| {
            let f = tx.query_row(&format!("{SELECT} WHERE f.id = ?1"), [finding_id], row_to_finding).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Finding"))?;
            if f.status != FindingStatus::Open {
                return Err(OrgError::conflict("This finding is no longer open", None));
            }
            if let Some(i) = f.task_identifier.as_ref().filter(|_| !f.needs_board) {
                return Err(OrgError::conflict(format!("{i} is already working on this"), None));
            }
            let project: Option<Id> = tx.query_row("SELECT id FROM projects WHERE org_id = ?1 AND repo_path = ?2 AND archived_at IS NULL LIMIT 1", params![f.org_id, f.repo_path], |r| r.get(0)).optional().map_err(sql::err)?;
            let task = create_task_in_tx(
                tx,
                now,
                actor,
                NewTask {
                    org_id: f.org_id.clone(),
                    title: format!("Fix: {}", f.title),
                    description: Some(format!("{}\n\nFound by Guard in {}, line {}. Kite's next scan closes this finding if the problem is gone.", f.detail, f.file, f.line)),
                    project_id: project,
                    priority: Some(if f.severity == FindingSeverity::Red { TaskPriority::High } else { TaskPriority::Medium }),
                    assignee_agent_id: Some(assignee.clone()),
                    origin: Some(TaskOrigin::Finding),
                    ..Default::default()
                },
            )?
            .task;
            tx.execute("UPDATE findings SET task_id = ?2 WHERE id = ?1", params![finding_id, task.id]).map_err(sql::err)?;
            load_task(tx, &task.id)
        })
    }

    /// A goal takes these findings on. Its plan will fix them, so a scan mustn't start
    /// a second task for each. It lapses when the goal closes or its plan is rejected.
    pub fn claim_findings(&self, ids: &[Id], goal_id: &Id) -> Result<()> {
        self.write(|tx, _| {
            for id in ids {
                tx.execute(
                    "UPDATE findings SET goal_id = ?2 WHERE id = ?1",
                    params![id, goal_id],
                )
                .map_err(sql::err)?;
            }
            Ok(())
        })
    }

    /// The Board accepts a finding, with why. It stays quiet while it stands.
    pub fn dismiss_finding(&self, actor: &Actor, finding_id: &Id, note: &str) -> Result<Finding> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board can accept a finding"));
        }
        let note = note.trim();
        if note.is_empty() {
            return Err(OrgError::invalid(
                "Say why this is acceptable, for whoever reads it later",
            ));
        }
        self.write(|tx, now| {
            let org: String = tx.query_row("SELECT org_id FROM findings WHERE id = ?1", [finding_id], |r| r.get(0)).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Finding"))?;
            tx.execute("UPDATE findings SET status = 'dismissed', note = ?2 WHERE id = ?1 AND status = 'open'", params![finding_id, note]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&org, actor, "guard.dismissed", "finding", finding_id).details(json!({ "note": note })))?;
            tx.query_row(&format!("{SELECT} WHERE f.id = ?1"), [finding_id], row_to_finding).map_err(sql::err)
        })
    }

    /// Undo a dismissal.
    pub fn reopen_finding(&self, actor: &Actor, finding_id: &Id) -> Result<Finding> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board can reopen a finding"));
        }
        self.write(|tx, now| {
            let org: String = tx.query_row("SELECT org_id FROM findings WHERE id = ?1", [finding_id], |r| r.get(0)).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Finding"))?;
            tx.execute("UPDATE findings SET status = 'open', note = NULL WHERE id = ?1 AND status = 'dismissed'", [finding_id]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&org, actor, "guard.reopened", "finding", finding_id))?;
            tx.query_row(&format!("{SELECT} WHERE f.id = ?1"), [finding_id], row_to_finding).map_err(sql::err)
        })
    }
}
