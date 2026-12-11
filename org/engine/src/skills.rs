//! The skills an org's agents can use (features `skills/discovery`,
//! `skills/policy`).
//!
//! Three places a run can get skills from: the org's **library** (imported copies,
//! delivered through `--add-dir`), the agent's **account** (`~/.claude/skills`) and
//! the task's **repository** (`.claude/skills`, already in its worktree). A limited
//! agent gets `--disallowedTools Skill(<name>)` for everything else that's known,
//! including what the CLI reported last time (plugins, built-ins).
//!
//! Limits, checked live on Claude Code 2.1.316: the block is on loading the skill
//! as a skill. It doesn't stop an agent reading a skill's file as an ordinary file.
//! A prompt that is literally `/name` also skips it, so Kite's prompts always
//! open with context. A skill's scripts run under the same policy gate as any command.
//!
//! Importing copies the folder and never follows it again. Symlinks are refused, so
//! a skill can't pull in files from elsewhere on this Mac.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use agent_skills::{Skill, SkillScope};
use org_core::skills::{inspect, AgentSkillMode, AgentSkillPolicy, Inspection};
use org_core::{Actor, Agent, AgentStatus, Id, OrgError, Result};
use org_store::skills::{LibrarySkill, NewLibrarySkill};
use serde::Serialize;

use crate::ports::RunSkills;
use crate::Engine;

/// Where a skill in the catalog comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillSource {
    /// Imported into the org's library.
    Library,
    /// From an agent's Claude Code account (`~/.claude/skills`).
    Account,
    /// From a repository this org works in (`.claude/skills`).
    Repository,
}

/// One skill the org's agents can use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSkill {
    pub name: String,
    pub description: Option<String>,
    pub body: String,
    pub source: SkillSource,
    /// Where it lives on this Mac.
    pub path: Option<String>,
    /// Set for library skills (what Remove takes).
    pub library_id: Option<Id>,
    pub has_scripts: bool,
    /// Agents allowed to use it.
    pub enabled_for: Vec<Id>,
}

/// A skill on this Mac the org doesn't use yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredSkill {
    pub name: String,
    pub description: Option<String>,
    /// The skill's folder, which is what Import takes.
    pub folder: String,
    /// Where it was found, like a project's name.
    pub found_in: String,
}

/// An agent and its skill rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogAgent {
    pub id: Id,
    pub name: String,
    pub policy: AgentSkillPolicy,
}

/// Everything the Skills page and an agent's Skills tab draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillCatalog {
    pub installed: Vec<CatalogSkill>,
    pub discover: Vec<DiscoveredSkill>,
    pub agents: Vec<CatalogAgent>,
}

pub(crate) fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf, u64)>) -> Result<()> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| OrgError::invalid(format!("Couldn't read {}: {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| OrgError::invalid(e.to_string()))?;
        let path = entry.path();
        // `symlink_metadata`, not `metadata`: a link must be seen as a link.
        let meta =
            std::fs::symlink_metadata(&path).map_err(|e| OrgError::invalid(e.to_string()))?;
        let rel = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        if meta.file_type().is_symlink() {
            return Err(OrgError::invalid(format!(
                "Kite won't import this skill: {rel} is a symbolic link"
            )));
        }
        if rel == ".git" || entry.file_name() == ".DS_Store" {
            continue;
        }
        if meta.is_dir() {
            walk(&path, base, out)?;
        } else {
            out.push((rel, path, meta.len()));
            if out.len() > org_core::skills::MAX_SKILL_FILES {
                return Err(OrgError::invalid(format!(
                    "This skill has more than {} files",
                    org_core::skills::MAX_SKILL_FILES
                )));
            }
        }
    }
    Ok(())
}

fn copy_files(files: &[(String, PathBuf, u64)], to: &Path) -> std::io::Result<()> {
    for (rel, from, _) in files {
        let dest = to.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, dest)?;
    }
    Ok(())
}

impl Engine {
    pub(crate) fn skills_root(&self) -> Result<&PathBuf> {
        self.config
            .skills_dir
            .as_ref()
            .ok_or_else(|| OrgError::invalid("The skill library isn't available here"))
    }

    pub(crate) fn library_dir(&self, org_id: &str, name: &str) -> Result<PathBuf> {
        Ok(self.skills_root()?.join("lib").join(org_id).join(name))
    }

    /// `.claude/skills` of every repository this org works in.
    fn repo_skills(&self, org_id: &str) -> Result<Vec<Skill>> {
        let mut repos: BTreeSet<PathBuf> = self
            .store
            .projects(org_id)?
            .into_iter()
            .filter_map(|p| p.repo_path.map(PathBuf::from))
            .collect();
        repos.extend(self.store.org(org_id)?.repo_path.map(PathBuf::from));
        Ok(repos
            .iter()
            .flat_map(|r| agent_skills::list(&agent_skills::project_dir(r), SkillScope::Project))
            .collect())
    }

    fn known_names(&self, org_id: &str, agents: &[Agent]) -> Result<Vec<String>> {
        let mut names: BTreeSet<String> = self
            .store
            .library_skills(org_id)?
            .into_iter()
            .map(|s| s.name)
            .collect();
        names.extend(self.repo_skills(org_id)?.into_iter().map(|s| s.name));
        for a in agents {
            names.extend(self.executor.account_skills(a).into_iter().map(|s| s.name));
        }
        Ok(names.into_iter().collect())
    }

    /// The Skills page: what agents can use, who may use each, and what else is on this Mac.
    pub fn skill_catalog(&self, org_id: &Id) -> Result<SkillCatalog> {
        let agents: Vec<Agent> = self
            .store
            .agents(org_id)?
            .into_iter()
            .filter(|a| a.status != AgentStatus::Terminated)
            .collect();
        let catalog_agents: Vec<CatalogAgent> = agents
            .iter()
            .map(|a| {
                Ok(CatalogAgent {
                    id: a.id.clone(),
                    name: a.name.clone(),
                    policy: self.store.agent_skill_policy(&a.id)?,
                })
            })
            .collect::<Result<_>>()?;

        // The first source of a name wins: library, then repository, then account.
        let mut installed: BTreeMap<String, CatalogSkill> = BTreeMap::new();
        for s in self.store.library_skills(org_id)? {
            let path = self
                .library_dir(org_id, &s.name)
                .ok()
                .map(|p| p.display().to_string());
            installed.insert(
                s.name.clone(),
                CatalogSkill {
                    name: s.name,
                    description: s.description,
                    body: s.body,
                    source: SkillSource::Library,
                    path,
                    library_id: Some(s.id),
                    has_scripts: s.has_scripts,
                    enabled_for: Vec::new(),
                },
            );
        }
        let add = |map: &mut BTreeMap<String, CatalogSkill>, s: Skill, source: SkillSource| {
            map.entry(s.name.clone()).or_insert(CatalogSkill {
                name: s.name,
                description: s.description,
                body: s.body,
                source,
                path: s.path,
                library_id: None,
                has_scripts: false,
                enabled_for: Vec::new(),
            });
        };
        for s in self.repo_skills(org_id)? {
            add(&mut installed, s, SkillSource::Repository);
        }
        for a in &agents {
            for s in self.executor.account_skills(a) {
                add(&mut installed, s, SkillSource::Account);
            }
        }
        for skill in installed.values_mut() {
            skill.enabled_for = catalog_agents
                .iter()
                .filter(|a| a.policy.allows(&skill.name))
                .map(|a| a.id.clone())
                .collect();
        }

        let mut discover: BTreeMap<(String, String), DiscoveredSkill> = BTreeMap::new();
        for (found_in, skills) in self.executor.other_skill_sources() {
            for s in skills {
                if installed.contains_key(&s.name) {
                    continue;
                }
                let Some(folder) = s
                    .path
                    .as_deref()
                    .and_then(|p| Path::new(p).parent())
                    .map(|p| p.display().to_string())
                else {
                    continue;
                };
                discover
                    .entry((s.name.clone(), folder.clone()))
                    .or_insert(DiscoveredSkill {
                        name: s.name,
                        description: s.description,
                        folder,
                        found_in: found_in.clone(),
                    });
            }
        }
        Ok(SkillCatalog {
            installed: installed.into_values().collect(),
            discover: discover.into_values().collect(),
            agents: catalog_agents,
        })
    }

    /// Copy a skill folder into the org's library. It must hold a `SKILL.md`, and
    /// unsafe content or symbolic links anywhere in it refuse the whole import.
    pub fn import_skill(&self, actor: &Actor, org_id: &Id, folder: &Path) -> Result<LibrarySkill> {
        // Permission first: nothing is copied for someone who can't import.
        if !matches!(actor, Actor::Board(_)) {
            return Err(OrgError::forbidden(
                "Only the Board can change the skill library and who may use it",
            ));
        }
        let content = std::fs::read_to_string(folder.join("SKILL.md"))
            .map_err(|_| OrgError::invalid("That folder has no SKILL.md"))?;
        let (name, description, body) = agent_skills::parse(&content);
        let fallback = folder.file_name().map(|n| n.to_string_lossy().to_string());
        let name = name
            .or(fallback)
            .ok_or_else(|| OrgError::invalid("That skill has no name"))?;
        agent_skills::validate_name(&name).map_err(OrgError::invalid)?;

        let mut files = Vec::new();
        walk(folder, folder, &mut files)?;
        let total: u64 = files.iter().map(|f| f.2).sum();
        if total > org_core::skills::MAX_SKILL_BYTES {
            return Err(OrgError::invalid("This skill is larger than 5 MB"));
        }
        let texts: Vec<Option<String>> = files
            .iter()
            .map(|(_, p, _)| std::fs::read_to_string(p).ok())
            .collect();
        let inspection: Inspection = inspect(
            files
                .iter()
                .zip(&texts)
                .map(|((rel, _, size), t)| (rel.as_str(), *size, t.as_deref())),
        )?;

        let dest = self.library_dir(org_id, &name)?;
        if self
            .store
            .library_skills(org_id)?
            .iter()
            .any(|s| s.name == name)
        {
            return Err(OrgError::conflict(
                format!("The library already has a skill called {name}"),
                None,
            ));
        }
        let _ = std::fs::remove_dir_all(&dest);
        copy_files(&files, &dest)
            .map_err(|e| OrgError::storage(format!("Couldn't copy the skill: {e}")))?;
        let id = uuid::Uuid::new_v4().to_string();
        let source_path = folder.display().to_string();
        let added = self.store.add_library_skill(
            actor,
            NewLibrarySkill {
                id: &id,
                org_id,
                name: &name,
                description: description.as_deref(),
                body: &body,
                source_path: &source_path,
                inspection: &inspection,
            },
        );
        if added.is_err() {
            let _ = std::fs::remove_dir_all(&dest);
        }
        added
    }

    /// Remove a library skill: its record, every selection of it, and its files.
    pub fn remove_skill(&self, actor: &Actor, skill_id: &Id) -> Result<()> {
        let skill = self.store.remove_library_skill(actor, skill_id)?;
        if let Ok(dir) = self.library_dir(&skill.org_id, &skill.name) {
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                tracing::warn!(target: "kite::org", "couldn't remove a skill's files: {e}");
            }
        }
        Ok(())
    }

    /// Set whether an agent can use everything or only its selected skills.
    pub fn set_agent_skill_mode(
        &self,
        actor: &Actor,
        agent_id: &Id,
        mode: AgentSkillMode,
    ) -> Result<AgentSkillPolicy> {
        let agent = self.store.agent(agent_id)?;
        let known = self.known_names(&agent.org_id, std::slice::from_ref(&agent))?;
        self.store
            .update_agent_skill_policy(actor, agent_id, |p| p.with_mode(mode, &known))
    }

    /// Turn one skill on or off for an agent. Applies from its next run.
    pub fn set_agent_skill_enabled(
        &self,
        actor: &Actor,
        agent_id: &Id,
        skill: &str,
        enabled: bool,
    ) -> Result<AgentSkillPolicy> {
        let agent = self.store.agent(agent_id)?;
        let known = self.known_names(&agent.org_id, std::slice::from_ref(&agent))?;
        self.store
            .update_agent_skill_policy(actor, agent_id, |p| p.with_skill(skill, enabled, &known))
    }

    fn run_skills_dir(&self, run_id: &str) -> Option<PathBuf> {
        self.config
            .skills_dir
            .as_ref()
            .map(|d| d.join("runs").join(run_id))
    }

    /// What this run gets: allowed library skills copied to a folder of its own
    /// (so it can't change the library), and a block on everything else known.
    /// A Skill Studio test (`tested` = the skill's name and the saved version's
    /// text files) also gets that skill, whatever the agent's rule, with the
    /// version's text written over the library copy, so the run tests exactly
    /// what was saved.
    pub(crate) fn prepare_run_skills(
        &self,
        agent: &Agent,
        run_id: &str,
        tested: Option<(&str, &[org_core::skill_studio::SkillFile])>,
    ) -> std::result::Result<(RunSkills, AgentSkillPolicy), String> {
        // Codex has no `.claude/skills` loader and no `Skill(...)` rules. Fail
        // closed rather than promise skills the run cannot load: no skill
        // folders are added, and the prompt says none are available.
        if agent.provider == "codex" {
            return Ok((
                RunSkills::default(),
                AgentSkillPolicy {
                    mode: AgentSkillMode::Only,
                    allowed: Vec::new(),
                },
            ));
        }
        let mut policy = self
            .store
            .agent_skill_policy(&agent.id)
            .map_err(|e| e.to_string())?;
        let library = self
            .store
            .library_skills(&agent.org_id)
            .map_err(|e| e.to_string())?;
        if let Some((name, _)) = tested {
            let known: Vec<String> = library.iter().map(|s| s.name.clone()).collect();
            policy = policy.with_skill(name, true, &known);
        }
        let mut skills = RunSkills::default();
        let allowed: Vec<&LibrarySkill> =
            library.iter().filter(|s| policy.allows(&s.name)).collect();
        if let (false, Some(root)) = (allowed.is_empty(), self.run_skills_dir(run_id)) {
            for s in allowed {
                let from = self
                    .library_dir(&agent.org_id, &s.name)
                    .map_err(|e| e.to_string())?;
                let mut files = Vec::new();
                walk(&from, &from, &mut files).map_err(|e| e.to_string())?;
                copy_files(&files, &root.join(".claude/skills").join(&s.name))
                    .map_err(|e| format!("Couldn't prepare the skill {}: {e}", s.name))?;
            }
            if let Some((name, files)) = tested {
                let dest = root.join(".claude/skills").join(name);
                for f in files {
                    let p = dest.join(&f.path);
                    std::fs::create_dir_all(p.parent().unwrap_or(&dest))
                        .and_then(|_| std::fs::write(&p, &f.text))
                        .map_err(|e| format!("Couldn't prepare the tested skill: {e}"))?;
                }
            }
            skills.add_dirs.push(root);
        }
        if policy.mode == AgentSkillMode::Only {
            let mut known = self
                .known_names(&agent.org_id, std::slice::from_ref(agent))
                .map_err(|e| e.to_string())?;
            known.extend(self.executor.cli_reported_skills(agent));
            skills.disallowed_tools = policy
                .denied(known.iter().map(String::as_str))
                .into_iter()
                .map(|n| format!("Skill({n})"))
                .collect();
        }
        Ok((skills, policy))
    }

    pub(crate) fn clean_run_skills(&self, run_id: &str) {
        if let Some(dir) = self.run_skills_dir(run_id) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
