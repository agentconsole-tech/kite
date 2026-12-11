//! The Home / Dashboard numbers (SPEC-implementation §10.9,
//! feature `activity/overview`): agents by status, tasks by status, this
//! month's spend against the org budget, what's waiting on the Board, and the
//! one active sprint with its progress, plus the **Spend & safety** strip
//! (`Safety`): the company budget's hard stop, and what Kite held back this
//! month. One call, computed here, ready to render.

use std::collections::BTreeMap;

use org_core::budget::{self, BudgetState, Limit};
use org_core::{Money, Result};
use rusqlite::params;
use serde::Serialize;

use crate::sql;
use crate::OrgStore;

/// Home's numbers for one org.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dashboard {
    /// `{ "idle": 2, "paused": 1, … }`, every status present (zero if none).
    pub agents: BTreeMap<String, i64>,
    pub tasks: BTreeMap<String, i64>,
    pub month_spend: Money,
    /// `None` = no org budget set.
    pub org_budget: Option<Money>,
    pub budget_state: BudgetState,
    pub pending_approvals: i64,
    pub open_incidents: i64,
    /// Recoveries the Board owns (exhausted or not retryable).
    pub recoveries: i64,
    /// Open questions and confirmations not dismissed.
    pub questions: i64,
    /// Open Guard findings, for the Map health line.
    pub red_findings: i64,
    pub amber_findings: i64,
    /// Red findings nothing is working on.
    pub findings_need_you: i64,
    /// Everything the Inbox shows: approvals + incidents + recoveries + questions + those findings.
    pub needs_you: i64,
    /// True when every non-terminated agent is paused (the
    /// "All agents in this organization are paused" banner).
    pub all_agents_paused: bool,
    /// The one active sprint with progress, so Home needs no second read.
    pub active_sprint: Option<crate::sprints::SprintProgress>,
    /// Home's Spend & safety strip: the leash and what it caught this month.
    pub safety: Safety,
}

/// What Kite's limits did this calendar month (UTC), for Home's Spend &
/// safety strip. Every count is for the same window as `month_spend`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Safety {
    /// True when a company budget exists (the hard-stop switch needs one).
    pub has_budget: bool,
    /// The company budget's hard stop: at the limit every agent pauses.
    /// `false` with no budget.
    pub hard_stop: bool,
    /// The company budget's warning percentage, so a toggle can keep it.
    pub warn_percent: Option<u8>,
    /// Runs stopped at the run time limit (`timed_out`).
    pub runs_capped: i64,
    /// Run starts a hard budget refused (`run.blocked_by_budget`), counted
    /// once per task (or per agent for task-less runs), since a refused start
    /// is tried again after a backoff.
    pub runs_refused: i64,
    /// The estimated cost of those refused runs: the largest estimate per
    /// task, summed. An estimate, never charged.
    pub stopped: Money,
    /// Risky actions an agent asked the Board for (`tool_call` approvals
    /// created this month).
    pub actions_held: i64,
    /// Of those, still waiting on the Board.
    pub actions_waiting: i64,
    /// Of those, the Board turned down.
    pub actions_refused: i64,
    /// One plain sentence for the strip, e.g. "Kite stopped about $4.50 of
    /// runs this month." or "Nothing needed stopping this month."
    pub summary: String,
}

fn plural(n: i64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The strip's sentence (see [`Safety::summary`]).
fn safety_summary(runs_refused: i64, stopped: Money, runs_capped: i64, actions_refused: i64) -> String {
    let mut caught = Vec::new();
    if runs_refused > 0 {
        caught.push(format!("kept {} from starting", plural(runs_refused, "run", "runs")));
    }
    if runs_capped > 0 {
        caught.push(format!("stopped {} at the time limit", plural(runs_capped, "run", "runs")));
    }
    if actions_refused > 0 {
        caught.push(format!("blocked {} you turned down", plural(actions_refused, "action", "actions")));
    }
    let lead = if stopped.micros() > 0 {
        format!("Kite stopped about {stopped} of runs this month")
    } else if caught.is_empty() {
        return "Nothing needed stopping this month.".to_string()
    } else {
        "This month Kite".to_string()
    };
    if caught.is_empty() {
        return format!("{lead}.");
    }
    let list = match caught.len() {
        1 => caught.remove(0),
        _ => {
            let last = caught.pop().unwrap_or_default();
            format!("{} and {last}", caught.join(", "))
        }
    };
    if stopped.micros() > 0 {
        format!("{lead}: it {list}.")
    } else {
        format!("{lead} {list}.")
    }
}

fn counts(
    c: &rusqlite::Connection,
    sql_text: &str,
    org_id: &str,
    all: &[&str],
) -> Result<BTreeMap<String, i64>> {
    let mut map: BTreeMap<String, i64> = all.iter().map(|s| (s.to_string(), 0)).collect();
    let mut stmt = c.prepare(sql_text).map_err(sql::err)?;
    let rows = stmt
        .query_map([org_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(sql::err)?;
    for row in rows {
        let (k, v) = row.map_err(sql::err)?;
        map.insert(k, v);
    }
    Ok(map)
}

impl OrgStore {
    /// Home's numbers in one read.
    pub fn dashboard(&self, org_id: &str) -> Result<Dashboard> {
        let now = self.now();
        self.read(|c| {
            crate::orgs::load_org(c, org_id)?;
            let agent_statuses: Vec<&str> = org_core::AgentStatus::ALL.iter().map(|s| s.as_str()).collect();
            let task_statuses: Vec<&str> = org_core::TaskStatus::ALL.iter().map(|s| s.as_str()).collect();
            let agents = counts(c, "SELECT status, COUNT(*) FROM agents WHERE org_id = ?1 GROUP BY status", org_id, &agent_statuses)?;
            let tasks = counts(c, "SELECT status, COUNT(*) FROM tasks WHERE org_id = ?1 AND conversation_agent_id IS NULL AND origin NOT IN ('status_card', 'skill_test', 'map_build') GROUP BY status", org_id, &task_statuses)?;
            let (start, end) = budget::month_window(now);
            let month_spend: Money = c
                .query_row(
                    "SELECT COALESCE(SUM(cost_micros), 0) FROM cost_events WHERE org_id = ?1 AND occurred_at >= ?2 AND occurred_at < ?3",
                    params![org_id, sql::ts(start), sql::ts(end)],
                    |r| Ok(Money(r.get(0)?)),
                )
                .map_err(sql::err)?;
            let org_policy: Option<(i64, i64, i64)> = c
                .query_row(
                    "SELECT amount_micros, warn_percent, hard_stop FROM budget_policies WHERE org_id = ?1 AND scope = 'org' AND scope_id = ?1 AND active = 1",
                    [org_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .ok();
            let budget_state = match org_policy {
                Some((amount, warn, hard)) => budget::evaluate(&Limit { amount: Money(amount), warn_percent: warn as u8, hard_stop: hard != 0 }, month_spend),
                None => BudgetState::Unlimited,
            };
            let one = |q: &str| -> Result<i64> { c.query_row(q, [org_id], |r| r.get(0)).map_err(sql::err) };
            let pending_approvals = one("SELECT COUNT(*) FROM approvals WHERE org_id = ?1 AND status IN ('pending', 'revision_requested') AND NOT (type = 'plan' AND status = 'revision_requested')")?;
            let red_findings = one("SELECT COUNT(*) FROM findings WHERE org_id = ?1 AND status = 'open' AND severity = 'red'")?;
            let amber_findings = one("SELECT COUNT(*) FROM findings WHERE org_id = ?1 AND status = 'open' AND severity = 'amber'")?;
            let findings_need_you = one("SELECT COUNT(*) FROM findings f LEFT JOIN tasks t ON t.id = f.task_id LEFT JOIN goals g ON g.id = f.goal_id WHERE f.org_id = ?1 AND f.status = 'open' AND f.severity = 'red' AND (t.id IS NULL OR t.status IN ('done', 'cancelled')) AND (g.id IS NULL OR g.status NOT IN ('planned', 'active'))")?;
            let open_incidents = one("SELECT COUNT(*) FROM budget_incidents WHERE org_id = ?1 AND status = 'open'")?;
            let recoveries = one("SELECT COUNT(*) FROM recovery_actions WHERE org_id = ?1 AND status = 'needs_board'")?;
            let questions = one("SELECT COUNT(*) FROM interactions WHERE org_id = ?1 AND status = 'pending' AND dismissed_at IS NULL")?;
            let live: i64 = agents.iter().filter(|(k, _)| *k != "terminated").map(|(_, v)| v).sum();
            let all_agents_paused = live > 0 && agents.get("paused").copied().unwrap_or(0) == live;
            let active_sprint = crate::sprints::active_progress(c, org_id, crate::sprints::local_date(now), now)?;
            let (from, to) = (sql::ts(start), sql::ts(end));
            let window = |q: &str| -> Result<i64> { c.query_row(q, params![org_id, from, to], |r| r.get(0)).map_err(sql::err) };
            let runs_capped = window("SELECT COUNT(*) FROM runs WHERE org_id = ?1 AND status = 'timed_out' AND finished_at >= ?2 AND finished_at < ?3")?;
            let (runs_refused, stopped): (i64, i64) = c
                .query_row(
                    "SELECT COUNT(*), COALESCE(SUM(est), 0) FROM (
                         SELECT MAX(COALESCE(json_extract(details, '$.estimate'), 0)) AS est FROM ledger
                         WHERE org_id = ?1 AND action = 'run.blocked_by_budget' AND created_at >= ?2 AND created_at < ?3
                         GROUP BY COALESCE(json_extract(details, '$.taskId'), 'agent:' || entity_id))",
                    params![org_id, from, to],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(sql::err)?;
            let held = "FROM approvals WHERE org_id = ?1 AND type = 'tool_call' AND created_at >= ?2 AND created_at < ?3";
            let actions_held = window(&format!("SELECT COUNT(*) {held}"))?;
            let actions_waiting = window(&format!("SELECT COUNT(*) {held} AND status IN ('pending', 'revision_requested')"))?;
            let actions_refused = window(&format!("SELECT COUNT(*) {held} AND status = 'rejected'"))?;
            let stopped = Money(stopped);
            let safety = Safety {
                has_budget: org_policy.is_some_and(|(a, _, _)| a > 0),
                hard_stop: org_policy.is_some_and(|(a, _, h)| a > 0 && h != 0),
                warn_percent: org_policy.map(|(_, w, _)| w as u8),
                runs_capped,
                runs_refused,
                stopped,
                actions_held,
                actions_waiting,
                actions_refused,
                summary: safety_summary(runs_refused, stopped, runs_capped, actions_refused),
            };
            Ok(Dashboard {
                agents,
                tasks,
                month_spend,
                org_budget: org_policy.map(|(a, _, _)| Money(a)).filter(|m| m.micros() > 0),
                budget_state,
                pending_approvals,
                open_incidents,
                recoveries,
                questions,
                red_findings,
                amber_findings,
                findings_need_you,
                needs_you: pending_approvals + open_incidents + recoveries + questions + findings_need_you,
                all_agents_paused,
                active_sprint,
                safety,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reads_as_one_sentence() {
        assert_eq!(safety_summary(0, Money(0), 0, 0), "Nothing needed stopping this month.");
        assert_eq!(
            safety_summary(2, Money::from_cents(450), 0, 0),
            "Kite stopped about $4.50 of runs this month: it kept 2 runs from starting."
        );
        assert_eq!(
            safety_summary(1, Money::from_cents(50), 1, 3),
            "Kite stopped about $0.50 of runs this month: it kept 1 run from starting, stopped 1 run at the time limit and blocked 3 actions you turned down."
        );
        assert_eq!(safety_summary(0, Money(0), 2, 0), "This month Kite stopped 2 runs at the time limit.");
    }
}
