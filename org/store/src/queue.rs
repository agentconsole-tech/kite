//! Queries the engine's orchestrator uses to decide what to start next
//! (heartbeat queue admission, `doc/SPEC-implementation.md` §6.3).
//!
//! **Ready work** is a task that is assigned to an agent, is `todo` (or
//! `in_progress` with no live run: interrupted, sent back, or resumed after
//! a pause), has no unfinished blockers, sits in an active org and project,
//! and whose agent is `idle` with no queued or running run. One task per
//! agent per pass, most urgent first, then oldest. Tasks under recovery wait
//! for their retry time, or for the Board when it owns the recovery.

use org_core::{Actor, Agent, Money, OrgError, Result, Run, Task};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

use crate::agents::load_agent;
use crate::runs::row_to_run;
use crate::sql;
use crate::tasks::row_to_task;
use crate::OrgStore;

/// A task ready to start, with the agent that will run it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadyWork {
    pub task: Task,
    pub agent: Agent,
}

impl OrgStore {
    /// Up to `limit` (task, agent) pairs, at most one per agent.
    pub fn ready_work(&self, limit: usize) -> Result<Vec<ReadyWork>> {
        self.ready_work_filtered(limit, None)
    }

    /// [`Self::ready_work`] for the agents hosted on one device of a shared org.
    pub fn ready_work_on_device(&self, device_id: &str) -> Result<Vec<ReadyWork>> {
        self.ready_work_filtered(usize::MAX, Some(device_id))
    }

    fn ready_work_filtered(&self, limit: usize, device_id: Option<&str>) -> Result<Vec<ReadyWork>> {
        let now = self.now();
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT t.* FROM tasks t
                     JOIN agents a ON a.id = t.assignee_agent_id
                     JOIN orgs o ON o.id = t.org_id
                     LEFT JOIN projects p ON p.id = t.project_id
                     WHERE a.status = 'idle'
                       AND (?2 IS NULL OR EXISTS (SELECT 1 FROM agent_hosts h WHERE h.agent_id = a.id AND h.device_id = ?2))
                       AND (t.status = 'todo' OR (t.status = 'in_progress' AND t.execution_run_id IS NULL))
                       AND o.archived_at IS NULL AND o.paused_at IS NULL
                       AND (p.id IS NULL OR (p.archived_at IS NULL AND p.paused_at IS NULL))
                       AND NOT EXISTS (
                           SELECT 1 FROM task_blockers b JOIN tasks bt ON bt.id = b.blocked_by
                           WHERE b.task_id = t.id AND bt.status NOT IN ('done', 'cancelled'))
                       AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.agent_id = a.id AND r.status IN ('queued', 'running'))
                       -- A paused tree (holds.rs): the task or any ancestor carries an active hold.
                       AND t.id NOT IN (
                           WITH RECURSIVE held(id) AS (
                               SELECT root_task_id FROM task_holds WHERE released_at IS NULL
                               UNION SELECT c.id FROM tasks c JOIN held ON c.parent_id = held.id)
                           SELECT id FROM held)
                       AND NOT EXISTS (
                           SELECT 1 FROM recovery_actions ra
                           WHERE ra.task_id = t.id AND (ra.status = 'needs_board'
                              OR (ra.status IN ('retrying', 'waiting_quota') AND ra.next_attempt_at > ?1)))
                     ORDER BY CASE t.priority WHEN 'critical' THEN 0 WHEN 'high' THEN 1 WHEN 'medium' THEN 2 ELSE 3 END,
                              t.status = 'in_progress' DESC, t.created_at, t.number",
                )
                .map_err(sql::err)?;
            let tasks: Vec<Task> = stmt.query_map(params![sql::ts(now), device_id], row_to_task).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            let mut out: Vec<ReadyWork> = Vec::new();
            for task in tasks {
                if out.len() >= limit {
                    break;
                }
                let agent_id = task.assignee_agent_id.clone().unwrap_or_default();
                if out.iter().any(|w| w.agent.id == agent_id) {
                    continue;
                }
                out.push(ReadyWork { agent: load_agent(c, &agent_id)?, task });
            }
            Ok(out)
        })
    }

    /// Runs queued or running across every org (for the concurrency cap).
    pub fn live_run_count(&self) -> Result<usize> {
        self.read(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM runs WHERE status IN ('queued', 'running')",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as usize)
            .map_err(sql::err)
        })
    }

    /// The agent's queued or running runs (pause and terminate stop these).
    pub fn live_runs(&self, agent_id: &str) -> Result<Vec<Run>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM runs WHERE agent_id = ?1 AND status IN ('queued', 'running') ORDER BY created_at")
                .map_err(sql::err)?;
            let rows = stmt.query_map([agent_id], row_to_run).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Runs still running that started before `before`, oldest first (the
    /// engine's run time limit).
    pub fn runs_running_since(&self, before: org_core::Timestamp) -> Result<Vec<Run>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM runs WHERE status = 'running' AND started_at IS NOT NULL AND started_at < ?1 ORDER BY started_at")
                .map_err(sql::err)?;
            let rows = stmt.query_map([sql::ts(before)], row_to_run).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// The run whose transcript is `chat_id`, if the org engine owns that chat.
    pub fn run_by_chat(&self, chat_id: &str) -> Result<Option<Run>> {
        self.read(|c| {
            c.query_row(
                "SELECT * FROM runs WHERE chat_id = ?1 ORDER BY created_at DESC LIMIT 1",
                [chat_id],
                row_to_run,
            )
            .optional()
            .map_err(sql::err)
        })
    }

    /// The most recent chat used for this task by this agent, so follow-up
    /// runs continue the same conversation (the `agent_task_sessions` shape).
    pub fn task_session_chat(&self, task_id: &str, agent_id: &str) -> Result<Option<String>> {
        self.read(|c| {
            c.query_row(
                // After a conversation's `/new`, older sessions aren't resumed.
                "SELECT r.chat_id FROM runs r JOIN tasks t ON t.id = r.task_id
                 WHERE r.task_id = ?1 AND r.agent_id = ?2 AND r.chat_id IS NOT NULL
                   AND (t.conversation_reset_at IS NULL OR r.created_at > t.conversation_reset_at)
                 ORDER BY r.created_at DESC LIMIT 1",
                params![task_id, agent_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql::err)
        })
    }

    /// Start the task's next run in a fresh CLI session (the
    /// `runs-adapters/session` reset): earlier chats are no longer resumed and
    /// an earlier failure isn't carried into the prompt. Refused while a run is
    /// live. Reuses `tasks.conversation_reset_at`, the same marker a
    /// conversation's `/new` sets, so every session lookup already honours it.
    pub fn reset_task_session(&self, actor: &Actor, task_id: &str) -> Result<()> {
        self.write(|tx, now| {
            let task = crate::tasks::load_task(tx, task_id)?;
            let live: bool = tx
                .query_row("SELECT EXISTS (SELECT 1 FROM runs WHERE task_id = ?1 AND status IN ('queued', 'running'))", [task_id], |r| r.get(0))
                .map_err(sql::err)?;
            if live {
                return Err(OrgError::conflict(format!("{} has a run in progress; stop it first", task.identifier), None));
            }
            tx.execute("UPDATE tasks SET conversation_reset_at = ?2 WHERE id = ?1", params![task_id, sql::ts(now)]).map_err(sql::err)?;
            crate::ledger::record(tx, now, crate::ledger::Entry::new(&task.org_id, actor, "task.session_reset", "task", task_id))?;
            Ok(())
        })
    }

    /// Average cost of the agent's last `n` finished runs (the admission
    /// estimate); `fallback` when it has none.
    pub fn estimate_run_cost(&self, agent_id: &str, n: u32, fallback: Money) -> Result<Money> {
        self.read(|c| {
            load_agent(c, agent_id)?;
            let avg: Option<f64> = c
                .query_row(
                    "SELECT AVG(cost_micros) FROM (SELECT cost_micros FROM runs WHERE agent_id = ?1 AND status = 'succeeded'
                     ORDER BY created_at DESC LIMIT ?2)",
                    params![agent_id, n],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            Ok(avg.map(|a| Money(a.round() as i64)).filter(|m| m.micros() > 0).unwrap_or(fallback))
        })
    }
}
