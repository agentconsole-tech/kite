//! Team packages (`teams/discovery`, `preview`, `install`,
//! `configuration`; `packages/teams-catalog`, `cli/src/commands/client/teams.ts`).
//! Pure: Kite's built-in team catalog, each team a company package
//! (`crate::portability::Package`) plus catalog details, and the install
//! choices (which existing agent the team reports to, and each agent's
//! harness and model) applied to the package before the import plan is
//! made. Preview and install then go through the same plan as a company
//! import, so a team installs exactly what its preview showed.
//!
//! The teams here are written for Kite:
//! agents start paused, schedules off, and nothing is granted. A team's
//! "manager" is its root agent, the one that reports upward.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::portability::{
    Package, PkgAgent, PkgCompany, PkgFile, PkgProject, PkgRoutine, PkgSkill, PkgTrigger, FORMAT,
};
use crate::routines::{CatchUpPolicy, ConcurrencyPolicy};
use crate::skills::AgentSkillPolicy;
use crate::{AgentRole, OrgError, Result, TaskPriority};

/// One catalog entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamEntry {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    /// The team root's agent key.
    pub manager: String,
    /// What it installs.
    pub package: Package,
}

/// A catalog row for browsing, with the contents in words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamSummary {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    /// "Name (role)" per agent, the manager first.
    pub agents: Vec<String>,
    pub projects: Vec<String>,
    pub routines: Vec<String>,
    pub skills: Vec<String>,
}

/// One agent's setup choice at install.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentChoice {
    /// Harness id (e.g. `claude`); `None` keeps the team's.
    pub provider: Option<String>,
    /// `None` keeps the team's (usually the harness default).
    pub model: Option<String>,
}

/// Install choices.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TeamOptions {
    /// The existing agent the team's manager reports to; `None` = the Board.
    pub reports_to: Option<String>,
    /// Per agent key.
    pub agents: BTreeMap<String, AgentChoice>,
}

fn agent(
    key: &str,
    name: &str,
    role: AgentRole,
    title: &str,
    reports_to: Option<&str>,
    capabilities: &str,
    instructions: &str,
) -> PkgAgent {
    PkgAgent {
        key: key.into(),
        name: name.into(),
        role,
        title: Some(title.into()),
        icon: None,
        reports_to: reports_to.map(Into::into),
        capabilities: Some(capabilities.into()),
        provider: "claude".into(),
        model: None,
        effort: None,
        instructions: instructions.into(),
        autonomy: 1,
        skills: AgentSkillPolicy::default(),
        secrets: vec![],
        apps: vec![],
    }
}

fn project(key: &str, name: &str, description: &str, lead: &str) -> PkgProject {
    PkgProject {
        key: key.into(),
        name: name.into(),
        description: Some(description.into()),
        goal: None,
        lead: Some(lead.into()),
        instructions: None,
        target_date: None,
        had_repo: false,
        secrets: vec![],
    }
}

fn weekly(
    title: &str,
    description: &str,
    assignee: &str,
    project: Option<&str>,
    weekday: chrono::Weekday,
    hour: u32,
) -> PkgRoutine {
    PkgRoutine {
        title: title.into(),
        description: Some(description.into()),
        assignee: Some(assignee.into()),
        project: project.map(Into::into),
        goal: None,
        priority: TaskPriority::Medium,
        concurrency_policy: ConcurrencyPolicy::CoalesceIfActive,
        catch_up_policy: CatchUpPolicy::SkipMissed,
        variables: vec![],
        folder: None,
        triggers: vec![PkgTrigger {
            label: Some("Weekly".into()),
            recurrence: agent_core::Recurrence::Weekly {
                weekday,
                hour,
                minute: 0,
            },
        }],
    }
}

fn package(
    name: &str,
    agents: Vec<PkgAgent>,
    projects: Vec<PkgProject>,
    routines: Vec<PkgRoutine>,
    skills: Vec<PkgSkill>,
) -> Package {
    Package {
        format: FORMAT.into(),
        exported_at: None,
        company: PkgCompany {
            name: name.into(),
            ..Default::default()
        },
        agents,
        goals: vec![],
        projects,
        routines,
        skills,
    }
}

/// Kite's built-in teams, sorted by name.
pub fn catalog() -> Vec<TeamEntry> {
    use chrono::Weekday::{Fri, Mon, Thu};
    let mut out = vec![
        TeamEntry {
            slug: "product-engineering".into(),
            name: "Product Engineering".into(),
            description: "An engineering lead who plans and reviews, an engineer who builds, and QA who checks the result before you see it.".into(),
            category: "Software".into(),
            tags: vec!["engineering".into(), "review".into(), "qa".into()],
            manager: "agent-eng-lead".into(),
            package: package(
                "Product Engineering",
                vec![
                    agent("agent-eng-lead", "Eng Lead", AgentRole::Cto, "Engineering lead", None, "Breaks product asks into engineering tasks, reviews changes, owns code quality.", "You lead engineering. Turn requests into small, well-scoped tasks for the Engineer, review their changes against the task, and send work to QA before it reaches the Board. Keep the backlog honest: say what's blocked and why."),
                    agent("agent-engineer", "Engineer", AgentRole::Engineer, "Engineer", Some("agent-eng-lead"), "Implements engineering tasks with tests.", "You build. Work one task at a time in its worktree, add or update tests for what you change, and explain in your final message what changed and how you checked it. Ask the Eng Lead when scope is unclear."),
                    agent("agent-qa", "QA", AgentRole::Qa, "Quality", Some("agent-eng-lead"), "Verifies changes and records what was checked.", "You verify. For each change, list what you checked, how, and the result (pass or fail with steps to reproduce). Never fix code yourself: hand failures back with evidence."),
                ],
                vec![project("project-engineering", "Engineering", "The team's rolling backlog.", "agent-eng-lead")],
                vec![weekly("Weekly engineering sync", "Summarise what shipped, what's blocked and the next deliverable for each open task.", "agent-eng-lead", Some("project-engineering"), Mon, 9)],
                vec![],
            ),
        },
        TeamEntry {
            slug: "product-design".into(),
            name: "Product Design".into(),
            description: "A designer who turns requests into flows and specs, with a weekly design review.".into(),
            category: "Product".into(),
            tags: vec!["design".into(), "ux".into()],
            manager: "agent-designer".into(),
            package: package(
                "Product Design",
                vec![agent("agent-designer", "Designer", AgentRole::Designer, "Product designer", None, "Writes user flows, screen specs and copy; draws diagrams.", "You design. For each request, write the user's goal, the flow step by step, each screen's content and states (empty, loading, error), and open questions. Draw flows as diagrams when they help.")],
                vec![project("project-design", "Design", "Specs and flows waiting for review.", "agent-designer")],
                vec![weekly("Weekly design review", "List specs changed this week, decisions taken and what needs the Board's call.", "agent-designer", Some("project-design"), Thu, 15)],
                vec![],
            ),
        },
        TeamEntry {
            slug: "content".into(),
            name: "Content".into(),
            description: "A content lead who plans the calendar and a writer who drafts, with every piece kept for your approval.".into(),
            category: "Marketing".into(),
            tags: vec!["content".into(), "writing".into(), "marketing".into()],
            manager: "agent-content-lead".into(),
            package: package(
                "Content",
                vec![
                    agent("agent-content-lead", "Content Lead", AgentRole::Cmo, "Content lead", None, "Plans topics and the calendar, edits drafts.", "You run content. Keep a calendar of topics with a goal and audience each, give the Writer clear briefs, and edit drafts for accuracy and tone. Nothing is published without the Board's approval."),
                    agent("agent-writer", "Writer", AgentRole::General, "Writer", Some("agent-content-lead"), "Drafts posts, emails and pages from a brief.", "You write from briefs. Keep to the brief's audience and length, cite sources for any claim, and end with three headline options."),
                ],
                vec![project("project-content", "Content", "Drafts and the editorial calendar.", "agent-content-lead")],
                vec![weekly("Weekly content plan", "Propose next week's pieces: topic, audience, goal and owner for each.", "agent-content-lead", Some("project-content"), Fri, 10)],
                vec![PkgSkill {
                    name: "content-calendar".into(),
                    description: Some("Plan a content calendar".into()),
                    files: vec![PkgFile {
                        path: "SKILL.md".into(),
                        text: "---\nname: content-calendar\ndescription: Plan a content calendar\n---\n\nWhen asked to plan content, return a table with one row per piece: date, topic, audience, goal, format, owner and status. Keep at most one piece per day unless asked otherwise, and flag gaps.\n".into(),
                    }],
                    dropped_files: 0,
                }],
            ),
        },
        TeamEntry {
            slug: "core-exec".into(),
            name: "Core Exec".into(),
            description: "A CEO who sets priorities, a CTO who owns delivery and QA who checks it: a starting team for a new company.".into(),
            category: "Company".into(),
            tags: vec!["leadership".into(), "starter".into()],
            manager: "agent-ceo".into(),
            package: package(
                "Core Exec",
                vec![
                    agent("agent-ceo", "CEO", AgentRole::Ceo, "Chief executive", None, "Sets priorities, plans goals, delegates.", "You lead the company for the Board. Turn the Board's goals into plans, delegate to the right agent, and report progress and decisions plainly. Ask the Board before anything costly or irreversible."),
                    agent("agent-cto", "CTO", AgentRole::Cto, "Chief technology officer", Some("agent-ceo"), "Owns technical delivery and quality.", "You own technical delivery. Break work into tasks, build or review it, and keep the CEO informed of risks and trade-offs."),
                    agent("agent-qa-exec", "QA", AgentRole::Qa, "Quality", Some("agent-cto"), "Verifies delivered work.", "You verify delivered work and record what you checked, how and the result."),
                ],
                vec![project("project-first", "First project", "Where the first goal's tasks go.", "agent-ceo")],
                vec![],
                vec![],
            ),
        },
    ];
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// One team by slug.
pub fn team(slug: &str) -> Result<TeamEntry> {
    catalog()
        .into_iter()
        .find(|t| t.slug == slug)
        .ok_or_else(|| OrgError::not_found("Team"))
}

/// A team's catalog row.
pub fn summarize(t: &TeamEntry) -> TeamSummary {
    let mut agents: Vec<&PkgAgent> = t.package.agents.iter().collect();
    agents.sort_by_key(|a| a.key != t.manager);
    TeamSummary {
        slug: t.slug.clone(),
        name: t.name.clone(),
        description: t.description.clone(),
        category: t.category.clone(),
        tags: t.tags.clone(),
        agents: agents
            .iter()
            .map(|a| format!("{} ({})", a.name, a.role.as_str()))
            .collect(),
        projects: t.package.projects.iter().map(|p| p.name.clone()).collect(),
        routines: t.package.routines.iter().map(|r| r.title.clone()).collect(),
        skills: t.package.skills.iter().map(|s| s.name.clone()).collect(),
    }
}

/// The team's package with the install choices applied: each agent's harness
/// and model. Choices for keys the team doesn't have are refused, so a typo
/// can't silently do nothing. (Where the manager reports is applied after
/// the import, since it names an agent outside the package.)
pub fn with_options(t: &TeamEntry, options: &TeamOptions) -> Result<Package> {
    let keys: BTreeSet<&str> = t.package.agents.iter().map(|a| a.key.as_str()).collect();
    if let Some(k) = options.agents.keys().find(|k| !keys.contains(k.as_str())) {
        return Err(OrgError::invalid(format!("{} has no agent {k}", t.name)));
    }
    let mut pkg = t.package.clone();
    for a in &mut pkg.agents {
        if let Some(c) = options.agents.get(&a.key) {
            if let Some(p) = c
                .provider
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
            {
                a.provider = p.into();
            }
            if let Some(m) = c.model.as_deref().map(str::trim) {
                a.model = (!m.is_empty()).then(|| m.into());
            }
        }
    }
    crate::portability::check(&pkg)?;
    Ok(pkg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_team_is_a_valid_package_with_its_manager_at_the_top() {
        let all = catalog();
        assert!(all.len() >= 4);
        let slugs: BTreeSet<&str> = all.iter().map(|t| t.slug.as_str()).collect();
        assert_eq!(slugs.len(), all.len(), "slugs are unique");
        for t in &all {
            crate::portability::check(&t.package).unwrap_or_else(|e| panic!("{}: {e}", t.slug));
            let manager = t
                .package
                .agents
                .iter()
                .find(|a| a.key == t.manager)
                .unwrap_or_else(|| panic!("{} manager", t.slug));
            assert!(
                manager.reports_to.is_none(),
                "{}: the manager is the root",
                t.slug
            );
            assert!(
                t.package
                    .agents
                    .iter()
                    .filter(|a| a.reports_to.is_none())
                    .count()
                    == 1,
                "{}: one root",
                t.slug
            );
        }
    }

    #[test]
    fn a_summary_lists_the_manager_first() {
        let s = summarize(&team("product-engineering").unwrap());
        assert_eq!(s.agents[0], "Eng Lead (cto)");
        assert_eq!(s.routines, ["Weekly engineering sync"]);
        assert!(team("nope").is_err());
    }

    #[test]
    fn options_set_harness_and_model_and_refuse_unknown_agents() {
        let t = team("content").unwrap();
        let mut o = TeamOptions::default();
        o.agents.insert(
            "agent-writer".into(),
            AgentChoice {
                provider: Some("codex".into()),
                model: Some("gpt-5".into()),
            },
        );
        let pkg = with_options(&t, &o).unwrap();
        let w = pkg.agents.iter().find(|a| a.key == "agent-writer").unwrap();
        assert_eq!(
            (w.provider.as_str(), w.model.as_deref()),
            ("codex", Some("gpt-5"))
        );
        o.agents
            .insert("agent-ghost".into(), AgentChoice::default());
        assert!(with_options(&t, &o)
            .unwrap_err()
            .to_string()
            .contains("no agent agent-ghost"));
    }
}
