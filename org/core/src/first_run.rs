//! The first run: pure rules (plan/v2 02-ux §2.4, 01-product §1.5;
//! `ui/src/components/OnboardingWizard.tsx`; features `onboarding/*`). Which step comes
//! next, who to propose hiring given what the scan found, what the first goal is, and
//! the **first win**: one safe task proposed right after the scan.
//!
//! The first win ("Audit this repo for 3 quick wins") is how a new company shows its
//! value before the founder leaves first run. It always runs in Shadow, whatever the
//! agent's own autonomy (`run_autonomy`): the agent reads and proposes, changes
//! nothing, starts no other work and acts in no app (`FIRST_WIN_REFUSED_TOOLS`).
//! Its result is an ordinary result to review, so it lands in the Board's Inbox.
//!
//! Kite differs from the plan in one way: agents' budgets default to a fixed amount
//! rather than one read from the account's plan, because nothing here knows what a
//! plan's limit is worth in dollars.

use serde::{Deserialize, Serialize};

use crate::model::{AgentRole, TaskOrigin};
use crate::money::Money;

/// A proposed agent's default monthly budget.
pub const DEFAULT_AGENT_BUDGET: Money = Money(25 * Money::MICROS_PER_DOLLAR);

/// The first win's task title.
pub const FIRST_WIN_TITLE: &str = "Audit this repo for 3 quick wins";

/// Most scan lines and findings the first win's request carries.
pub const FIRST_WIN_MAX_LINES: usize = 30;

/// Kite tools a first-win run may not call: it reads, comments and reports in its
/// final message, but starts, moves, hands off or asks about nothing, and acts in no app.
pub const FIRST_WIN_REFUSED_TOOLS: &[&str] = &[
    "task_set_status",
    "task_create",
    "task_assign",
    "ask_board",
    "ask_questions",
    "request_confirmation",
    "request_connection",
    "request_secret",
    "plan_submit",
    "case_handoff",
    "app_run",
    "email_send",
];

/// The autonomy a run works at: a first win is always Shadow (0), every other task
/// uses the agent's own level.
pub fn run_autonomy(origin: TaskOrigin, agent_autonomy: u8) -> u8 {
    if origin == TaskOrigin::FirstWin {
        0
    } else {
        agent_autonomy
    }
}

/// What the first win's agent is asked: read `repo_name`, find exactly three quick wins
/// and report them in its final message. `scan` (Map lines) and `findings` (Guard
/// findings) are head starts, cut to [`FIRST_WIN_MAX_LINES`] each.
pub fn first_win_request(repo_name: &str, scan: &[String], findings: &[String]) -> String {
    let mut out = format!(
        "This is the company's first task, and the founder is waiting for it. Read the `{repo_name}` \
repository and find **3 quick wins**: small, concrete changes that would clearly help (a bug, a \
security or reliability risk, a missing check, slow or confusing code, a gap in tests or docs).\n\n\
You are in Shadow mode: read only. Don't edit files, run commands that change anything, start or \
assign tasks, or ask the Board questions. Put everything in your final message.\n\n\
For each win give:\n\
1. A short title.\n\
2. Where: `file:line` (or the folder).\n\
3. Why it matters, in one or two sentences.\n\
4. The fix, in one or two sentences, and its size (minutes, an hour, a day).\n\n\
Start your final message with one sentence the founder can read at a glance. Prefer wins you \
checked in the code over guesses, and keep the whole answer under 300 words."
    );
    let cut = |lines: &[String]| lines.iter().take(FIRST_WIN_MAX_LINES).cloned().collect::<Vec<_>>().join("\n");
    if !scan.is_empty() {
        out.push_str(&format!("\n\nWhat Kite's scan found (a head start, not the whole picture):\n{}", cut(scan)));
    }
    if !findings.is_empty() {
        out.push_str(&format!("\n\nOpen Guard findings you may confirm or rule out:\n{}", cut(findings)));
    }
    out
}

str_enum! {
    /// Where the first win stands, for the first run's card.
    FirstWinPhase {
        /// Nothing to run yet: no repository or no team (the view says why).
        Unavailable => "unavailable",
        /// Ready to start with one click.
        Proposed => "proposed",
        /// Started; the agent is reading (or about to).
        Running => "running",
        /// The result is in the Inbox.
        Ready => "ready",
        /// It stopped without a result; it can be started again.
        Failed => "failed",
    }
}

str_enum! {
    /// Where the first run is.
    FirstRunStep {
        Welcome => "welcome",
        Repo => "repo",
        Scan => "scan",
        Staff => "staff",
        Goal => "goal",
        Done => "done",
    }
}

impl FirstRunStep {
    /// The step after this one. With no repo there's nothing to scan.
    pub fn next(self, has_repo: bool) -> Self {
        use FirstRunStep::*;
        match self {
            Welcome => Repo,
            Repo if has_repo => Scan,
            Repo | Scan => Staff,
            Staff => Goal,
            Goal | Done => Done,
        }
    }

    /// The step before this one.
    pub fn back(self, has_repo: bool) -> Self {
        use FirstRunStep::*;
        match self {
            Welcome | Repo => Welcome,
            Scan => Repo,
            Staff if has_repo => Scan,
            Staff => Repo,
            Goal => Staff,
            Done => Goal,
        }
    }
}

/// What a scanned part means for staffing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartInfo {
    pub id: String,
    /// `service`, `store` or `vendor`.
    pub kind: String,
}

/// An agent the first run proposes, editable before hiring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarterAgent {
    pub name: String,
    pub role: AgentRole,
    pub title: String,
    pub instructions: String,
    /// Map node ids it would own.
    #[serde(default)]
    pub owns: Vec<String>,
    /// The lead reports to the Board, and everyone else to the lead.
    #[serde(default)]
    pub lead: bool,
    /// The employee this one reports to, by name. `None` or the lead = the Board.
    /// First-run proposals leave it empty; company design fills it.
    #[serde(default)]
    pub manager: Option<String>,
    /// Started when the first goal starts. The others wait until the Board resumes them.
    #[serde(default)]
    pub start_first: bool,
    pub monthly_budget: Money,
    /// The harness this agent runs on (`claude`, `codex`, `opencode`).
    #[serde(default)]
    pub provider: String,
    /// A model id, or the harness default.
    #[serde(default)]
    pub model: Option<String>,
    /// The local account (login folder) to run as.
    #[serde(default)]
    pub account_id: Option<String>,
    /// The execution environment, or `None` for this Mac.
    #[serde(default)]
    pub environment_id: Option<String>,
}

fn owned(parts: &[PartInfo], kind: &str) -> Vec<String> {
    parts
        .iter()
        .filter(|p| p.kind == kind)
        .map(|p| p.id.clone())
        .collect()
}

/// The starter org for what the scan found. A Chief of Staff and an Engineer always;
/// Security when there's a repo to check; Integrations when there are vendors to look after.
pub fn propose_staff(has_repo: bool, parts: &[PartInfo]) -> Vec<StarterAgent> {
    let agent =
        |name: &str, role, title: &str, instructions: &str, owns, lead, start_first| StarterAgent {
            name: name.into(),
            role,
            title: title.into(),
            instructions: instructions.into(),
            owns,
            lead,
            manager: None,
            start_first,
            monthly_budget: DEFAULT_AGENT_BUDGET,
            provider: "claude".into(),
            model: None,
            account_id: None,
            environment_id: None,
        };
    let mut out = vec![
        agent("Chief of Staff", AgentRole::Ceo, "Chief of Staff", "You lead the team for the Board: turn goals into plans, delegate to your reports and keep the Board informed. Don't do the specialist work yourself.", Vec::new(), true, true),
        agent("Engineer", AgentRole::Engineer, "Engineer", "You build and fix services, routes and frontend. Keep changes small, and say how you checked them.", owned(parts, "service"), false, false),
    ];
    if has_repo {
        out.push(agent("Security", AgentRole::Security, "Security", "You look after auth, secrets and data stores, and fix what Guard finds. A leaked key needs replacing at the provider, so tell the Board: you can't do that part.", owned(parts, "store"), false, true));
    }
    if parts.iter().any(|p| p.kind == "vendor") {
        out.push(agent(
            "Integrations",
            AgentRole::General,
            "Integrations",
            "You look after vendor connections and their contracts with our code.",
            owned(parts, "vendor"),
            false,
            false,
        ));
    }
    out
}

/// The first goal from what Guard found, or `None` to let the Board write one.
pub fn suggested_goal(red: i64, amber: i64) -> Option<String> {
    let plural = |n: i64, what: &str| {
        if n == 1 {
            format!("1 {what}")
        } else {
            format!("{n} {what}s")
        }
    };
    match (red, amber) {
        (0, 0) => None,
        (0, a) => Some(format!("Review {}", plural(a, "security finding"))),
        (r, _) => Some(format!("Fix {}", plural(r, "security finding"))),
    }
}

#[cfg(test)]
mod first_win_tests {
    use super::*;

    #[test]
    fn a_first_win_always_runs_in_shadow() {
        assert_eq!(run_autonomy(TaskOrigin::FirstWin, 3), 0);
        assert_eq!(run_autonomy(TaskOrigin::Manual, 2), 2);
    }

    #[test]
    fn the_request_is_read_only_and_bounded() {
        let scan: Vec<String> = (0..50).map(|i| format!("- part {i}")).collect();
        let r = first_win_request("shop", &scan, &["- Secret in config.ts".into()]);
        assert!(r.contains("`shop`") && r.contains("3 quick wins") && r.contains("Shadow mode"));
        assert!(r.contains("- part 29") && !r.contains("- part 30"));
        assert!(r.contains("Secret in config.ts"));
        assert!(!first_win_request("shop", &[], &[]).contains("head start"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FirstRunStep::*;

    fn part(id: &str, kind: &str) -> PartInfo {
        PartInfo {
            id: id.into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn steps_skip_the_scan_without_a_repo() {
        assert_eq!(Repo.next(true), Scan);
        assert_eq!(Repo.next(false), Staff);
        assert_eq!(Staff.back(true), Scan);
        assert_eq!(Staff.back(false), Repo);
        let mut s = Welcome;
        let mut seen = vec![s];
        while s != Done {
            s = s.next(true);
            seen.push(s);
        }
        assert_eq!(seen, [Welcome, Repo, Scan, Staff, Goal, Done]);
        assert_eq!(Welcome.back(true), Welcome, "nowhere further back");
    }

    #[test]
    fn staff_follows_what_was_found() {
        let parts = [
            part("service:web", "service"),
            part("store:postgres", "store"),
            part("vendor:stripe", "vendor"),
        ];
        let team = propose_staff(true, &parts);
        assert_eq!(
            team.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["Chief of Staff", "Engineer", "Security", "Integrations"]
        );
        assert_eq!(team[1].owns, ["service:web"]);
        assert_eq!(team[2].owns, ["store:postgres"]);
        assert_eq!(team[3].owns, ["vendor:stripe"]);
        assert_eq!(team.iter().filter(|a| a.lead).count(), 1);
        assert_eq!(
            team.iter()
                .filter(|a| a.start_first)
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            ["Chief of Staff", "Security"],
            "the plan starts only these two"
        );

        assert_eq!(
            propose_staff(true, &parts[..1]).len(),
            3,
            "no vendors, no Integrations"
        );
        assert_eq!(
            propose_staff(false, &[])
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            ["Chief of Staff", "Engineer"],
            "no repo"
        );
    }

    #[test]
    fn the_first_goal_comes_from_the_worst_findings() {
        assert_eq!(suggested_goal(3, 2).unwrap(), "Fix 3 security findings");
        assert_eq!(suggested_goal(1, 0).unwrap(), "Fix 1 security finding");
        assert_eq!(suggested_goal(0, 2).unwrap(), "Review 2 security findings");
        assert_eq!(suggested_goal(0, 0), None);
    }
}
