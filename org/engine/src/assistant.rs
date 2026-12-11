//! Organization context for Brain's Assistant (plan/v2 04-roadmap M7: "daily brief, answers about
//! the org and Ledger"). Brain's model lives in `brain-runtime` and knows nothing about the org
//! crates, so the app asks this module for one bounded, current snapshot and puts it in the system
//! prompt. Everything here is read-only and computed from records Kite already keeps; no model is
//! called, so the snapshot says only what the store says.
//!
//! The snapshot is bounded on purpose: every reply is a fresh agent CLI process, so the prompt
//! carries the numbers, the roster, the newest work and the newest Ledger rows — not the whole
//! history.

use std::collections::HashMap;
use std::fmt::Write as _;

use org_core::budget::BudgetState;
use org_core::{Id, Result};
use org_store::ledger::LedgerQuery;
use org_store::tasks::TaskQuery;
use org_store::OrgStore;
use serde::Serialize;

/// How many recent Ledger rows go into the snapshot. Enough for "what happened lately", small
/// enough to keep the prompt tight.
pub const RECENT_LEDGER_ROWS: u32 = 30;

/// How many recently-updated tasks go into the snapshot.
const RECENT_TASKS: u32 = 15;

/// One org, as Brain should see it right now.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrgContext {
    pub org_id: Id,
    pub org_name: String,
    /// The snapshot as Markdown, ready for a system prompt or a brief.
    pub markdown: String,
    pub agents: usize,
    pub tasks: usize,
    pub needs_you: i64,
    pub ledger_rows: usize,
}

fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

fn actor_name(actor_type: &str, actor_id: &str, names: &HashMap<String, String>) -> String {
    match actor_type {
        "agent" => names
            .get(actor_id)
            .cloned()
            .unwrap_or_else(|| format!("agent {actor_id}")),
        "board" => "Board".into(),
        _ => "Kite".into(),
    }
}

/// Build the snapshot for `org_id`.
pub fn context(store: &OrgStore, org_id: &str) -> Result<OrgContext> {
    let org = store.org(org_id)?;
    let dashboard = store.dashboard(org_id)?;
    let brief = store.brief_last_day(org_id)?;
    let agents = store.agents(org_id)?;
    let names: HashMap<String, String> = agents
        .iter()
        .map(|a| (a.id.clone(), a.name.clone()))
        .collect();
    let tasks = store.tasks(&TaskQuery {
        org_id: org_id.to_string(),
        limit: Some(RECENT_TASKS),
        ..Default::default()
    })?;
    let task_total: i64 = dashboard.tasks.values().sum();
    let ledger = store.ledger(&LedgerQuery {
        org_id: org_id.to_string(),
        limit: Some(RECENT_LEDGER_ROWS),
        ..Default::default()
    })?;

    let mut md = String::new();
    let _ = writeln!(
        md,
        "## Live organization snapshot (highest priority source of truth)"
    );
    let _ = writeln!(md);
    let _ = writeln!(
        md,
        "Organization: {} (`{}`). {} agent(s), {task_total} task(s).",
        org.name,
        org.task_prefix,
        agents.len()
    );
    if let Some(description) = org.description.as_deref().filter(|d| !d.trim().is_empty()) {
        let _ = writeln!(md, "What it does: {}", clip(description, 400));
    }
    let _ = writeln!(md);

    let _ = writeln!(md, "### Waiting on the Board");
    if dashboard.needs_you == 0 {
        let _ = writeln!(md, "Nothing is waiting on the Board.");
    } else {
        let _ = writeln!(
            md,
            "{} item(s) need the Board: {} approval(s), {} budget incident(s), {} recovery action(s), {} question(s), {} red finding(s) with nobody on them.",
            dashboard.needs_you,
            dashboard.pending_approvals,
            dashboard.open_incidents,
            dashboard.recoveries,
            dashboard.questions,
            dashboard.findings_need_you
        );
        if dashboard.all_agents_paused {
            let _ = writeln!(md, "Every live agent is paused.");
        }
    }
    let _ = writeln!(md);

    let _ = writeln!(md, "### Agents");
    if agents.is_empty() {
        let _ = writeln!(md, "No agents hired yet.");
    } else {
        for a in agents.iter().take(40) {
            let title = a
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .map(|t| format!(" — {t}"))
                .unwrap_or_default();
            let _ = writeln!(
                md,
                "- {} ({}, {}{}, autonomy {})",
                a.name,
                a.role.as_str(),
                a.status.as_str(),
                title,
                a.autonomy
            );
        }
        if agents.len() > 40 {
            let _ = writeln!(md, "- …and {} more", agents.len() - 40);
        }
    }
    let _ = writeln!(md);

    let _ = writeln!(md, "### Work");
    let task_counts: Vec<String> = org_core::TaskStatus::ALL
        .iter()
        .filter_map(|s| {
            dashboard
                .tasks
                .get(s.as_str())
                .copied()
                .filter(|n| *n > 0)
                .map(|n| format!("{n} {}", s.as_str().replace('_', " ")))
        })
        .collect();
    let _ = writeln!(
        md,
        "Tasks by status: {}.",
        if task_counts.is_empty() {
            "none yet".to_string()
        } else {
            task_counts.join(", ")
        }
    );
    if !tasks.tasks.is_empty() {
        let _ = writeln!(md, "Most recently updated:");
        for t in tasks.tasks.iter().take(RECENT_TASKS as usize) {
            let who = t
                .assignee_agent_id
                .as_ref()
                .and_then(|id| names.get(id))
                .cloned()
                .or_else(|| t.assignee_user_id.as_ref().map(|_| "Board".to_string()))
                .unwrap_or_else(|| "unassigned".into());
            let _ = writeln!(
                md,
                "- {} [{}] {} — {}",
                t.identifier,
                t.status.as_str(),
                clip(&t.title, 120),
                who
            );
        }
    }
    let _ = writeln!(md);

    let budget = match dashboard.budget_state {
        BudgetState::Unlimited => "no monthly budget set".to_string(),
        BudgetState::Ok { percent } => format!("{percent}% of the monthly budget used"),
        BudgetState::Warn { percent } => {
            format!("{percent}% of the monthly budget used (past the warning line)")
        }
        BudgetState::Exceeded { percent } => {
            format!("{percent}% of the monthly budget used (at or over the limit)")
        }
    };
    let _ = writeln!(
        md,
        "### Spend\nThis month: {}{} — {budget}.",
        dashboard.month_spend,
        dashboard
            .org_budget
            .map(|b| format!(" of {b}"))
            .unwrap_or_default()
    );
    let _ = writeln!(md);

    let _ = writeln!(md, "### Last 24 hours");
    let _ = writeln!(md, "{}", brief.headline);
    if !brief.done.is_empty() {
        let _ = writeln!(md, "Finished:");
        for t in brief.done.iter().take(20) {
            let _ = writeln!(md, "- {} {}", t.identifier, clip(&t.title, 120));
        }
    }
    let _ = writeln!(md);

    let _ = writeln!(
        md,
        "### Recent Ledger (newest first, up to {RECENT_LEDGER_ROWS})"
    );
    if ledger.rows.is_empty() {
        let _ = writeln!(md, "The Ledger is empty.");
    } else {
        for row in &ledger.rows {
            let e = &row.entry;
            let who = actor_name(e.actor.type_str(), e.actor.id_str(), &names);
            let details = if e.details.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                String::new()
            } else {
                format!(" — {}", clip(&e.details.to_string(), 180))
            };
            let _ = writeln!(
                md,
                "- {} · {who} · {} · {} {}{}",
                e.created_at.format("%b %-d %H:%M"),
                e.action,
                e.entity_type,
                e.entity_id,
                details
            );
        }
    }

    Ok(OrgContext {
        org_id: org.id,
        org_name: org.name,
        markdown: md,
        agents: agents.len(),
        tasks: task_total as usize,
        needs_you: dashboard.needs_you,
        ledger_rows: ledger.rows.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use org_core::{Actor, AgentRole, TaskStatus};
    use org_store::agents::NewAgent;
    use org_store::orgs::NewOrg;
    use org_store::tasks::NewTask;

    fn board() -> Actor {
        Actor::Board("board".into())
    }

    #[test]
    fn the_snapshot_reads_the_roster_work_inbox_and_ledger() {
        let store = OrgStore::open_in_memory().unwrap();
        let org = store
            .create_org(
                &board(),
                NewOrg {
                    name: "Acme".into(),
                    description: Some("Sells rockets".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .hire_agent(
                &board(),
                NewAgent {
                    org_id: org.id.clone(),
                    name: "Ada".into(),
                    role: AgentRole::Engineer,
                    title: None,
                    icon: None,
                    reports_to: None,
                    capabilities: None,
                    provider: "claude".into(),
                    account_id: None,
                    model: None,
                    effort: None,
                    instructions: String::new(),
                    autonomy: None,
                    built_in: false,
                },
            )
            .unwrap();
        let task = store
            .create_task(
                &board(),
                NewTask {
                    org_id: org.id.clone(),
                    title: "Fix the checkout".into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .task;
        store
            .transition_task(&board(), &task.id, TaskStatus::Todo, None)
            .unwrap();
        store
            .transition_task(&board(), &task.id, TaskStatus::InProgress, None)
            .unwrap();

        let ctx = context(&store, &org.id).unwrap();
        assert_eq!(ctx.org_name, "Acme");
        assert_eq!((ctx.agents, ctx.tasks), (1, 1));
        assert!(ctx.markdown.contains("Live organization snapshot"));
        assert!(ctx.markdown.contains("- Ada ("));
        assert!(ctx.markdown.contains("Fix the checkout"));
        assert!(ctx.markdown.contains("Recent Ledger"));
        assert!(ctx.markdown.contains("task.created"));
        assert!(ctx.ledger_rows >= 1);
    }

    #[test]
    fn an_unknown_org_is_not_found() {
        let store = OrgStore::open_in_memory().unwrap();
        assert!(context(&store, "missing").is_err());
    }
}
