//! Intake and routing: work the Board drops in the queue with no owner, and
//! the lead agent that picks it up.
//!
//! The Board only creates a task. A task with no assignee is **queued**; the
//! orchestrator claims it for the company's router (the CEO when there is one)
//! and starts one *triage* run. That run is not delivery work: it reads the
//! request, chooses the owner — or splits it into subtasks — writes the
//! reasoning on the task, and hands it over. The task then belongs to whoever
//! it was routed to and runs like any other task.
//!
//! The rules here are pure: who may route, which notes are acceptable, and the
//! prompt the router starts with. Reads and writes live in `org-store`; the
//! loop lives in `org-engine::Engine::route_intake`.

use crate::model::{Agent, AgentRole, AgentStatus, Id, TaskStatus};

/// The router's running notes are injected into every one of its prompts, so
/// they stay short. Writes over this are refused, not silently cut: an agent
/// that lost the end of its notes would never know.
pub const MAX_NOTE_CHARS: usize = 8_000;

/// Team records in the router's prompt: enough to choose an owner, not a dump.
pub const MAX_TEAM_LINES: usize = 24;

/// Statuses that can still be picked up by the queue.
pub fn is_queued_status(status: TaskStatus) -> bool {
    matches!(status, TaskStatus::Backlog | TaskStatus::Todo)
}

/// The agents that may take triage work at all.
fn able(agent: &Agent) -> bool {
    !matches!(
        agent.status,
        AgentStatus::Terminated | AgentStatus::PendingApproval | AgentStatus::Error | AgentStatus::Paused
    )
}

/// Who triages queued work: a CEO, else the top of the tree (reports to the
/// Board), else the first able agent. Never someone paused, erroring,
/// terminated or not yet hired.
///
/// The engine only *claims* queued work for a router that is `idle`, because a
/// run can't start otherwise; the queue simply waits for the next pass.
pub fn pick_router(agents: &[Agent]) -> Option<&Agent> {
    let able: Vec<&Agent> = agents.iter().filter(|a| able(a)).collect();
    able.iter()
        .find(|a| a.role == AgentRole::Ceo)
        .or_else(|| able.iter().find(|a| a.reports_to.is_none()))
        .or_else(|| able.first())
        .copied()
}

/// [`pick_router`] among agents that can start a run now. A busy CEO lets the
/// idle CTO route rather than stalling the queue behind one person; if no
/// leader is free, the queue waits instead of handing company work to a junior.
pub fn pick_idle_router(agents: &[Agent]) -> Option<&Agent> {
    let idle: Vec<&Agent> = agents.iter().filter(|a| can_route(a)).collect();
    idle.iter()
        .find(|a| a.role == AgentRole::Ceo)
        .or_else(|| idle.iter().find(|a| a.reports_to.is_none()))
        .copied()
}

/// Can `agent` route work right now? Idle and not already erroring.
pub fn can_route(agent: &Agent) -> bool {
    agent.status == AgentStatus::Idle
}

/// Clean a notes write. Empty clears the note. Over the cap is an error, never
/// a silent truncation.
pub fn clean_note(body: &str) -> crate::Result<String> {
    let body = body.trim();
    if body.chars().count() > MAX_NOTE_CHARS {
        return Err(crate::OrgError::invalid(format!(
            "Notes are limited to {MAX_NOTE_CHARS} characters; keep the durable facts and drop the rest"
        )));
    }
    Ok(body.to_string())
}

/// True when `agent` holds `task` only because it is triaging it.
pub fn is_router(task_assignee: Option<&str>, router: Option<&str>) -> bool {
    matches!((task_assignee, router), (Some(a), Some(r)) if a == r)
}

/// The block that turns an ordinary run into a triage run. Kept in core so the
/// wording is testable and the engine only supplies the team's record.
pub fn triage_block(task_identifier: &str, router: &str, team: &str, notes: Option<&str>) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "## You are routing {task_identifier}\n\
         This task arrived in the queue with no owner. {router}, you are the router: \
         decide who does it, then hand it over. This run is triage, not delivery \
         unless the work is small enough to finish now.\n\n\
         Do this:\n\
         1. Read the task and its discussion. If the request is missing something you \
         cannot infer, ask the Board (`ask_board` or `ask_questions`) and end your turn; \
         the task keeps its place in the queue.\n\
         2. Pick the owner from the team record below. Respect reporting lines when you \
         can: a manager routes to a direct report.\n\
         3. If one person owns it, call `task_assign` with their name and a short note \
         saying why. It becomes theirs immediately and starts on the next pass. Do not \
         also do the work.\n\
         4. If it needs several people, call `task_create` once per part (each becomes a \
         subtask of this task, assigned), then `task_assign` this task to whoever owns \
         the whole — usually the manager of the parts. Keep each part small and concrete.\n\
         5. If it is small, clearly yours, and finishing now is cheaper than handing it \
         over, do it and end with a normal summary. Do not route work back to yourself.\n\
         6. Never leave it queued and never invent work. A decision with no owner is a bug.\n\n\
         Write the reasoning as the note on `task_assign`: what the request really is, \
         why this owner, and anything they must know that is not obvious from the task.\n"
    ));
    out.push_str("\n### Team record\n");
    out.push_str(team.trim());
    out.push('\n');
    if let Some(n) = notes.filter(|n| !n.trim().is_empty()) {
        out.push_str("\n### Your running notes\n");
        out.push_str(n.trim());
        out.push('\n');
    }
    out
}

/// The agent notes section for a normal run: durable context the agent wrote
/// for itself on earlier tasks.
pub fn notes_block(notes: &str) -> String {
    format!(
        "\n\n## Your running notes\n{}\n\nKeep these current with `note_write` when you learn \
         something that should outlive this task (decisions, owners, gotchas, where things live).\n",
        notes.trim()
    )
}

/// One line per teammate, bounded so a large company still fits a prompt.
pub struct TeamLine<'a> {
    pub name: &'a str,
    pub role: &'a str,
    pub status: &'a str,
    pub open: i64,
    pub done: i64,
    pub spend_usd: f64,
    pub held_up: i64,
    pub up: i64,
    pub down: i64,
    pub reports_to: Option<&'a str>,
}

impl TeamLine<'_> {
    /// One prompt line: identity, load, evidence and reporting line.
    pub fn render(&self) -> String {
        let mut out = format!(
            "- **{}** — {} · {} · open {} · done {} · ${:.2} spent",
            self.name, self.role, self.status, self.open, self.done, self.spend_usd
        );
        if self.held_up > 0 {
            out.push_str(&format!(" · {} stuck/blocked", self.held_up));
        }
        if self.up + self.down > 0 {
            out.push_str(&format!(" · feedback {}/{}", self.up, self.down));
        }
        if let Some(m) = self.reports_to {
            out.push_str(&format!(" · reports to {m}"));
        }
        out
    }
}

/// Render the team record, newest signal first: the most finished work, then
/// name, so a router sees its proven people first instead of a roster in hire
/// order. Bounded by [`MAX_TEAM_LINES`].
pub fn team_record(mut lines: Vec<TeamLine<'_>>) -> String {
    lines.sort_by(|a, b| b.done.cmp(&a.done).then_with(|| a.name.cmp(b.name)));
    lines.truncate(MAX_TEAM_LINES);
    lines.iter().map(TeamLine::render).collect::<Vec<_>>().join("\n")
}

/// Whether `id` is a real, live agent of the company.
pub fn routable(agents: &[Agent], id: &Id) -> bool {
    agents.iter().any(|a| &a.id == id && able(a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Agent;

    fn agent(name: &str, role: AgentRole, status: AgentStatus, reports_to: Option<&str>) -> Agent {
        Agent {
            id: name.to_lowercase(),
            org_id: "o".into(),
            name: name.into(),
            role,
            title: None,
            icon: None,
            status,
            reports_to: reports_to.map(Into::into),
            capabilities: None,
            provider: "claude".into(),
            account_id: None,
            model: None,
            effort: None,
            instructions: String::new(),
            autonomy: 1,
            built_in: false,
            pause_reason: None,
            paused_at: None,
            error_reason: None,
            last_run_at: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn router_prefers_ceo_then_the_top_of_the_tree() {
        let agents = vec![
            agent("Dev", AgentRole::Engineer, AgentStatus::Idle, Some("ceo")),
            agent("CTO", AgentRole::Cto, AgentStatus::Idle, Some("ceo")),
            agent("CEO", AgentRole::Ceo, AgentStatus::Idle, None),
        ];
        assert_eq!(pick_router(&agents).unwrap().name, "CEO");
        let no_ceo = vec![
            agent("Dev", AgentRole::Engineer, AgentStatus::Idle, Some("cto")),
            agent("CTO", AgentRole::Cto, AgentStatus::Idle, None),
        ];
        assert_eq!(pick_router(&no_ceo).unwrap().name, "CTO");
    }

    #[test]
    fn paused_and_terminated_agents_never_route() {
        let agents = vec![
            agent("CEO", AgentRole::Ceo, AgentStatus::Paused, None),
            agent("Dev", AgentRole::Engineer, AgentStatus::Terminated, None),
        ];
        assert!(pick_router(&agents).is_none());
    }

    #[test]
    fn a_busy_ceo_lets_the_idle_cto_route_but_never_a_junior() {
        let agents = vec![
            agent("CEO", AgentRole::Ceo, AgentStatus::Running, None),
            agent("CTO", AgentRole::Cto, AgentStatus::Idle, None),
            agent("Dev", AgentRole::Engineer, AgentStatus::Idle, Some("cto")),
        ];
        assert_eq!(pick_idle_router(&agents).unwrap().name, "CTO");
        let no_leader = vec![
            agent("CEO", AgentRole::Ceo, AgentStatus::Running, None),
            agent("Dev", AgentRole::Engineer, AgentStatus::Idle, Some("ceo")),
        ];
        assert!(pick_idle_router(&no_leader).is_none());
    }

    #[test]
    fn notes_are_capped_with_an_error_not_a_cut() {
        assert_eq!(clean_note("  hi  ").unwrap(), "hi");
        let long = "x".repeat(MAX_NOTE_CHARS + 1);
        assert!(clean_note(&long).is_err());
        assert!(clean_note(&"x".repeat(MAX_NOTE_CHARS)).is_ok());
    }

    #[test]
    fn team_record_puts_proven_people_first_and_is_bounded() {
        let mut lines = vec![
            TeamLine { name: "New", role: "engineer", status: "idle", open: 0, done: 0, spend_usd: 0.0, held_up: 0, up: 0, down: 0, reports_to: None },
            TeamLine { name: "Proven", role: "engineer", status: "idle", open: 1, done: 9, spend_usd: 1.0, held_up: 0, up: 3, down: 0, reports_to: Some("CEO") },
        ];
        for i in 0..MAX_TEAM_LINES + 5 {
            lines.push(TeamLine { name: Box::leak(format!("A{i}").into_boxed_str()), role: "qa", status: "idle", open: 0, done: 1, spend_usd: 0.0, held_up: 0, up: 0, down: 0, reports_to: None });
        }
        let out = team_record(lines);
        assert!(out.starts_with("- **Proven**"));
        assert_eq!(out.lines().count(), MAX_TEAM_LINES);
        assert!(out.contains("reports to CEO"));
    }

    #[test]
    fn the_triage_block_states_the_contract() {
        let out = triage_block("KIT-4", "Ada", "- **Bea** — engineer", Some("Bea owns billing."));
        assert!(out.contains("routing KIT-4"));
        assert!(out.contains("task_assign"));
        assert!(out.contains("Bea owns billing."));
        assert!(out.contains("Never leave it queued"));
    }
}
