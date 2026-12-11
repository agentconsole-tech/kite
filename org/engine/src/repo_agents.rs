//! Repo agents: craft an agent for one repository inside a project, and keep
//! its repo knowledge. Rules and wording are `org_core::repo_agents`, rows are
//! `org_store::repo_agents`; Kite-native (no V1 org equivalent).
//!
//! What this adds, without changing ordinary agents:
//! - [`Engine::project_repos`] lists the repositories really found in a
//!   project's folder (`codegraph_workspace::discover_repos`) with who owns each.
//! - [`Engine::create_repo_agent`] hires the agent bound to one of them, can
//!   start its study task and resume it.
//! - `Engine::repo_for` (in `lib.rs`) makes a repo agent's
//!   task worktree from its own repository when the task is in its project or
//!   has none, so it never edits a sibling repository.
//! - `Engine::repo_prompt_block` adds the repository and its knowledge to
//!   the agent's prompt; the `repo_knowledge_read` / `repo_knowledge_write`
//!   tools (in `tools.rs`) let the agent keep it.

use std::path::{Path, PathBuf};
use std::process::Command;

use org_core::repo_agents as rules;
use org_core::{Actor, Agent, AgentRole, AgentStatus, Id, OrgError, Project, Result, Task, Timestamp};
use org_store::agents::NewAgent;
use org_store::repo_agents::RepoAgent;
use org_store::tasks::NewTask;
use serde::{Deserialize, Serialize};

use crate::{Engine, OrgEvent};

/// One repository found in a project's folder, and the repo agent that owns it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRepo {
    /// Path relative to the project folder (`.` = the folder itself).
    pub repo: String,
    /// Short name to show (last folder, or the project's name for `.`).
    pub label: String,
    /// Absolute path on this Mac.
    pub path: String,
    /// The owning repo agent, if one is bound and not terminated.
    pub owner: Option<RepoOwner>,
}

/// The agent that owns a repository, as the repo list shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoOwner {
    pub agent_id: Id,
    pub name: String,
    pub status: AgentStatus,
}

/// A project's repositories, ready to list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRepos {
    pub project_id: Id,
    pub project_name: String,
    /// The project's folder, or `None` when it has none (then `repos` is empty).
    pub folder: Option<String>,
    pub repos: Vec<ProjectRepo>,
    /// Why there's nothing to list, worded for the Board.
    pub note: Option<String>,
}

/// What the Board fills in to craft a repo agent.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRepoAgent {
    pub org_id: Id,
    pub project_id: Id,
    /// A `repo` from [`Engine::project_repos`].
    pub repo: String,
    pub name: String,
    #[serde(default)]
    pub title: Option<String>,
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub autonomy: Option<u8>,
    #[serde(default)]
    pub reports_to: Option<Id>,
    /// What this agent is especially for, added to its capabilities line.
    #[serde(default)]
    pub focus: Option<String>,
    /// Extra standing instructions, after Kite's repo-agent instructions.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Create the study task (read the repo, write the first knowledge).
    #[serde(default)]
    pub study: bool,
    /// Resume the agent right away (new agents start paused).
    #[serde(default)]
    pub start: bool,
}

/// A repo agent, ready to show on its page.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoAgentView {
    pub agent_id: Id,
    pub agent_name: String,
    pub project_id: Id,
    pub project_name: String,
    pub repo: String,
    pub label: String,
    /// Absolute repository path, when the project still has a folder.
    pub path: Option<String>,
    /// False when the folder is gone or isn't a git repository any more.
    pub present: bool,
    pub knowledge: String,
    pub knowledge_chars: usize,
    pub knowledge_limit: usize,
    pub knowledge_commit: Option<String>,
    pub knowledge_updated_at: Option<Timestamp>,
    /// "the agent" or "the Board", for "Last written by …".
    pub knowledge_updated_by: Option<String>,
    /// Commits on the repository's HEAD since the knowledge was written.
    pub commits_since: Option<u32>,
    /// The study task created with the agent (only on create / re-study).
    pub study_task_id: Option<Id>,
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Commits on HEAD after `since` (none when either is unknown).
fn commits_since(dir: &Path, since: Option<&str>) -> Option<u32> {
    let since = since?;
    if since.starts_with('-') || since.is_empty() {
        return None;
    }
    git_out(dir, &["rev-list", "--count", &format!("{since}..HEAD")])?.parse().ok()
}

/// The repository's absolute folder for a binding.
fn repo_dir(project: &Project, repo: &str) -> Option<PathBuf> {
    let base = PathBuf::from(project.repo_path.as_deref()?);
    Some(if repo == "." { base } else { base.join(repo) })
}

impl Engine {
    /// The repositories in a project's folder, root first, with each one's
    /// repo agent. A folder that is one repository lists `.` only.
    pub fn project_repos(&self, project_id: &Id) -> Result<ProjectRepos> {
        let project = self.store.project(project_id)?;
        let Some(folder) = project.repo_path.clone() else {
            return Ok(ProjectRepos {
                project_id: project.id,
                project_name: project.name,
                folder: None,
                repos: vec![],
                note: Some("This project has no folder. Set its repository first.".into()),
            });
        };
        let owners = self.store.repo_agents(&project.org_id)?;
        let agents = self.store.agents(&project.org_id)?;
        let found = codegraph_workspace::discover_repos(Path::new(&folder));
        let repos: Vec<ProjectRepo> = found
            .into_iter()
            .map(|r| {
                let repo = r.relative.clone();
                let owner = owners
                    .iter()
                    .filter(|o| o.project_id == project.id && o.repo == repo)
                    .filter_map(|o| agents.iter().find(|a| a.id == o.agent_id))
                    .find(|a| a.status != AgentStatus::Terminated)
                    .map(|a| RepoOwner { agent_id: a.id.clone(), name: a.name.clone(), status: a.status });
                ProjectRepo {
                    label: rules::repo_label(&repo, &project.name).to_string(),
                    path: r.root.to_string_lossy().to_string(),
                    repo,
                    owner,
                }
            })
            .collect();
        let note = repos
            .is_empty()
            .then(|| format!("No git repositories found in {folder}."));
        Ok(ProjectRepos {
            project_id: project.id,
            project_name: project.name,
            folder: Some(folder),
            repos,
            note,
        })
    }

    /// Craft a repo agent (Board only): the repository must be one
    /// [`Engine::project_repos`] finds now. Hires and binds in one
    /// transaction (starts paused), then optionally creates the study task and
    /// resumes the agent.
    pub fn create_repo_agent(&self, actor: &Actor, input: CreateRepoAgent) -> Result<RepoAgentView> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board creates repo agents"));
        }
        let repo = rules::check_repo_path(&input.repo)?;
        let listed = self.project_repos(&input.project_id)?;
        if !listed.repos.iter().any(|r| r.repo == repo) {
            return Err(OrgError::invalid(format!(
                "`{repo}` isn't a git repository in {}",
                listed.project_name
            )));
        }
        let label = rules::repo_label(&repo, &listed.project_name).to_string();
        let new = NewAgent {
            org_id: input.org_id.clone(),
            name: input.name,
            role: AgentRole::Engineer,
            title: input
                .title
                .filter(|t| !t.trim().is_empty())
                .or_else(|| Some(format!("{label} engineer"))),
            icon: None,
            reports_to: input.reports_to,
            capabilities: Some(rules::capabilities(&label, &listed.project_name, input.focus.as_deref())),
            provider: input.provider,
            account_id: None,
            model: input.model,
            effort: input.effort,
            instructions: rules::instructions(&label, &listed.project_name, input.instructions.as_deref()),
            autonomy: input.autonomy,
            built_in: false,
        };
        let (hired, _) = self.store.create_repo_agent(actor, new, &input.project_id, &repo)?;
        let agent_id = hired.agent.id.clone();
        self.emit(OrgEvent::Agent(agent_id.clone()));
        self.emit(OrgEvent::Org(input.org_id.clone()));
        let study_task_id = if input.study {
            Some(self.study_repo(actor, &agent_id)?.id)
        } else {
            None
        };
        if input.start && hired.approval_id.is_none() {
            self.resume_agent(actor, &agent_id)?;
        }
        let mut view = self
            .repo_agent_view(&agent_id)?
            .ok_or_else(|| OrgError::not_found("Repo agent"))?;
        view.study_task_id = study_task_id;
        Ok(view)
    }

    /// The agent's repository, knowledge and staleness; `None` for an ordinary agent.
    pub fn repo_agent_view(&self, agent_id: &Id) -> Result<Option<RepoAgentView>> {
        let Some(row) = self.store.repo_agent(agent_id)? else {
            return Ok(None);
        };
        let agent = self.store.agent(agent_id)?;
        let project = self.store.project(&row.project_id)?;
        Ok(Some(self.view_of(&agent, &project, row)))
    }

    fn view_of(&self, agent: &Agent, project: &Project, row: RepoAgent) -> RepoAgentView {
        let dir = repo_dir(project, &row.repo);
        let present = dir.as_ref().is_some_and(|d| d.join(".git").exists());
        let since = dir
            .as_deref()
            .filter(|_| present)
            .and_then(|d| commits_since(d, row.knowledge_commit.as_deref()));
        RepoAgentView {
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            label: rules::repo_label(&row.repo, &project.name).to_string(),
            repo: row.repo,
            path: dir.map(|d| d.to_string_lossy().to_string()),
            present,
            knowledge_chars: row.knowledge.chars().count(),
            knowledge_limit: rules::MAX_KNOWLEDGE_CHARS,
            knowledge: row.knowledge,
            knowledge_commit: row.knowledge_commit,
            knowledge_updated_at: row.knowledge_updated_at,
            knowledge_updated_by: row.knowledge_updated_by.map(|a| match a {
                Actor::Board(_) => "the Board".to_string(),
                Actor::Agent(_) => agent.name.clone(),
                Actor::System => "Kite".to_string(),
            }),
            commits_since: since,
            study_task_id: None,
        }
    }

    /// Save the agent's repo knowledge as the Board or as the agent itself,
    /// stamped with the repository's current commit.
    pub fn save_repo_knowledge(&self, actor: &Actor, agent_id: &Id, body: &str) -> Result<RepoAgentView> {
        let row = self
            .store
            .repo_agent(agent_id)?
            .ok_or_else(|| {
                OrgError::invalid("This agent isn't a repo agent; use note_write for running notes")
            })?;
        let project = self.store.project(&row.project_id)?;
        let head = repo_dir(&project, &row.repo)
            .and_then(|d| git_out(&d, &["rev-parse", "--verify", "-q", "HEAD"]));
        self.store.set_repo_knowledge(actor, agent_id, body, head.as_deref())?;
        self.emit(OrgEvent::Agent(agent_id.clone()));
        self.mirror_memory(agent_id);
        self.repo_agent_view(agent_id)?
            .ok_or_else(|| OrgError::not_found("Repo agent"))
    }

    /// Give the agent its study task (Board only): read the repository, change
    /// nothing, write the knowledge. A re-study when knowledge exists asks it to
    /// read what changed since. The task is ordinary work in the agent's project.
    pub fn study_repo(&self, actor: &Actor, agent_id: &Id) -> Result<Task> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board starts a study"));
        }
        let row = self
            .store
            .repo_agent(agent_id)?
            .ok_or_else(|| OrgError::invalid("This agent isn't a repo agent"))?;
        let project = self.store.project(&row.project_id)?;
        let label = rules::repo_label(&row.repo, &project.name);
        let (title, description) = rules::study_task(label, !row.knowledge.trim().is_empty());
        let created = self.store.create_task(
            actor,
            NewTask {
                org_id: row.org_id.clone(),
                title,
                description: Some(description),
                project_id: Some(row.project_id.clone()),
                assignee_agent_id: Some(agent_id.clone()),
                ..Default::default()
            },
        )?;
        self.emit(OrgEvent::Task(created.task.id.clone()));
        self.poke();
        Ok(created.task)
    }

    /// The repository a repo agent's task runs in: its own, when the task is
    /// in the agent's project or has no project. `None` means "not a repo
    /// agent's task", so the ordinary project / company rule applies.
    pub(crate) fn repo_agent_dir(&self, task: &Task) -> Result<Option<PathBuf>> {
        let Some(agent_id) = task.assignee_agent_id.as_deref() else {
            return Ok(None);
        };
        let Some(row) = self.store.repo_agent(agent_id)? else {
            return Ok(None);
        };
        if task.project_id.as_deref().is_some_and(|p| p != row.project_id) {
            return Ok(None);
        }
        let project = self.store.project(&row.project_id)?;
        Ok(repo_dir(&project, &row.repo))
    }

    /// The prompt block for a repo agent (its repository, knowledge and how
    /// stale it is); `None` for an ordinary agent.
    pub(crate) fn repo_prompt_block(&self, agent: &Agent) -> Result<Option<String>> {
        let Some(view) = self.repo_agent_view(&agent.id)? else {
            return Ok(None);
        };
        Ok(Some(rules::knowledge_block(
            &view.label,
            &view.project_name,
            Some(view.knowledge.as_str()),
            view.commits_since,
        )))
    }
}
