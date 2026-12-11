//! Repo agents (`repo_agents`, v60): an agent bound to one repository inside a
//! project, with its own repo knowledge. Rules and wording are
//! `org_core::repo_agents`; Kite-native (no V1 org equivalent).
//!
//! The binding is a row beside the agent: ordinary agents have none and nothing
//! about them changes. Creating a repo agent hires the agent and binds it in one
//! transaction, so a refused binding (another agent already owns the
//! repository) leaves no agent behind. Knowledge is replaced whole, capped, and
//! its Ledger entry records the size and commit, never the text.

use org_core::{repo_agents, Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use serde_json::json;

use crate::agents::{hire_in_tx, load_agent, Hired, NewAgent};
use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

/// One agent's repository binding and knowledge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoAgent {
    pub agent_id: Id,
    pub org_id: Id,
    pub project_id: Id,
    /// Path relative to the project folder; `.` = the project folder itself.
    pub repo: String,
    /// The agent's repo knowledge (Markdown); empty until it first writes it.
    pub knowledge: String,
    /// The repository's commit when the knowledge was last written.
    pub knowledge_commit: Option<String>,
    pub knowledge_updated_at: Option<Timestamp>,
    /// Who last wrote the knowledge (the agent, or the Board editing it).
    pub knowledge_updated_by: Option<Actor>,
    pub created_at: Timestamp,
}

const SELECT: &str = "SELECT agent_id, org_id, project_id, repo, knowledge, knowledge_commit, knowledge_updated_at, knowledge_updated_by_type, knowledge_updated_by_id, created_at FROM repo_agents";

fn row_to_repo_agent(r: &Row<'_>) -> rusqlite::Result<RepoAgent> {
    let by_type: Option<String> = r.get("knowledge_updated_by_type")?;
    let by_id: Option<String> = r.get("knowledge_updated_by_id")?;
    let by = match (by_type.as_deref(), by_id) {
        (Some("board"), Some(id)) => Some(Actor::Board(id)),
        (Some("agent"), Some(id)) => Some(Actor::Agent(id)),
        (Some("system"), _) => Some(Actor::System),
        _ => None,
    };
    Ok(RepoAgent {
        agent_id: r.get("agent_id")?,
        org_id: r.get("org_id")?,
        project_id: r.get("project_id")?,
        repo: r.get("repo")?,
        knowledge: r.get("knowledge")?,
        knowledge_commit: r.get("knowledge_commit")?,
        knowledge_updated_at: sql::get_ts_opt(r, "knowledge_updated_at")?,
        knowledge_updated_by: by,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn load(conn: &Connection, agent_id: &str) -> Result<Option<RepoAgent>> {
    conn.query_row(&format!("{SELECT} WHERE agent_id = ?1"), [agent_id], row_to_repo_agent)
        .optional()
        .map_err(sql::err)
}

impl OrgStore {
    /// Hire an agent and bind it to `repo` in `project_id`, in one transaction.
    /// Board only. The repository path must already be checked against the
    /// project folder by the caller (the engine lists what's really there);
    /// here it is normalized again, the project must be in the agent's company
    /// and no other agent may own the same repository. The agent starts paused
    /// like every Board hire. Writes `agent.created` and `repo_agent.bound`.
    pub fn create_repo_agent(
        &self,
        actor: &Actor,
        new: NewAgent,
        project_id: &Id,
        repo: &str,
    ) -> Result<(Hired, RepoAgent)> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board creates repo agents"));
        }
        let repo = repo_agents::check_repo_path(repo)?;
        self.write(|tx, now| {
            let project = crate::work::load_project(tx, project_id)?;
            if project.org_id != new.org_id {
                return Err(OrgError::not_found("Project"));
            }
            if project.repo_path.is_none() {
                return Err(OrgError::invalid(format!(
                    "{} has no folder yet. Set the project's repository first.",
                    project.name
                )));
            }
            let owner: Option<String> = tx
                .query_row(
                    "SELECT a.name FROM repo_agents r JOIN agents a ON a.id = r.agent_id
                     WHERE r.project_id = ?1 AND r.repo = ?2 AND a.status != 'terminated'",
                    params![project_id, repo],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?;
            if let Some(name) = owner {
                return Err(OrgError::conflict(
                    format!("{name} already owns this repository"),
                    Some(name),
                ));
            }
            // A terminated owner's row is replaced: the repository is free again.
            tx.execute(
                "DELETE FROM repo_agents WHERE project_id = ?1 AND repo = ?2",
                params![project_id, repo],
            )
            .map_err(sql::err)?;
            let hired = hire_in_tx(tx, now, actor, &new)?;
            tx.execute(
                "INSERT INTO repo_agents (agent_id, org_id, project_id, repo, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![hired.agent.id, new.org_id, project_id, repo, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&new.org_id, actor, "repo_agent.bound", "agent", &hired.agent.id)
                    .agent(&hired.agent.id)
                    .details(json!({ "projectId": project_id, "repo": repo })),
            )?;
            let row = load(tx, &hired.agent.id)?.ok_or_else(|| OrgError::not_found("Repo agent"))?;
            Ok((hired, row))
        })
    }

    /// The agent's repository binding, or `None` for an ordinary agent.
    pub fn repo_agent(&self, agent_id: &str) -> Result<Option<RepoAgent>> {
        self.read(|c| load(c, agent_id))
    }

    /// Every repo agent in a company (terminated ones included; callers filter).
    pub fn repo_agents(&self, org_id: &str) -> Result<Vec<RepoAgent>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!("{SELECT} WHERE org_id = ?1 ORDER BY project_id, repo"))
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([org_id], row_to_repo_agent)
                .map_err(sql::err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(sql::err)?;
            Ok(rows)
        })
    }

    /// Replace the agent's repo knowledge (the agent itself, or the Board).
    /// Capped by `org_core::repo_agents::clean_knowledge` (over the cap is an
    /// error). `commit` is the repository's head when it was written. Writes
    /// `repo_agent.knowledge_updated` with the size and commit, not the text.
    pub fn set_repo_knowledge(
        &self,
        actor: &Actor,
        agent_id: &Id,
        body: &str,
        commit: Option<&str>,
    ) -> Result<RepoAgent> {
        let body = repo_agents::clean_knowledge(body)?;
        match actor {
            Actor::Board(_) => {}
            Actor::Agent(id) if id == agent_id => {}
            _ => {
                return Err(OrgError::forbidden(
                    "Only the agent itself or the Board writes its repo knowledge",
                ))
            }
        }
        self.write(|tx, now| {
            let row = load(tx, agent_id)?.ok_or_else(|| {
                OrgError::invalid("This agent isn't a repo agent; use note_write for running notes")
            })?;
            let agent = load_agent(tx, agent_id)?;
            tx.execute(
                "UPDATE repo_agents SET knowledge = ?2, knowledge_commit = COALESCE(?3, knowledge_commit),
                     knowledge_updated_at = ?4, knowledge_updated_by_type = ?5, knowledge_updated_by_id = ?6
                 WHERE agent_id = ?1",
                params![agent_id, body, commit, sql::ts(now), actor.type_str(), actor.id_str()],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&row.org_id, actor, "repo_agent.knowledge_updated", "agent", agent_id)
                    .agent(&agent.id)
                    .details(json!({ "chars": body.chars().count(), "commit": commit, "repo": row.repo })),
            )?;
            load(tx, agent_id)?.ok_or_else(|| OrgError::not_found("Repo agent"))
        })
    }
}
