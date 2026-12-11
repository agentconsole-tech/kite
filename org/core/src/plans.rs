//! Goal → plan → approval, the Ask bar, the daily brief's timing and autonomy
//! suggestions: pure rules (plan/v2 02-ux "Inbox", §2.5, 01-product §1.4, 03-architecture
//! `planner`; `server/src/services/plan-review-context.ts`; feature
//! `questions-and-approvals/plan-review`).
//!
//! - A plan is validated here before it can reach the Inbox: named assignees,
//!   dependencies only on earlier items, a size limit. So no cycle can form.
//! - Each change makes a new revision. Approving names the revision that was read,
//!   so a plan that changed underneath the Board is never approved by accident.
//! - Only the Board can raise autonomy. A suggestion is earned from clean results
//!   since the last rejection, and a rejection starts the count over.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::error::{OrgError, Result};
use crate::model::{Agent, AgentRole, AgentStatus, Id, TaskPriority};
use crate::money::Money;

/// Most items one plan may hold.
pub const MAX_PLAN_ITEMS: usize = 40;
/// Local hour from which the morning brief goes out, unless the company chose another.
pub const BRIEF_HOUR: u32 = 8;

/// A company's morning brief settings (Company settings → Morning brief). On at
/// [`BRIEF_HOUR`] unless saved otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BriefSettings {
    /// Send the brief at all.
    pub enabled: bool,
    /// Local hour (0–23) from which it goes out, once a day.
    pub hour: u8,
}

impl Default for BriefSettings {
    fn default() -> Self {
        Self { enabled: true, hour: BRIEF_HOUR as u8 }
    }
}

impl BriefSettings {
    /// Refuse an hour outside 0–23.
    pub fn validate(&self) -> Result<()> {
        if self.hour > 23 {
            return Err(OrgError::invalid("Pick an hour from 0 to 23"));
        }
        Ok(())
    }
}

/// The brief's notification line, decisions first because they wait on the Board:
/// "3 decisions · $4.10 spent · 2 tasks done". Parts that are zero are left out
/// (spend under a cent too); `None` when there is nothing to say.
pub fn brief_line(decisions: i64, spend: Money, done: i64, in_review: i64, failed_runs: i64) -> Option<String> {
    let plural = |n: i64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = Vec::new();
    if decisions > 0 {
        parts.push(plural(decisions, "decision", "decisions"));
    }
    if spend.cents_rounded() > 0 {
        parts.push(format!("{spend} spent"));
    }
    if done > 0 {
        parts.push(format!("{} done", plural(done, "task", "tasks")));
    }
    if in_review > 0 {
        parts.push(format!("{} to review", plural(in_review, "result", "results")));
    }
    if failed_runs > 0 {
        parts.push(format!("{} failed", plural(failed_runs, "run", "runs")));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// One task a plan proposes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub assignee_agent_id: Id,
    #[serde(default)]
    pub priority: Option<TaskPriority>,
    /// The planner's cost estimate, if it gave one.
    #[serde(default)]
    pub estimate: Option<Money>,
    /// Indexes of earlier items this one waits for.
    #[serde(default)]
    pub depends_on: Vec<usize>,
}

/// A plan as stored in its approval's payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub goal_id: Id,
    /// Shown as the plan's title in the Inbox.
    pub goal_title: String,
    pub summary: String,
    /// Starts at 1; every submit or edit adds one.
    pub revision: i64,
    pub items: Vec<PlanItem>,
    /// The sprint these tasks are committed to, when the plan came from
    /// "Plan this sprint". Approval creates them in it.
    #[serde(default)]
    pub sprint_id: Option<Id>,
    /// The sprint's name at submission, so the Inbox can say where the work goes.
    #[serde(default)]
    pub sprint_name: Option<String>,
    /// What this plan would add to the Map, when it came from Build this. Shown
    /// to the Board as a preview; the Map itself only changes when the code does.
    #[serde(default)]
    pub map_changes: Option<MapChange>,
}

/// A new part someone proposes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhostNode {
    pub label: String,
    /// `service`, `store` or `vendor`.
    pub kind: String,
}

/// A connection someone proposes, by label: an existing part or a new one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhostEdge {
    pub from: String,
    pub to: String,
}

/// What Build this proposes for the Map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MapChange {
    pub add_nodes: Vec<GhostNode>,
    pub add_edges: Vec<GhostEdge>,
}

impl MapChange {
    /// Check a proposal against the parts that exist: something to build, sensible
    /// names, and connections whose ends are real or proposed here.
    pub fn validate(&self, existing: &[String]) -> Result<()> {
        if self.add_nodes.is_empty() && self.add_edges.is_empty() {
            return Err(OrgError::invalid("Add a part or a connection first"));
        }
        if self.add_nodes.len() + self.add_edges.len() > 20 {
            return Err(OrgError::invalid(
                "That's a lot for one proposal. Split it up.",
            ));
        }
        let known = |l: &str| {
            existing
                .iter()
                .chain(self.add_nodes.iter().map(|n| &n.label))
                .any(|e| e.eq_ignore_ascii_case(l))
        };
        for n in &self.add_nodes {
            if n.label.trim().is_empty() {
                return Err(OrgError::invalid("A new part needs a name"));
            }
            if !matches!(n.kind.as_str(), "service" | "store" | "vendor") {
                return Err(OrgError::invalid(
                    "A part is a service, a data store or a vendor",
                ));
            }
            if existing.iter().any(|e| e.eq_ignore_ascii_case(&n.label)) {
                return Err(OrgError::invalid(format!(
                    "{} is already on the Map",
                    n.label
                )));
            }
        }
        for e in &self.add_edges {
            if e.from.eq_ignore_ascii_case(&e.to) {
                return Err(OrgError::invalid("A part can't connect to itself"));
            }
            for end in [&e.from, &e.to] {
                if !known(end) {
                    return Err(OrgError::invalid(format!(
                        "{end} isn't on the Map or in this proposal"
                    )));
                }
            }
        }
        Ok(())
    }

    /// What's proposed, in words, for the goal the planner reads.
    pub fn describe(&self) -> String {
        let mut lines: Vec<String> = self
            .add_nodes
            .iter()
            .map(|n| format!("- Add {} (a {}).", n.label, n.kind))
            .collect();
        lines.extend(
            self.add_edges
                .iter()
                .map(|e| format!("- Connect {} to {}.", e.from, e.to)),
        );
        lines.join("\n")
    }
}

impl Plan {
    /// Sum of the items' estimates.
    pub fn total_estimate(&self) -> Money {
        Money(
            self.items
                .iter()
                .filter_map(|i| i.estimate)
                .map(|m| m.0)
                .sum(),
        )
    }
}

/// Check a plan's items: at least one, within the limit, titled, assigned to someone
/// who can work, and depending only on earlier items. `Err` says what to fix.
pub fn validate_items(items: &[PlanItem], assignable: &[Id]) -> Result<()> {
    if items.is_empty() {
        return Err(OrgError::invalid("A plan needs at least one task"));
    }
    if items.len() > MAX_PLAN_ITEMS {
        return Err(OrgError::invalid(format!(
            "A plan can hold {MAX_PLAN_ITEMS} tasks at most. Split the goal."
        )));
    }
    for (i, item) in items.iter().enumerate() {
        let n = i + 1;
        if item.title.trim().is_empty() {
            return Err(OrgError::invalid(format!("Task {n} needs a title")));
        }
        if !assignable.contains(&item.assignee_agent_id) {
            return Err(OrgError::invalid(format!(
                "Task {n} is assigned to someone who can't take work"
            )));
        }
        if item.estimate.is_some_and(|m| m.0 < 0) {
            return Err(OrgError::invalid(format!(
                "Task {n} has a negative estimate"
            )));
        }
        if let Some(d) = item.depends_on.iter().find(|d| **d >= i) {
            return Err(OrgError::invalid(format!(
                "Task {n} can only wait for earlier tasks, not task {}",
                d.wrapping_add(1)
            )));
        }
    }
    Ok(())
}

/// The planning task's request to the lead agent.
pub fn planner_request(
    goal_title: &str,
    goal_description: Option<&str>,
    chain: &[String],
) -> String {
    let mut out =
        format!("Turn this goal into a plan for the Board to approve.\n\nGoal: {goal_title}");
    if let Some(d) = goal_description.map(str::trim).filter(|d| !d.is_empty()) {
        out.push_str(&format!("\n\n{d}"));
    }
    if !chain.is_empty() {
        out.push_str(&format!("\n\nThis serves: {}", chain.join(" → ")));
    }
    out.push_str(
        "\n\nRead what you need, and use team_list to see who can do what. Don't change anything and don't start the work. \
Then call plan_submit once with a short summary and the tasks in order: a clear title, what done looks like, who does it, a cost estimate in USD, and which earlier tasks it waits for. \
Nothing starts until the Board approves. If the Board asks for changes, call plan_submit again.",
    );
    out
}

/// Who leads when the Board doesn't name anyone: a CEO, else someone reporting to
/// the Board, else anyone. Never someone terminated or not yet hired.
pub fn lead_agent(agents: &[Agent]) -> Option<&Agent> {
    let able: Vec<&Agent> = agents
        .iter()
        .filter(|a| {
            !matches!(
                a.status,
                AgentStatus::Terminated | AgentStatus::PendingApproval
            )
        })
        .collect();
    able.iter()
        .find(|a| a.role == AgentRole::Ceo)
        .or_else(|| able.iter().find(|a| a.reports_to.is_none()))
        .or_else(|| able.first())
        .copied()
}

/// What a line in the Ask bar means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskIntent {
    /// `@Name text`: talk to this agent.
    Chat { agent_id: Id, text: String },
    /// `→ Name text` or `-> Name text`: create a task for this agent.
    Task { agent_id: Id, text: String },
    /// Anything else goes to the lead.
    AskLead { text: String },
}

/// The agent whose name starts `rest`, longest name first so "Ada Lovelace" beats
/// "Ada", ending at a word boundary. Returns it with the remaining text.
fn take_name<'a>(rest: &'a str, agents: &[(Id, String)]) -> Option<(Id, &'a str)> {
    let mut sorted: Vec<&(Id, String)> = agents.iter().collect();
    sorted.sort_by_key(|(_, n)| std::cmp::Reverse(n.chars().count()));
    for (id, name) in sorted {
        let Some(head) = rest.get(..name.len()) else {
            continue;
        };
        if head.eq_ignore_ascii_case(name) {
            let tail = &rest[name.len()..];
            if tail.chars().next().is_none_or(|c| !c.is_alphanumeric()) {
                return Some((id.clone(), tail.trim_start_matches([':', ',']).trim()));
            }
        }
    }
    None
}

/// Read one Ask bar line against the org's agents, `(id, name)`. `Err` says what's wrong.
pub fn parse_ask(input: &str, agents: &[(Id, String)]) -> Result<AskIntent> {
    let text = input.trim();
    if text.is_empty() {
        return Err(OrgError::invalid("Write something first"));
    }
    let (rest, is_task) = if let Some(r) = text.strip_prefix('@') {
        (r, false)
    } else if let Some(r) = text.strip_prefix('→').or_else(|| text.strip_prefix("->")) {
        (r.trim_start(), true)
    } else {
        return Ok(AskIntent::AskLead {
            text: text.to_string(),
        });
    };
    let Some((agent_id, body)) = take_name(rest, agents) else {
        let who = rest.split_whitespace().next().unwrap_or("");
        return Err(OrgError::invalid(format!("No agent is called {who}")));
    };
    if body.is_empty() {
        return Err(OrgError::invalid(if is_task {
            "Say what the task is"
        } else {
            "Say what you want to ask"
        }));
    }
    let text = body.to_string();
    Ok(if is_task {
        AskIntent::Task { agent_id, text }
    } else {
        AskIntent::Chat { agent_id, text }
    })
}

/// Is the morning brief due? Once per local day, from the company's hour
/// (`settings.hour`), and never while it's off.
pub fn brief_due(settings: &BriefSettings, last_sent: Option<NaiveDate>, today: NaiveDate, hour: u32) -> bool {
    settings.enabled && hour >= settings.hour as u32 && last_sent.is_none_or(|d| d < today)
}

/// A level's name (01-product §1.4).
pub fn autonomy_name(level: u8) -> &'static str {
    match level {
        0 => "Shadow",
        1 => "Supervised",
        2 => "Trusted",
        _ => "Autonomous",
    }
}

/// Clean results needed to suggest leaving a level. `None` at the top.
pub fn clean_results_needed(level: u8) -> Option<i64> {
    match level {
        0 => Some(5),
        1 => Some(24),
        2 => Some(50),
        _ => None,
    }
}

/// The level to suggest after `clean` accepted results since the last rejection.
pub fn suggested_level(level: u8, clean: i64) -> Option<u8> {
    clean_results_needed(level)
        .filter(|need| clean >= *need)
        .map(|_| level + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposals_are_checked_against_the_map() {
        let parts = vec!["api".to_string(), "Postgres".to_string()];
        let node = |l: &str, k: &str| GhostNode {
            label: l.into(),
            kind: k.into(),
        };
        let edge = |a: &str, b: &str| GhostEdge {
            from: a.into(),
            to: b.into(),
        };
        let ok = MapChange {
            add_nodes: vec![node("Stripe", "vendor")],
            add_edges: vec![edge("API", "stripe")],
        };
        assert!(ok.validate(&parts).is_ok(), "names match in any case");
        assert_eq!(
            ok.describe(),
            "- Add Stripe (a vendor).\n- Connect API to stripe."
        );
        assert!(MapChange::default().validate(&parts).is_err());
        assert!(MapChange {
            add_nodes: vec![node(" ", "vendor")],
            ..Default::default()
        }
        .validate(&parts)
        .is_err());
        assert!(MapChange {
            add_nodes: vec![node("X", "robot")],
            ..Default::default()
        }
        .validate(&parts)
        .is_err());
        assert!(
            MapChange {
                add_nodes: vec![node("postgres", "store")],
                ..Default::default()
            }
            .validate(&parts)
            .is_err(),
            "already there"
        );
        assert!(MapChange {
            add_edges: vec![edge("api", "api")],
            ..Default::default()
        }
        .validate(&parts)
        .is_err());
        assert!(MapChange {
            add_edges: vec![edge("api", "ghost")],
            ..Default::default()
        }
        .validate(&parts)
        .unwrap_err()
        .to_string()
        .contains("ghost"));
        assert!(
            MapChange {
                add_edges: vec![edge("api", "Postgres")],
                ..Default::default()
            }
            .validate(&parts)
            .is_ok(),
            "just a connection"
        );
    }

    fn item(title: &str, who: &str, deps: Vec<usize>) -> PlanItem {
        PlanItem {
            title: title.into(),
            description: None,
            assignee_agent_id: who.into(),
            priority: None,
            estimate: Some(Money::from_dollars(2)),
            depends_on: deps,
        }
    }

    #[test]
    fn plans_are_checked_before_the_inbox() {
        let team = vec!["a".to_string()];
        assert!(validate_items(
            &[item("One", "a", vec![]), item("Two", "a", vec![0])],
            &team
        )
        .is_ok());
        assert!(validate_items(&[], &team).is_err());
        assert!(validate_items(&[item(" ", "a", vec![])], &team)
            .unwrap_err()
            .to_string()
            .contains("Task 1"));
        assert!(validate_items(&[item("One", "gone", vec![])], &team).is_err());
        assert!(
            validate_items(&[item("One", "a", vec![0])], &team).is_err(),
            "itself"
        );
        assert!(
            validate_items(
                &[item("One", "a", vec![1]), item("Two", "a", vec![0])],
                &team
            )
            .is_err(),
            "forward: a cycle would be possible"
        );
        let many: Vec<PlanItem> = (0..=MAX_PLAN_ITEMS)
            .map(|i| item(&format!("{i}"), "a", vec![]))
            .collect();
        assert!(validate_items(&many, &team).is_err());
    }

    fn agents() -> Vec<(Id, String)> {
        vec![
            ("1".into(), "Ada".into()),
            ("2".into(), "Ada Lovelace".into()),
            ("3".into(), "Bob".into()),
        ]
    }

    #[test]
    fn the_ask_bar_reads_who_and_what() {
        let a = agents();
        assert_eq!(
            parse_ask("what shipped this week?", &a).unwrap(),
            AskIntent::AskLead {
                text: "what shipped this week?".into()
            }
        );
        assert_eq!(
            parse_ask("@Bob: look at this", &a).unwrap(),
            AskIntent::Chat {
                agent_id: "3".into(),
                text: "look at this".into()
            }
        );
        assert_eq!(
            parse_ask("@ada lovelace hi", &a).unwrap(),
            AskIntent::Chat {
                agent_id: "2".into(),
                text: "hi".into()
            },
            "longest name wins"
        );
        assert_eq!(
            parse_ask("@Ada hi", &a).unwrap(),
            AskIntent::Chat {
                agent_id: "1".into(),
                text: "hi".into()
            }
        );
        assert_eq!(
            parse_ask("→ Bob fix login", &a).unwrap(),
            AskIntent::Task {
                agent_id: "3".into(),
                text: "fix login".into()
            }
        );
        assert_eq!(
            parse_ask("-> Bob fix login", &a).unwrap(),
            AskIntent::Task {
                agent_id: "3".into(),
                text: "fix login".into()
            }
        );
        assert!(
            parse_ask("@Bobby hi", &a)
                .unwrap_err()
                .to_string()
                .contains("Bobby"),
            "a word boundary is required"
        );
        assert!(parse_ask("@Bob", &a).is_err());
        assert!(parse_ask("  ", &a).is_err());
        assert!(
            parse_ask("@日本 hi", &a).is_err(),
            "non-ASCII input can't split a character"
        );
    }

    #[test]
    fn the_brief_goes_once_each_morning() {
        let d = |n| NaiveDate::from_ymd_opt(2026, 10, n).unwrap();
        let on = BriefSettings::default();
        assert!(brief_due(&on, None, d(31), 8));
        assert!(!brief_due(&on, None, d(31), 7), "too early");
        assert!(brief_due(&on, Some(d(30)), d(31), 23), "late start still sends");
        assert!(!brief_due(&on, Some(d(31)), d(31), 9), "once a day");
        let off = BriefSettings { enabled: false, ..on };
        assert!(!brief_due(&off, None, d(31), 12), "off sends nothing");
        let early = BriefSettings { hour: 6, ..on };
        assert!(brief_due(&early, None, d(31), 6), "the company's own hour");
        assert!(BriefSettings { hour: 24, ..on }.validate().is_err());
    }

    #[test]
    fn the_brief_line_leads_with_decisions() {
        assert_eq!(
            brief_line(3, Money::from_cents(410), 2, 0, 0).as_deref(),
            Some("3 decisions · $4.10 spent · 2 tasks done")
        );
        assert_eq!(brief_line(1, Money(0), 0, 1, 1).as_deref(), Some("1 decision · 1 result to review · 1 run failed"));
        assert_eq!(brief_line(0, Money(4_000), 0, 0, 0), None, "under a cent is nothing to say");
    }

    #[test]
    fn suggestions_are_earned() {
        assert_eq!(suggested_level(0, 4), None);
        assert_eq!(suggested_level(0, 5), Some(1));
        assert_eq!(suggested_level(1, 23), None);
        assert_eq!(suggested_level(1, 24), Some(2));
        assert_eq!(suggested_level(2, 50), Some(3));
        assert_eq!(suggested_level(3, 1000), None);
    }
}
