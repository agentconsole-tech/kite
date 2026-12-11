//! Company packages: export a company's setup to one JSON file and import it
//! as a new company or into an existing one (`companies/portability`,
//! `server/src/services/company-portability.ts`). Pure rules: the package
//! shape, [`check`](crate::portability::check) (everything that can be refused before a single write)
//! and [`plan`](crate::portability::plan) (what an import would create, rename or skip, and what's left
//! to set up by hand). `org-engine::portability` gathers and writes.
//!
//! A package holds **setup, never history or secrets**: identity, agents
//! (instructions, model, autonomy, skill rule, which secrets and apps they
//! use, by name), goals, projects, routines (schedules), and library skills
//! as text files. Not included: tasks, runs, the Ledger, secret values,
//! accounts, repository paths, app sign-ins. Items refer to each other by a
//! package-local `key`, never by database id.
//!
//! Kite rules: imported agents start **paused**
//! (like any Board hire), imported schedules start **off**, and binary skill
//! files aren't carried (skills travel as text and are re-inspected on import).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::routines::{CatchUpPolicy, ConcurrencyPolicy, Variable};
use crate::skills::AgentSkillPolicy;
use crate::{AgentRole, GoalLevel, OrgError, Result, TaskPriority};

/// The package format this build writes and reads.
pub const FORMAT: &str = "kite.company/1";
/// Most items of one kind (agents, goals, projects, routines, skills) a package may hold.
pub const MAX_ITEMS: usize = 500;
/// Largest package file the engine will read, in bytes.
pub const MAX_PACKAGE_BYTES: u64 = 20 * 1024 * 1024;

/// One exported company.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Package {
    /// Always `FORMAT`; anything else is refused.
    pub format: String,
    /// When it was exported (RFC 3339), for the reader only.
    pub exported_at: Option<String>,
    pub company: PkgCompany,
    pub agents: Vec<PkgAgent>,
    pub goals: Vec<PkgGoal>,
    pub projects: Vec<PkgProject>,
    pub routines: Vec<PkgRoutine>,
    pub skills: Vec<PkgSkill>,
}

/// The company's identity.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PkgCompany {
    pub name: String,
    pub description: Option<String>,
    pub require_board_approval_for_new_agents: bool,
}

/// A variable an agent or project gets from a secret, by the secret's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgBinding {
    /// The environment variable, e.g. `STRIPE_KEY`.
    pub env_key: String,
    /// The secret's name in the source company.
    pub secret: String,
    #[serde(default)]
    pub required: bool,
}

/// An agent's setup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgAgent {
    pub key: String,
    pub name: String,
    pub role: AgentRole,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    /// Another agent's `key`; `None` = reports to the Board.
    #[serde(default)]
    pub reports_to: Option<String>,
    #[serde(default)]
    pub capabilities: Option<String>,
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub instructions: String,
    #[serde(default = "one")]
    pub autonomy: u8,
    #[serde(default)]
    pub skills: AgentSkillPolicy,
    #[serde(default)]
    pub secrets: Vec<PkgBinding>,
    /// Apps (Composio toolkits) it was allowed to use.
    #[serde(default)]
    pub apps: Vec<String>,
}

fn one() -> u8 {
    1
}

/// A goal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgGoal {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub level: GoalLevel,
    /// Another goal's `key`.
    #[serde(default)]
    pub parent: Option<String>,
    /// An agent's `key`.
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub due_date: Option<NaiveDate>,
}

/// A project (its repository is local to a Mac, so it isn't carried).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgProject {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// A goal's `key`.
    #[serde(default)]
    pub goal: Option<String>,
    /// An agent's `key`.
    #[serde(default)]
    pub lead: Option<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub target_date: Option<NaiveDate>,
    /// Whether the source project had a repository (the import asks for one).
    #[serde(default)]
    pub had_repo: bool,
    #[serde(default)]
    pub secrets: Vec<PkgBinding>,
}

/// A routine and its schedules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgRoutine {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    /// An agent's `key`.
    #[serde(default)]
    pub assignee: Option<String>,
    /// A project's `key`.
    #[serde(default)]
    pub project: Option<String>,
    /// A goal's `key`.
    #[serde(default)]
    pub goal: Option<String>,
    pub priority: TaskPriority,
    pub concurrency_policy: ConcurrencyPolicy,
    pub catch_up_policy: CatchUpPolicy,
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub triggers: Vec<PkgTrigger>,
}

/// One schedule (imported switched off).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgTrigger {
    #[serde(default)]
    pub label: Option<String>,
    pub recurrence: agent_core::Recurrence,
}

/// A library skill as text files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgSkill {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Relative path → UTF-8 text. Must include `SKILL.md`.
    pub files: Vec<PkgFile>,
    /// Files left out at export because they weren't text.
    #[serde(default)]
    pub dropped_files: usize,
}

/// One skill file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgFile {
    pub path: String,
    pub text: String,
}

/// A stable package key from a name: `prefix-slug`, made unique against `taken` (which it extends).
pub fn key_for(prefix: &str, name: &str, taken: &mut BTreeSet<String>) -> String {
    let slug: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = format!("{prefix}-{}", if slug.is_empty() { "item" } else { &slug });
    let mut key = base.clone();
    let mut n = 2;
    while taken.contains(&key) {
        key = format!("{base}-{n}");
        n += 1;
    }
    taken.insert(key.clone());
    key
}

fn unique_keys<'a>(what: &str, keys: impl Iterator<Item = &'a str>) -> Result<BTreeSet<&'a str>> {
    let mut seen = BTreeSet::new();
    for k in keys {
        if k.trim().is_empty() {
            return Err(OrgError::invalid(format!(
                "The package has {what} with no key"
            )));
        }
        if !seen.insert(k) {
            return Err(OrgError::invalid(format!(
                "The package uses the key {k} for two {what}"
            )));
        }
    }
    Ok(seen)
}

fn refers(what: &str, key: Option<&str>, known: &BTreeSet<&str>) -> Result<()> {
    match key {
        Some(k) if !known.contains(k) => Err(OrgError::invalid(format!(
            "The package refers to {what} {k}, which it doesn't contain"
        ))),
        _ => Ok(()),
    }
}

/// Is following `next` from every key free of loops?
fn acyclic<'a>(edges: &HashMap<&'a str, &'a str>) -> Option<&'a str> {
    for &start in edges.keys() {
        let mut at = start;
        let mut steps = 0;
        while let Some(&up) = edges.get(at) {
            if up == start || steps > edges.len() {
                return Some(start);
            }
            at = up;
            steps += 1;
        }
    }
    None
}

/// Everything that can be refused before an import writes anything: the
/// format, sizes, unique keys and names, references that resolve, no loops in
/// reporting lines or goal parents, autonomy 0–3, and skill files that each
/// have a safe relative path, with a `SKILL.md`.
pub fn check(pkg: &Package) -> Result<()> {
    if pkg.format != FORMAT {
        return Err(OrgError::invalid(format!(
            "This isn't a Kite company package (expected format {FORMAT})"
        )));
    }
    if pkg.company.name.trim().is_empty() {
        return Err(OrgError::invalid("The package's company has no name"));
    }
    for (what, n) in [
        ("agents", pkg.agents.len()),
        ("goals", pkg.goals.len()),
        ("projects", pkg.projects.len()),
        ("routines", pkg.routines.len()),
        ("skills", pkg.skills.len()),
    ] {
        if n > MAX_ITEMS {
            return Err(OrgError::invalid(format!(
                "The package has more than {MAX_ITEMS} {what}"
            )));
        }
    }
    let agents = unique_keys("agents", pkg.agents.iter().map(|a| a.key.as_str()))?;
    let goals = unique_keys("goals", pkg.goals.iter().map(|g| g.key.as_str()))?;
    let projects = unique_keys("projects", pkg.projects.iter().map(|p| p.key.as_str()))?;
    let mut names = BTreeSet::new();
    for a in &pkg.agents {
        if a.name.trim().is_empty() || a.provider.trim().is_empty() {
            return Err(OrgError::invalid(format!(
                "Agent {} needs a name and a harness",
                a.key
            )));
        }
        if !names.insert(a.name.trim().to_lowercase()) {
            return Err(OrgError::invalid(format!(
                "The package has two agents named {}",
                a.name.trim()
            )));
        }
        if a.autonomy > 3 {
            return Err(OrgError::invalid(format!(
                "{} has autonomy {}; it's a level from 0 to 3",
                a.name, a.autonomy
            )));
        }
        refers("agent", a.reports_to.as_deref(), &agents)?;
    }
    let lines: HashMap<&str, &str> = pkg
        .agents
        .iter()
        .filter_map(|a| Some((a.key.as_str(), a.reports_to.as_deref()?)))
        .collect();
    if let Some(k) = acyclic(&lines) {
        return Err(OrgError::invalid(format!(
            "Agent {k}'s reporting line loops back to itself"
        )));
    }
    for g in &pkg.goals {
        if g.title.trim().is_empty() {
            return Err(OrgError::invalid(format!("Goal {} has no title", g.key)));
        }
        refers("goal", g.parent.as_deref(), &goals)?;
        refers("agent", g.owner.as_deref(), &agents)?;
    }
    let parents: HashMap<&str, &str> = pkg
        .goals
        .iter()
        .filter_map(|g| Some((g.key.as_str(), g.parent.as_deref()?)))
        .collect();
    if let Some(k) = acyclic(&parents) {
        return Err(OrgError::invalid(format!("Goal {k} is its own ancestor")));
    }
    for p in &pkg.projects {
        if p.name.trim().is_empty() {
            return Err(OrgError::invalid(format!("Project {} has no name", p.key)));
        }
        refers("goal", p.goal.as_deref(), &goals)?;
        refers("agent", p.lead.as_deref(), &agents)?;
    }
    for r in &pkg.routines {
        if r.title.trim().is_empty() {
            return Err(OrgError::invalid("A routine in the package has no title"));
        }
        refers("agent", r.assignee.as_deref(), &agents)?;
        refers("project", r.project.as_deref(), &projects)?;
        refers("goal", r.goal.as_deref(), &goals)?;
    }
    let mut skill_names = BTreeSet::new();
    for s in &pkg.skills {
        if !skill_names.insert(s.name.as_str()) {
            return Err(OrgError::invalid(format!(
                "The package has two skills named {}",
                s.name
            )));
        }
        if !s.files.iter().any(|f| f.path == "SKILL.md") {
            return Err(OrgError::invalid(format!(
                "Skill {} has no SKILL.md",
                s.name
            )));
        }
        if let Some(f) = s.files.iter().find(|f| {
            !crate::worktree::safe_relative(&f.path)
                || f.path
                    .split('/')
                    .any(|part| part.is_empty() || part == "." || part == "..")
        }) {
            return Err(OrgError::invalid(format!(
                "Skill {} has a file outside its folder: {}",
                s.name, f.path
            )));
        }
    }
    Ok(())
}

/// What to do with an agent, project or skill whose name the target company already uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OnConflict {
    /// Create it under a new name ("Name (2)").
    #[default]
    Rename,
    /// Keep the existing one; references to it in the package point at the existing one.
    Skip,
}

/// Names already in use in the target company (empty for a new company).
#[derive(Debug, Clone, Default)]
pub struct Target {
    /// Agents that aren't terminated.
    pub agents: Vec<String>,
    pub projects: Vec<String>,
    pub skills: Vec<String>,
}

/// What happens to one package item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum ItemAction {
    /// Created with the package's name.
    Create,
    /// The name is taken: created as `to`.
    Rename { to: String },
    /// The name is taken and the existing one is used.
    Skip,
}

/// One row of the preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    /// `agent`, `goal`, `project`, `routine` or `skill`.
    pub kind: String,
    /// The package's key (agents, goals, projects) or name.
    pub key: String,
    pub name: String,
    #[serde(flatten)]
    pub action: ItemAction,
    /// Extra words for the row, e.g. "reports to Ada", "2 schedules, off".
    pub note: Option<String>,
}

/// What an import would do, worded for the Board before it writes anything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPlan {
    pub company_name: String,
    pub exported_at: Option<String>,
    pub items: Vec<PlanItem>,
    /// Items per kind that will be created (renamed included).
    pub counts: BTreeMap<String, usize>,
    /// Names that clash with the target company.
    pub conflicts: usize,
    /// Secrets to create and bind afterwards, by name.
    pub secrets_needed: Vec<String>,
    /// Apps to connect and grant afterwards.
    pub apps_needed: Vec<String>,
    /// Projects that had a repository: pick one on this Mac.
    pub repos_needed: Vec<String>,
    /// Anything else worth knowing (agents start paused, schedules off, files dropped).
    pub notes: Vec<String>,
}

fn free_name(name: &str, taken: &BTreeSet<String>) -> String {
    let mut n = 2;
    loop {
        let candidate = format!("{name} ({n})");
        if !taken.contains(&candidate.to_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

fn skill_free_name(name: &str, taken: &BTreeSet<String>) -> String {
    let mut n = 2;
    loop {
        let candidate = format!("{name}-{n}");
        if !taken.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

fn action_for(
    name: &str,
    taken: &mut BTreeSet<String>,
    on_conflict: OnConflict,
    skill: bool,
) -> ItemAction {
    let lower = if skill {
        name.to_string()
    } else {
        name.trim().to_lowercase()
    };
    if !taken.contains(&lower) {
        taken.insert(lower);
        return ItemAction::Create;
    }
    match on_conflict {
        OnConflict::Skip => ItemAction::Skip,
        OnConflict::Rename => {
            let to = if skill {
                skill_free_name(name, taken)
            } else {
                free_name(name.trim(), taken)
            };
            taken.insert(if skill { to.clone() } else { to.to_lowercase() });
            ItemAction::Rename { to }
        }
    }
}

/// What importing `pkg` into `target` would do. Call `check` first. The
/// engine follows this plan exactly (same names, same skips), so the preview
/// is the import.
pub fn plan(pkg: &Package, target: &Target, on_conflict: OnConflict) -> ImportPlan {
    let mut out = ImportPlan {
        company_name: pkg.company.name.trim().to_string(),
        exported_at: pkg.exported_at.clone(),
        ..Default::default()
    };
    let name_of: HashMap<&str, &str> = pkg
        .agents
        .iter()
        .map(|a| (a.key.as_str(), a.name.as_str()))
        .collect();
    let mut agents: BTreeSet<String> = target
        .agents
        .iter()
        .map(|n| n.trim().to_lowercase())
        .collect();
    for a in &pkg.agents {
        let action = action_for(&a.name, &mut agents, on_conflict, false);
        let note = Some(match a.reports_to.as_deref().and_then(|k| name_of.get(k)) {
            Some(m) => format!("{} · reports to {m}", a.role.as_str()),
            None => format!("{} · reports to the Board", a.role.as_str()),
        });
        out.items.push(PlanItem {
            kind: "agent".into(),
            key: a.key.clone(),
            name: a.name.trim().into(),
            action,
            note,
        });
    }
    for g in &pkg.goals {
        out.items.push(PlanItem {
            kind: "goal".into(),
            key: g.key.clone(),
            name: g.title.trim().into(),
            action: ItemAction::Create,
            note: Some(g.level.as_str().into()),
        });
    }
    let mut projects: BTreeSet<String> = target
        .projects
        .iter()
        .map(|n| n.trim().to_lowercase())
        .collect();
    for p in &pkg.projects {
        let action = action_for(&p.name, &mut projects, on_conflict, false);
        if p.had_repo && action != ItemAction::Skip {
            out.repos_needed.push(p.name.trim().into());
        }
        out.items.push(PlanItem {
            kind: "project".into(),
            key: p.key.clone(),
            name: p.name.trim().into(),
            action,
            note: p.had_repo.then(|| "pick its repository after".into()),
        });
    }
    for r in &pkg.routines {
        let note = match r.triggers.len() {
            0 => None,
            1 => Some("1 schedule, off".into()),
            n => Some(format!("{n} schedules, off")),
        };
        out.items.push(PlanItem {
            kind: "routine".into(),
            key: r.title.clone(),
            name: r.title.trim().into(),
            action: ItemAction::Create,
            note,
        });
    }
    let mut skills: BTreeSet<String> = target.skills.iter().cloned().collect();
    for s in &pkg.skills {
        let action = action_for(&s.name, &mut skills, on_conflict, true);
        let note = (s.dropped_files > 0)
            .then(|| format!("{} non-text file(s) weren't exported", s.dropped_files));
        out.items.push(PlanItem {
            kind: "skill".into(),
            key: s.name.clone(),
            name: s.name.clone(),
            action,
            note,
        });
    }
    let skipped_agents: BTreeSet<&str> = out
        .items
        .iter()
        .filter(|i| i.kind == "agent" && i.action == ItemAction::Skip)
        .map(|i| i.key.as_str())
        .collect();
    let skipped_projects: BTreeSet<&str> = out
        .items
        .iter()
        .filter(|i| i.kind == "project" && i.action == ItemAction::Skip)
        .map(|i| i.key.as_str())
        .collect();
    let mut secrets = BTreeSet::new();
    let mut apps = BTreeSet::new();
    for a in pkg
        .agents
        .iter()
        .filter(|a| !skipped_agents.contains(a.key.as_str()))
    {
        secrets.extend(a.secrets.iter().map(|b| b.secret.clone()));
        apps.extend(a.apps.iter().cloned());
    }
    for p in pkg
        .projects
        .iter()
        .filter(|p| !skipped_projects.contains(p.key.as_str()))
    {
        secrets.extend(p.secrets.iter().map(|b| b.secret.clone()));
    }
    out.secrets_needed = secrets.into_iter().collect();
    out.apps_needed = apps.into_iter().collect();
    for i in &out.items {
        if i.action != ItemAction::Skip {
            *out.counts.entry(i.kind.clone()).or_default() += 1;
        }
        if i.action != ItemAction::Create {
            out.conflicts += 1;
        }
    }
    if out.counts.get("agent").copied().unwrap_or(0) > 0 {
        out.notes.push(
            "Agents start paused, on your default account. Resume each when you're ready.".into(),
        );
    }
    if pkg.routines.iter().any(|r| !r.triggers.is_empty()) {
        out.notes
            .push("Schedules start off; turn each on in Work → Routines.".into());
    }
    if !out.secrets_needed.is_empty() {
        out.notes.push(
            "Secret values are never exported: create these secrets and bind them to the agents."
                .into(),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(key: &str, name: &str, reports_to: Option<&str>) -> PkgAgent {
        PkgAgent {
            key: key.into(),
            name: name.into(),
            role: AgentRole::Engineer,
            title: None,
            icon: None,
            reports_to: reports_to.map(Into::into),
            capabilities: None,
            provider: "claude".into(),
            model: None,
            effort: None,
            instructions: String::new(),
            autonomy: 1,
            skills: AgentSkillPolicy::default(),
            secrets: vec![],
            apps: vec![],
        }
    }

    fn pkg() -> Package {
        Package {
            format: FORMAT.into(),
            company: PkgCompany {
                name: "Acme".into(),
                ..Default::default()
            },
            agents: vec![
                agent("agent-ada", "Ada", None),
                agent("agent-bo", "Bo", Some("agent-ada")),
            ],
            goals: vec![PkgGoal {
                key: "goal-ship".into(),
                title: "Ship".into(),
                description: None,
                level: GoalLevel::Company,
                parent: None,
                owner: Some("agent-ada".into()),
                due_date: None,
            }],
            projects: vec![PkgProject {
                key: "project-web".into(),
                name: "Web".into(),
                description: None,
                goal: Some("goal-ship".into()),
                lead: Some("agent-bo".into()),
                instructions: None,
                target_date: None,
                had_repo: true,
                secrets: vec![],
            }],
            ..Default::default()
        }
    }

    #[test]
    fn keys_are_slugs_made_unique() {
        let mut taken = BTreeSet::new();
        assert_eq!(
            key_for("agent", "Ada Lovelace!", &mut taken),
            "agent-ada-lovelace"
        );
        assert_eq!(
            key_for("agent", "ada lovelace", &mut taken),
            "agent-ada-lovelace-2"
        );
        assert_eq!(key_for("goal", "   ", &mut taken), "goal-item");
    }

    #[test]
    fn a_good_package_passes_and_bad_ones_say_why() {
        assert!(check(&pkg()).is_ok());
        let mut p = pkg();
        p.format = "other/1".into();
        assert!(check(&p)
            .unwrap_err()
            .to_string()
            .contains("isn't a Kite company package"));
        let mut p = pkg();
        p.agents[0].reports_to = Some("agent-bo".into());
        assert!(check(&p).unwrap_err().to_string().contains("loops"));
        let mut p = pkg();
        p.projects[0].lead = Some("agent-nobody".into());
        assert!(check(&p)
            .unwrap_err()
            .to_string()
            .contains("doesn't contain"));
        let mut p = pkg();
        p.agents[1].name = "ADA".into();
        assert!(check(&p)
            .unwrap_err()
            .to_string()
            .contains("two agents named"));
        let mut p = pkg();
        p.agents[1].key = "agent-ada".into();
        assert!(check(&p).is_err());
        let mut p = pkg();
        p.skills = vec![PkgSkill {
            name: "notes".into(),
            description: None,
            files: vec![
                PkgFile {
                    path: "SKILL.md".into(),
                    text: "x".into(),
                },
                PkgFile {
                    path: "../evil".into(),
                    text: "x".into(),
                },
            ],
            dropped_files: 0,
        }];
        assert!(check(&p)
            .unwrap_err()
            .to_string()
            .contains("outside its folder"));
        p.skills[0]
            .files
            .retain(|f| f.path != "SKILL.md" && f.path != "../evil");
        assert!(check(&p).unwrap_err().to_string().contains("no SKILL.md"));
    }

    #[test]
    fn a_new_company_creates_everything_and_lists_what_is_left() {
        let mut p = pkg();
        p.agents[0].secrets = vec![PkgBinding {
            env_key: "STRIPE_KEY".into(),
            secret: "stripe".into(),
            required: true,
        }];
        p.agents[1].apps = vec!["slack".into()];
        let plan = plan(&p, &Target::default(), OnConflict::Rename);
        assert_eq!(plan.conflicts, 0);
        assert_eq!(plan.counts["agent"], 2);
        assert_eq!(plan.secrets_needed, ["stripe"]);
        assert_eq!(plan.apps_needed, ["slack"]);
        assert_eq!(plan.repos_needed, ["Web"]);
        assert!(plan
            .items
            .iter()
            .any(|i| i.note.as_deref() == Some("engineer · reports to Ada")));
        assert!(plan.notes.iter().any(|n| n.contains("paused")));
    }

    #[test]
    fn clashing_names_are_renamed_or_skipped() {
        let target = Target {
            agents: vec!["ada".into(), "Ada (2)".into()],
            projects: vec!["Web".into()],
            skills: vec![],
        };
        let renamed = plan(&pkg(), &target, OnConflict::Rename);
        assert_eq!(
            renamed.items[0].action,
            ItemAction::Rename {
                to: "Ada (3)".into()
            }
        );
        assert_eq!(renamed.conflicts, 2);
        assert_eq!(renamed.counts["agent"], 2);
        let skipped = plan(&pkg(), &target, OnConflict::Skip);
        assert_eq!(skipped.items[0].action, ItemAction::Skip);
        assert_eq!(skipped.counts["agent"], 1);
        assert!(
            skipped.repos_needed.is_empty(),
            "the existing project keeps its repository"
        );
    }

    #[test]
    fn the_package_round_trips_as_json() {
        let p = pkg();
        let back: Package = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }
}
