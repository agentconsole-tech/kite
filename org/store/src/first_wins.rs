//! The first run's first win (store v59 `first_wins`): one row per company
//! naming its task and agent. Rules are `org_core::first_run`; the engine
//! (`org_engine::first_run`) creates the task and acts on the run's end.
//!
//! - `resumed_agent`: the agent was paused (as a new team is) and Kite resumed it
//!   only for this task, so it is paused again once the result is in.
//! - `keep_running`: the Board has since pressed **Start** on the first goal, so
//!   the agent is the company's to use and stays resumed.
//!
//! The row is a pointer, not history: what happened is in the task and the Ledger.

use org_core::{Id, Result};
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;

use crate::sql;
use crate::OrgStore;

/// A company's first win.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstWin {
    pub org_id: Id,
    pub task_id: Id,
    pub agent_id: Id,
    /// Kite resumed the agent only for this task.
    pub resumed_agent: bool,
    /// The Board started the team since, so the agent stays resumed.
    pub keep_running: bool,
}

fn row_to_first_win(r: &Row<'_>) -> rusqlite::Result<FirstWin> {
    Ok(FirstWin {
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        agent_id: r.get("agent_id")?,
        resumed_agent: sql::get_bool(r, "resumed_agent")?,
        keep_running: sql::get_bool(r, "keep_running")?,
    })
}

impl OrgStore {
    /// The company's first win, if one was started.
    pub fn first_win(&self, org_id: &str) -> Result<Option<FirstWin>> {
        self.read(|c| {
            c.query_row("SELECT * FROM first_wins WHERE org_id = ?1", [org_id], row_to_first_win)
                .optional()
                .map_err(sql::err)
        })
    }

    /// The first win whose task this is, if any.
    pub fn first_win_for_task(&self, task_id: &str) -> Result<Option<FirstWin>> {
        self.read(|c| {
            c.query_row("SELECT * FROM first_wins WHERE task_id = ?1", [task_id], row_to_first_win)
                .optional()
                .map_err(sql::err)
        })
    }

    /// Record (or replace, when started again after a failure) the company's first win.
    pub fn save_first_win(&self, w: &FirstWin) -> Result<()> {
        self.write(|tx, now| {
            tx.execute(
                "INSERT INTO first_wins (org_id, task_id, agent_id, resumed_agent, keep_running, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (org_id) DO UPDATE SET task_id = excluded.task_id, agent_id = excluded.agent_id,
                     resumed_agent = excluded.resumed_agent, keep_running = excluded.keep_running",
                params![w.org_id, w.task_id, w.agent_id, w.resumed_agent, w.keep_running, sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// The Board started the team: the first win's agent stays resumed after it.
    pub fn keep_first_win_agent(&self, org_id: &str) -> Result<()> {
        self.write(|tx, _| {
            tx.execute("UPDATE first_wins SET keep_running = 1 WHERE org_id = ?1", [org_id]).map_err(sql::err)?;
            Ok(())
        })
    }

    /// First wins whose agent Kite still has to pause again: resumed only for the
    /// task, the team not started, and the task at a stopping point (a result,
    /// blocked, or cancelled by the Board without a turn ending).
    pub fn first_wins_to_settle(&self) -> Result<Vec<FirstWin>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT w.* FROM first_wins w JOIN tasks t ON t.id = w.task_id
                     WHERE w.resumed_agent = 1 AND w.keep_running = 0
                       AND t.status IN ('in_review', 'done', 'blocked', 'cancelled')",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([], row_to_first_win).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// The agent was paused again after its first win, so nothing is left to undo.
    pub fn first_win_settled(&self, org_id: &str) -> Result<()> {
        self.write(|tx, _| {
            tx.execute("UPDATE first_wins SET resumed_agent = 0 WHERE org_id = ?1", [org_id]).map_err(sql::err)?;
            Ok(())
        })
    }
}
