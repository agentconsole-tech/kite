//! Company export and import, the parts with effects (feature
//! `companies/portability`, `server/src/services/company-portability.ts`).
//! The package shape, its checks and the plan are `org_core::portability`;
//! this gathers a package from the store (plus library skill files from disk)
//! and carries out a plan with the same store calls the Board's own screens
//! use, so every rule and Ledger entry applies.
//!
//! An import into a **new company** that fails part way archives the half-made
//! company (nothing is deleted) and says so. One into an **existing company**
//! keeps what it made before the failure; the error names the item it
//! stopped at. The source company is only read.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use org_core::portability::{
    self, ImportPlan, ItemAction, OnConflict, Package, PkgAgent, PkgBinding, PkgCompany, PkgFile,
    PkgGoal, PkgProject, PkgRoutine, PkgSkill, PkgTrigger, Target, FORMAT,
};
use org_core::secrets::BindingTarget;
use org_core::{Actor, AgentStatus, GoalStatus, Id, OrgError, Result};
use org_store::agents::NewAgent;
use org_store::orgs::NewOrg;
use org_store::routines::RoutineDef;
use org_store::work::{NewGoal, NewProject};
use serde::{Deserialize, Serialize};

use crate::{Engine, OrgEvent};

/// Largest skill file carried in a package, in bytes.
const MAX_SKILL_FILE: u64 = 512 * 1024;

/// Where an import goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImportTarget {
    /// A new company, named `name` or the package's name.
    New {
        #[serde(default)]
        name: Option<String>,
    },
    /// Into this company; clashing names follow `on_conflict`.
    #[serde(rename_all = "camelCase")]
    Existing {
        org_id: Id,
        #[serde(default)]
        on_conflict: OnConflict,
    },
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    /// The company it went into.
    pub org_id: Id,
    /// The plan it followed (the preview the Board saw).
    pub plan: ImportPlan,
    /// Things that didn't carry over, e.g. a one-off schedule already past.
    pub notes: Vec<String>,
    /// Each package agent key → the agent it became (made, or the existing one kept).
    pub agent_ids: std::collections::BTreeMap<String, Id>,
}

/// A summary of a written export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSummary {
    pub path: String,
    pub agents: usize,
    pub goals: usize,
    pub projects: usize,
    pub routines: usize,
    pub skills: usize,
    pub bytes: u64,
}

/// Read and check a package file (size-capped, format and references checked).
pub fn read_package(path: &Path) -> Result<Package> {
    let meta = std::fs::metadata(path).map_err(|_| OrgError::invalid("Couldn't open that file"))?;
    if meta.len() > portability::MAX_PACKAGE_BYTES {
        return Err(OrgError::invalid(
            "That file is larger than 20 MB, too big for a company package",
        ));
    }
    let text =
        std::fs::read_to_string(path).map_err(|_| OrgError::invalid("That file isn't text"))?;
    let pkg: Package = serde_json::from_str(&text)
        .map_err(|e| OrgError::invalid(format!("That isn't a Kite company package: {e}")))?;
    portability::check(&pkg)?;
    Ok(pkg)
}

fn binding_of(b: &org_store::secrets::Binding) -> PkgBinding {
    PkgBinding {
        env_key: b.env_key.clone(),
        secret: b.name.clone(),
        required: b.required,
    }
}

/// Text files of a skill folder, sorted; returns (files, how many weren't text or were too big).
fn skill_files(dir: &Path) -> (Vec<PkgFile>, usize) {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<PkgFile>, dropped: &mut usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                *dropped += 1;
            } else if meta.is_dir() {
                walk(&path, base, out, dropped);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                match (meta.len() <= MAX_SKILL_FILE)
                    .then(|| std::fs::read_to_string(&path).ok())
                    .flatten()
                {
                    Some(text) => out.push(PkgFile { path: rel, text }),
                    None => *dropped += 1,
                }
            }
        }
    }
    let (mut files, mut dropped) = (Vec::new(), 0);
    walk(dir, dir, &mut files, &mut dropped);
    files.sort_by(|a, b| a.path.cmp(&b.path));
    (files, dropped)
}

impl Engine {
    /// Gather a company's setup into a package (Board only; nothing is written).
    pub fn export_company(&self, actor: &Actor, org_id: &Id) -> Result<Package> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board exports a company"));
        }
        let org = self.store.org(org_id)?;
        let agents: Vec<_> = self
            .store
            .agents(org_id)?
            .into_iter()
            .filter(|a| {
                !matches!(
                    a.status,
                    AgentStatus::Terminated | AgentStatus::PendingApproval
                )
            })
            .collect();
        let mut taken = BTreeSet::new();
        let agent_key: HashMap<Id, String> = agents
            .iter()
            .map(|a| {
                (
                    a.id.clone(),
                    portability::key_for("agent", &a.name, &mut taken),
                )
            })
            .collect();
        let goals: Vec<_> = self
            .store
            .goals(org_id)?
            .into_iter()
            .filter(|g| g.status != GoalStatus::Cancelled)
            .collect();
        let goal_key: HashMap<Id, String> = goals
            .iter()
            .map(|g| {
                (
                    g.id.clone(),
                    portability::key_for("goal", &g.title, &mut taken),
                )
            })
            .collect();
        let projects: Vec<_> = self
            .store
            .projects(org_id)?
            .into_iter()
            .filter(|p| p.archived_at.is_none())
            .collect();
        let project_key: HashMap<Id, String> = projects
            .iter()
            .map(|p| {
                (
                    p.id.clone(),
                    portability::key_for("project", &p.name, &mut taken),
                )
            })
            .collect();
        let key = |map: &HashMap<Id, String>, id: &Option<Id>| {
            id.as_ref().and_then(|i| map.get(i).cloned())
        };

        let mut pkg = Package {
            format: FORMAT.into(),
            exported_at: Some(chrono::Utc::now().to_rfc3339()),
            company: PkgCompany {
                name: org.name.clone(),
                description: org.description.clone(),
                require_board_approval_for_new_agents: org.require_board_approval_for_new_agents,
            },
            ..Default::default()
        };
        for a in &agents {
            pkg.agents.push(PkgAgent {
                key: agent_key[&a.id].clone(),
                name: a.name.clone(),
                role: a.role,
                title: a.title.clone(),
                icon: a.icon.clone(),
                reports_to: key(&agent_key, &a.reports_to),
                capabilities: a.capabilities.clone(),
                provider: a.provider.clone(),
                model: a.model.clone(),
                effort: a.effort.clone(),
                instructions: a.instructions.clone(),
                autonomy: a.autonomy,
                skills: self.store.agent_skill_policy(&a.id)?,
                secrets: self
                    .store
                    .secret_bindings(actor, BindingTarget::Agent, &a.id)?
                    .iter()
                    .map(binding_of)
                    .collect(),
                apps: self.store.agent_app_grants(&a.id)?,
            });
        }
        for g in &goals {
            pkg.goals.push(PkgGoal {
                key: goal_key[&g.id].clone(),
                title: g.title.clone(),
                description: g.description.clone(),
                level: g.level,
                parent: key(&goal_key, &g.parent_id),
                owner: key(&agent_key, &g.owner_agent_id),
                due_date: g.due_date,
            });
        }
        for p in &projects {
            pkg.projects.push(PkgProject {
                key: project_key[&p.id].clone(),
                name: p.name.clone(),
                description: p.description.clone(),
                goal: key(&goal_key, &p.goal_id),
                lead: key(&agent_key, &p.lead_agent_id),
                instructions: p.instructions.clone(),
                target_date: p.target_date,
                had_repo: p.repo_path.is_some(),
                secrets: self
                    .store
                    .secret_bindings(actor, BindingTarget::Project, &p.id)?
                    .iter()
                    .map(binding_of)
                    .collect(),
            });
        }
        for r in self.store.routines(org_id, false)? {
            pkg.routines.push(PkgRoutine {
                title: r.def.title.clone(),
                description: r.def.description.clone(),
                assignee: key(&agent_key, &r.def.assignee_agent_id),
                project: key(&project_key, &r.def.project_id),
                goal: key(&goal_key, &r.def.goal_id),
                priority: r.def.priority,
                concurrency_policy: r.def.concurrency_policy,
                catch_up_policy: r.def.catch_up_policy,
                variables: r.def.variables.clone(),
                folder: r.def.folder.clone(),
                triggers: r
                    .triggers
                    .iter()
                    .map(|t| PkgTrigger {
                        label: t.label.clone(),
                        recurrence: t.recurrence.clone(),
                    })
                    .collect(),
            });
        }
        for s in self.store.library_skills(org_id)? {
            let (files, dropped_files) = skill_files(&self.library_dir(org_id, &s.name)?);
            if files.iter().any(|f| f.path == "SKILL.md") {
                pkg.skills.push(PkgSkill {
                    name: s.name,
                    description: s.description,
                    files,
                    dropped_files,
                });
            }
        }
        portability::check(&pkg)?;
        Ok(pkg)
    }

    /// Export a company to a JSON file at `path`.
    pub fn export_company_to(
        &self,
        actor: &Actor,
        org_id: &Id,
        path: &Path,
    ) -> Result<ExportSummary> {
        let pkg = self.export_company(actor, org_id)?;
        let text =
            serde_json::to_string_pretty(&pkg).map_err(|e| OrgError::storage(e.to_string()))?;
        std::fs::write(path, &text)
            .map_err(|e| OrgError::storage(format!("Couldn't write the file: {e}")))?;
        Ok(ExportSummary {
            path: path.display().to_string(),
            agents: pkg.agents.len(),
            goals: pkg.goals.len(),
            projects: pkg.projects.len(),
            routines: pkg.routines.len(),
            skills: pkg.skills.len(),
            bytes: text.len() as u64,
        })
    }

    fn import_target_names(&self, target: &ImportTarget) -> Result<(Target, OnConflict)> {
        match target {
            ImportTarget::New { .. } => Ok((Target::default(), OnConflict::Rename)),
            ImportTarget::Existing {
                org_id,
                on_conflict,
            } => Ok((
                Target {
                    agents: self
                        .store
                        .agents(org_id)?
                        .into_iter()
                        .filter(|a| a.status != AgentStatus::Terminated)
                        .map(|a| a.name)
                        .collect(),
                    projects: self
                        .store
                        .projects(org_id)?
                        .into_iter()
                        .map(|p| p.name)
                        .collect(),
                    skills: self
                        .store
                        .library_skills(org_id)?
                        .into_iter()
                        .map(|s| s.name)
                        .collect(),
                },
                *on_conflict,
            )),
        }
    }

    /// What importing `pkg` into `target` would do; writes nothing.
    pub fn preview_import(&self, pkg: &Package, target: &ImportTarget) -> Result<ImportPlan> {
        portability::check(pkg)?;
        let (names, on_conflict) = self.import_target_names(target)?;
        let mut plan = portability::plan(pkg, &names, on_conflict);
        if let ImportTarget::New { name: Some(n) } = target {
            if !n.trim().is_empty() {
                plan.company_name = n.trim().into();
            }
        }
        Ok(plan)
    }

    /// Import `pkg` as the plan says (Board only). See the module doc for what a failure leaves.
    pub fn import_company(
        &self,
        actor: &Actor,
        pkg: &Package,
        target: &ImportTarget,
    ) -> Result<ImportReport> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board imports a company"));
        }
        let plan = self.preview_import(pkg, target)?;
        let (org_id, is_new) = match target {
            ImportTarget::New { .. } => {
                let org = self.store.create_org(
                    actor,
                    NewOrg {
                        name: plan.company_name.clone(),
                        description: pkg.company.description.clone(),
                        require_board_approval_for_new_agents: pkg
                            .company
                            .require_board_approval_for_new_agents,
                        ..Default::default()
                    },
                )?;
                (org.id, true)
            }
            ImportTarget::Existing { org_id, .. } => {
                self.store.org(org_id)?;
                (org_id.clone(), false)
            }
        };
        let result = self.apply_plan(actor, &org_id, pkg, &plan);
        self.emit(OrgEvent::Org(org_id.clone()));
        match result {
            Ok((notes, agent_ids)) => Ok(ImportReport {
                org_id,
                plan,
                notes,
                agent_ids: agent_ids.into_iter().collect(),
            }),
            Err(e) if is_new => {
                let _ = self.store.set_org_archived(actor, &org_id, true);
                Err(OrgError::conflict(format!("The import stopped: {e}. The half-made company was archived; nothing was deleted."), None))
            }
            Err(e) => Err(OrgError::conflict(
                format!("The import stopped part way: {e}. What it made before that is kept."),
                None,
            )),
        }
    }

    fn apply_plan(
        &self,
        actor: &Actor,
        org_id: &Id,
        pkg: &Package,
        plan: &ImportPlan,
    ) -> Result<(Vec<String>, HashMap<String, Id>)> {
        let action = |kind: &str, key: &str| {
            plan.items
                .iter()
                .find(|i| i.kind == kind && i.key == key)
                .map(|i| i.action.clone())
                .unwrap_or(ItemAction::Create)
        };
        let mut notes = Vec::new();

        // Skills first, so agents' skill rules can name them.
        let mut skill_name: HashMap<String, String> = HashMap::new();
        for s in &pkg.skills {
            let name = match action("skill", &s.name) {
                ItemAction::Skip => {
                    skill_name.insert(s.name.clone(), s.name.clone());
                    continue;
                }
                ItemAction::Rename { to } => to,
                ItemAction::Create => s.name.clone(),
            };
            let dir = std::env::temp_dir()
                .join(format!("kite-import-{}", uuid::Uuid::new_v4()))
                .join(&name);
            let written = s.files.iter().try_for_each(|f| {
                let p = dir.join(&f.path);
                std::fs::create_dir_all(p.parent().unwrap_or(&dir))?;
                let text = if f.path == "SKILL.md" && name != s.name {
                    f.text
                        .replacen(&format!("name: {}", s.name), &format!("name: {name}"), 1)
                } else {
                    f.text.clone()
                };
                std::fs::write(p, text)
            });
            let imported = written
                .map_err(|e| OrgError::storage(format!("Couldn't unpack skill {}: {e}", s.name)))
                .and_then(|_| self.import_skill(actor, org_id, &dir));
            let _ = std::fs::remove_dir_all(dir.parent().unwrap_or(&dir));
            match imported {
                Ok(skill) => {
                    skill_name.insert(s.name.clone(), skill.name);
                }
                Err(e) => notes.push(format!("Skill {} wasn't imported: {e}", s.name)),
            }
        }

        // Agents, managers before their reports.
        let existing: HashMap<String, Id> = self
            .store
            .agents(org_id)?
            .into_iter()
            .filter(|a| a.status != AgentStatus::Terminated)
            .map(|a| (a.name.trim().to_lowercase(), a.id))
            .collect();
        let mut agent_id: HashMap<String, Id> = HashMap::new();
        let mut orphaned = Vec::new();
        let mut pending: Vec<&PkgAgent> = pkg.agents.iter().collect();
        while !pending.is_empty() {
            let waiting: BTreeSet<&str> = pending.iter().map(|a| a.key.as_str()).collect();
            let mut rest = Vec::new();
            for &a in &pending {
                // A manager still to be made: wait for it. One skipped with no
                // namesake here: report to the Board instead (and say so).
                let manager = match a.reports_to.as_deref() {
                    None => None,
                    Some(m) => match agent_id.get(m) {
                        Some(id) => Some(id.clone()),
                        None if waiting.contains(m) => {
                            rest.push(a);
                            continue;
                        }
                        None => {
                            orphaned.push(a.name.trim().to_string());
                            None
                        }
                    },
                };
                let name = match action("agent", &a.key) {
                    ItemAction::Skip => {
                        if let Some(id) = existing.get(&a.name.trim().to_lowercase()) {
                            agent_id.insert(a.key.clone(), id.clone());
                        }
                        continue;
                    }
                    ItemAction::Rename { to } => to,
                    ItemAction::Create => a.name.trim().to_string(),
                };
                let new = NewAgent {
                    org_id: org_id.clone(),
                    name: name.clone(),
                    role: a.role,
                    title: a.title.clone(),
                    icon: a.icon.clone(),
                    reports_to: manager,
                    capabilities: a.capabilities.clone(),
                    provider: a.provider.clone(),
                    account_id: None,
                    model: a.model.clone(),
                    effort: a.effort.clone(),
                    instructions: a.instructions.clone(),
                    autonomy: Some(a.autonomy),
                    built_in: false,
                };
                let id = self
                    .store
                    .hire_agent(actor, new)
                    .map_err(|e| OrgError::invalid(format!("agent {name}: {e}")))?
                    .agent
                    .id;
                if self.store.agent(&id)?.status != AgentStatus::Paused {
                    let _ = self.store.pause_agent(actor, &id, Some("Imported"));
                }
                let mut policy = a.skills.clone();
                policy.allowed = policy
                    .allowed
                    .iter()
                    .map(|s| skill_name.get(s).cloned().unwrap_or_else(|| s.clone()))
                    .collect();
                policy.allowed.sort();
                policy.allowed.dedup();
                if policy != org_core::skills::AgentSkillPolicy::default() {
                    self.store
                        .update_agent_skill_policy(actor, &id, |_| policy)?;
                }
                agent_id.insert(a.key.clone(), id);
            }
            if rest.len() == pending.len() {
                // `check` refuses loops, so this can't happen; never spin.
                return Err(OrgError::invalid("reporting lines don't resolve"));
            }
            pending = rest;
        }
        if !orphaned.is_empty() {
            notes.push(format!(
                "{} now report to the Board: their manager wasn't imported",
                orphaned.join(", ")
            ));
        }

        // Goals, parents first.
        let mut goal_id: HashMap<String, Id> = HashMap::new();
        let mut pending: Vec<&PkgGoal> = pkg.goals.iter().collect();
        while !pending.is_empty() {
            let before = pending.len();
            let mut rest = Vec::new();
            for g in pending {
                if g.parent.as_ref().is_some_and(|p| !goal_id.contains_key(p)) {
                    rest.push(g);
                    continue;
                }
                let new = NewGoal {
                    org_id: org_id.clone(),
                    title: g.title.trim().into(),
                    description: g.description.clone(),
                    level: g.level,
                    parent_id: g.parent.as_ref().and_then(|p| goal_id.get(p).cloned()),
                    owner_agent_id: g.owner.as_ref().and_then(|o| agent_id.get(o).cloned()),
                    due_date: g.due_date,
                };
                let id = self
                    .store
                    .create_goal(actor, new)
                    .map_err(|e| OrgError::invalid(format!("goal {}: {e}", g.title)))?
                    .id;
                goal_id.insert(g.key.clone(), id);
            }
            if rest.len() == before {
                return Err(OrgError::invalid("goal parents don't resolve"));
            }
            pending = rest;
        }

        // Projects.
        let existing: HashMap<String, Id> = self
            .store
            .projects(org_id)?
            .into_iter()
            .map(|p| (p.name.trim().to_lowercase(), p.id))
            .collect();
        let mut project_id: HashMap<String, Id> = HashMap::new();
        for p in &pkg.projects {
            let name = match action("project", &p.key) {
                ItemAction::Skip => {
                    if let Some(id) = existing.get(&p.name.trim().to_lowercase()) {
                        project_id.insert(p.key.clone(), id.clone());
                    }
                    continue;
                }
                ItemAction::Rename { to } => to,
                ItemAction::Create => p.name.trim().into(),
            };
            let new = NewProject {
                org_id: org_id.clone(),
                name: name.clone(),
                description: p.description.clone(),
                goal_id: p.goal.as_ref().and_then(|g| goal_id.get(g).cloned()),
                lead_agent_id: p.lead.as_ref().and_then(|a| agent_id.get(a).cloned()),
                repo_path: None,
                instructions: p.instructions.clone(),
                target_date: p.target_date,
            };
            let id = self
                .store
                .create_project(actor, new)
                .map_err(|e| OrgError::invalid(format!("project {name}: {e}")))?
                .id;
            project_id.insert(p.key.clone(), id);
        }

        // Routines, schedules off.
        for r in &pkg.routines {
            let def = RoutineDef {
                title: r.title.clone(),
                description: r.description.clone(),
                assignee_agent_id: r.assignee.as_ref().and_then(|a| agent_id.get(a).cloned()),
                project_id: r.project.as_ref().and_then(|p| project_id.get(p).cloned()),
                goal_id: r.goal.as_ref().and_then(|g| goal_id.get(g).cloned()),
                priority: r.priority,
                concurrency_policy: r.concurrency_policy,
                catch_up_policy: r.catch_up_policy,
                variables: r.variables.clone(),
                folder: r.folder.clone(),
            };
            let routine = self
                .store
                .create_routine(actor, org_id, def)
                .map_err(|e| OrgError::invalid(format!("routine {}: {e}", r.title)))?;
            for t in &r.triggers {
                let had: BTreeSet<Id> = self
                    .store
                    .routine(&routine.id)?
                    .triggers
                    .into_iter()
                    .map(|t| t.id)
                    .collect();
                match self.store.add_routine_trigger(
                    actor,
                    &routine.id,
                    t.recurrence.clone(),
                    t.label.as_deref(),
                ) {
                    Ok(updated) => {
                        for added in updated.triggers.iter().filter(|t| !had.contains(&t.id)) {
                            self.store.update_routine_trigger(
                                actor,
                                &added.id,
                                Some(false),
                                None,
                            )?;
                        }
                    }
                    Err(e) => notes.push(format!("A schedule on {} wasn't kept: {e}", r.title)),
                }
            }
        }
        Ok((notes, agent_id))
    }
}
