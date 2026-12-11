//! Each agent's track record, for the people (and routers) who assign work.
//!
//! This is derived, never stored: tasks by status, finished-work cycle time,
//! failed runs, spend and feedback votes over the last 30 days. The Board's
//! screens show it, and the router's triage prompt gets one line per teammate,
//! so "who should solve this" is an evidence question instead of a guess about
//! job titles.
//!
//! The window is deliberate. An agent that was strong three months ago but has
//! been stuck since should lose the next assignment to someone who is moving
//! work now.

use chrono::Duration;
use org_core::{AgentRole, AgentStatus, Id, Money, Result, Timestamp};
use rusqlite::params;
use serde::Serialize;

use crate::sql;
use crate::OrgStore;

/// How far back the record looks.
pub const WINDOW_DAYS: i64 = 30;

/// One agent's record over the window.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRecord {
    pub agent_id: Id,
    pub name: String,
    pub role: AgentRole,
    pub status: AgentStatus,
    pub reports_to: Option<Id>,
    pub reports_to_name: Option<String>,
    /// Open work of any kind (backlog through blocked).
    pub open: i64,
    pub in_review: i64,
    /// Blocked, erroring, or parked on delegated work.
    pub held_up: i64,
    /// Finished in the window.
    pub done: i64,
    /// Finished ever (a steady contributor still has a record after a quiet month).
    pub done_all_time: i64,
    pub runs: i64,
    pub failed_runs: i64,
    pub spend: Money,
    /// Mean hours from creation to done, finished tasks in the window.
    pub avg_cycle_hours: Option<f64>,
    pub up: i64,
    pub down: i64,
    /// Tasks this agent created (delegation given) in the window.
    pub handed_out: i64,
    pub last_done_at: Option<Timestamp>,
}

impl AgentRecord {
    /// Whether the agent has any evidence at all yet.
    pub fn proven(&self) -> bool {
        self.done_all_time > 0 || self.runs > 0
    }

    /// A compact line for a prompt. Money is rounded to cents; the caller
    /// decides how many of these fit.
    pub fn line(&self) -> String {
        let mut out = format!(
            "- **{}** — {} · {} · open {}",
            self.name,
            self.role.as_str(),
            self.status.as_str(),
            self.open
        );
        if self.done > 0 || self.done_all_time > 0 {
            out.push_str(&format!(" · done {} ({} all time)", self.done, self.done_all_time));
        }
        if let Some(h) = self.avg_cycle_hours {
            out.push_str(&format!(" · ~{h:.1}h per task"));
        }
        if self.failed_runs > 0 {
            out.push_str(&format!(" · {} failed run(s)", self.failed_runs));
        }
        out.push_str(&format!(" · ${:.2} spent", self.spend.micros() as f64 / 1_000_000.0));
        if self.up + self.down > 0 {
            out.push_str(&format!(" · feedback {}/{}", self.up, self.down));
        }
        if self.handed_out > 0 {
            out.push_str(&format!(" · delegated {}", self.handed_out));
        }
        if self.held_up > 0 {
            out.push_str(&format!(" · {} stuck", self.held_up));
        }
        if let Some(m) = &self.reports_to_name {
            out.push_str(&format!(" · reports to {m}"));
        }
        out
    }
}

impl OrgStore {
    /// Every agent in the company, with its record. Terminated agents are
    /// left out: they can't take work.
    pub fn agent_records(&self, org_id: &str) -> Result<Vec<AgentRecord>> {
        let since = self.now() - Duration::days(WINDOW_DAYS);
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT a.id, a.name, a.role, a.status, a.reports_to,
                        (SELECT name FROM agents m WHERE m.id = a.reports_to) AS reports_to_name,
                        (SELECT COUNT(*) FROM tasks t WHERE t.assignee_agent_id = a.id
                           AND t.status IN ('backlog','todo','in_progress','in_review','blocked')) AS open,
                        (SELECT COUNT(*) FROM tasks t WHERE t.assignee_agent_id = a.id AND t.status = 'in_review') AS in_review,
                        (SELECT COUNT(*) FROM tasks t WHERE t.assignee_agent_id = a.id
                           AND (t.status = 'blocked'
                                OR (t.status = 'todo' AND t.delegation_wait_at IS NOT NULL))) AS held_up,
                        (SELECT COUNT(*) FROM tasks t WHERE t.assignee_agent_id = a.id
                           AND t.status = 'done' AND t.completed_at >= ?2) AS done,
                        (SELECT COUNT(*) FROM tasks t WHERE t.assignee_agent_id = a.id AND t.status = 'done') AS done_all_time,
                        (SELECT COUNT(*) FROM runs r WHERE r.agent_id = a.id AND r.created_at >= ?2) AS runs,
                        (SELECT COUNT(*) FROM runs r WHERE r.agent_id = a.id AND r.status = 'failed' AND r.created_at >= ?2) AS failed_runs,
                        (SELECT COALESCE(SUM(r.cost_micros), 0) FROM runs r WHERE r.agent_id = a.id AND r.created_at >= ?2) AS spend_micros,
                        (SELECT AVG((julianday(t.completed_at) - julianday(t.created_at)) * 24) FROM tasks t
                           WHERE t.assignee_agent_id = a.id AND t.status = 'done' AND t.completed_at >= ?2) AS avg_hours,
                        (SELECT COUNT(*) FROM feedback_votes v WHERE v.agent_id = a.id AND v.vote = 'up' AND v.updated_at >= ?2) AS up,
                        (SELECT COUNT(*) FROM feedback_votes v WHERE v.agent_id = a.id AND v.vote = 'down' AND v.updated_at >= ?2) AS down,
                        (SELECT COUNT(*) FROM tasks t WHERE t.created_by_type = 'agent' AND t.created_by_id = a.id
                           AND t.created_at >= ?2) AS handed_out,
                        (SELECT MAX(t.completed_at) FROM tasks t WHERE t.assignee_agent_id = a.id AND t.status = 'done') AS last_done_at
                     FROM agents a
                     WHERE a.org_id = ?1 AND a.status <> 'terminated'
                     ORDER BY a.name",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(params![org_id, sql::ts(since)], |r| {
                    Ok(AgentRecord {
                        agent_id: r.get("id")?,
                        name: r.get("name")?,
                        role: sql::get_enum(r, "role", AgentRole::parse)?,
                        status: sql::get_enum(r, "status", AgentStatus::parse)?,
                        reports_to: r.get("reports_to")?,
                        reports_to_name: r.get("reports_to_name")?,
                        open: r.get("open")?,
                        in_review: r.get("in_review")?,
                        held_up: r.get("held_up")?,
                        done: r.get("done")?,
                        done_all_time: r.get("done_all_time")?,
                        runs: r.get("runs")?,
                        failed_runs: r.get("failed_runs")?,
                        spend: Money(r.get("spend_micros")?),
                        avg_cycle_hours: r.get("avg_hours")?,
                        up: r.get("up")?,
                        down: r.get("down")?,
                        handed_out: r.get("handed_out")?,
                        last_done_at: sql::get_ts_opt(r, "last_done_at")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
