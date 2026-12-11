//! The org's skill library and each agent's skill rule (tables `company_skills`,
//! `company_skill_policies`; features `skills/discovery`, `skills/policy`).
//! Rows only: the files live under the engine's skills folder, and the rules
//! are `org_core::skills`.
//!
//! Removing a skill also drops it from every agent's selected list, in the
//! same transaction, so a name can't come back with old access if it's reimported.

use org_core::skills::{AgentSkillMode, AgentSkillPolicy, Inspection};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::OrgStore;

fn board_only(actor: &Actor) -> Result<()> {
    match actor {
        Actor::Board(_) => Ok(()),
        _ => Err(OrgError::forbidden(
            "Only the Board can change the skill library and who may use it",
        )),
    }
}

/// A skill imported into the org's library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySkill {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    pub description: Option<String>,
    /// The instructions, for reading before relying on it.
    pub body: String,
    /// The folder it was copied from (it isn't followed afterwards).
    pub source_path: String,
    pub file_count: i64,
    pub byte_size: i64,
    pub has_scripts: bool,
    pub created_at: Timestamp,
    /// The newest saved version (0 = none yet: imported before Skill Studio).
    pub current_version: i64,
    /// When it was last saved in Studio.
    pub updated_at: Option<Timestamp>,
}

/// What importing a skill records.
pub struct NewLibrarySkill<'a> {
    pub id: &'a str,
    pub org_id: &'a str,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub body: &'a str,
    pub source_path: &'a str,
    pub inspection: &'a Inspection,
}

pub(crate) fn row_to_skill(r: &Row<'_>) -> rusqlite::Result<LibrarySkill> {
    Ok(LibrarySkill {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        name: r.get("name")?,
        description: r.get("description")?,
        body: r.get("body")?,
        source_path: r.get("source_path")?,
        file_count: r.get("file_count")?,
        byte_size: r.get("byte_size")?,
        has_scripts: sql::get_bool(r, "has_scripts")?,
        created_at: sql::get_ts(r, "created_at")?,
        current_version: r.get("current_version")?,
        updated_at: sql::get_ts_opt(r, "updated_at")?,
    })
}

fn load_policy(c: &Connection, agent_id: &str) -> Result<AgentSkillPolicy> {
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT mode, allowed FROM agent_skill_policies WHERE agent_id = ?1",
            [agent_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(sql::err)?;
    let Some((mode, allowed)) = row else {
        return Ok(AgentSkillPolicy::default());
    };
    // A value this version can't read must not widen access: it becomes "nothing selected".
    let Some(mode) = AgentSkillMode::parse(&mode) else {
        return Ok(AgentSkillPolicy {
            mode: AgentSkillMode::Only,
            allowed: Vec::new(),
        });
    };
    Ok(AgentSkillPolicy {
        mode,
        allowed: serde_json::from_str(&allowed).unwrap_or_default(),
    })
}

impl OrgStore {
    /// The org's library, by name.
    pub fn library_skills(&self, org_id: &str) -> Result<Vec<LibrarySkill>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM org_skills WHERE org_id = ?1 ORDER BY name")
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_skill).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Record a skill whose files are already copied. A name is taken once per org.
    pub fn add_library_skill(
        &self,
        actor: &Actor,
        new: NewLibrarySkill<'_>,
    ) -> Result<LibrarySkill> {
        board_only(actor)?;
        self.write(|tx, now| {
            load_org(tx, new.org_id)?;
            tx.execute(
                "INSERT INTO org_skills (id, org_id, name, description, body, source_path, file_count, byte_size, has_scripts, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![new.id, new.org_id, new.name, new.description, new.body, new.source_path, new.inspection.file_count as i64, new.inspection.byte_size as i64, new.inspection.has_scripts, sql::ts(now)],
            )
            .map_err(|e| match &e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => OrgError::conflict(format!("The library already has a skill called {}", new.name), None),
                _ => sql::err(e),
            })?;
            ledger::record(tx, now, Entry::new(new.org_id, actor, "skill.imported", "skill", new.id).details(json!({ "name": new.name, "source": new.source_path, "hasScripts": new.inspection.has_scripts })))?;
            tx.query_row("SELECT * FROM org_skills WHERE id = ?1", [new.id], row_to_skill).map_err(sql::err)
        })
    }

    /// Remove a library skill and every agent's selection of it. Returns the
    /// record, so the caller can remove its files.
    pub fn remove_library_skill(&self, actor: &Actor, skill_id: &Id) -> Result<LibrarySkill> {
        board_only(actor)?;
        self.write(|tx, now| {
            let skill = tx.query_row("SELECT * FROM org_skills WHERE id = ?1", [skill_id], row_to_skill).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Skill"))?;
            tx.execute("DELETE FROM org_skills WHERE id = ?1", [skill_id]).map_err(sql::err)?;
            let holders: Vec<(String, String)> = {
                let mut stmt = tx.prepare("SELECT agent_id, allowed FROM agent_skill_policies WHERE org_id = ?1").map_err(sql::err)?;
                let rows = stmt.query_map([&skill.org_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            for (agent, allowed) in holders {
                let mut list: Vec<String> = serde_json::from_str(&allowed).unwrap_or_default();
                let before = list.len();
                list.retain(|n| n != &skill.name);
                if list.len() != before {
                    tx.execute("UPDATE agent_skill_policies SET allowed = ?2, updated_at = ?3 WHERE agent_id = ?1", params![agent, json!(list).to_string(), sql::ts(now)]).map_err(sql::err)?;
                }
            }
            ledger::record(tx, now, Entry::new(&skill.org_id, actor, "skill.removed", "skill", skill_id).details(json!({ "name": skill.name })))?;
            Ok(skill)
        })
    }

    /// An agent's rule; open if none was ever set.
    pub fn agent_skill_policy(&self, agent_id: &str) -> Result<AgentSkillPolicy> {
        self.read(|c| load_policy(c, agent_id))
    }

    /// Change an agent's rule by applying `change` to what's stored now, in one
    /// transaction. The Ledger shows what changed, only when something did.
    pub fn update_agent_skill_policy(
        &self,
        actor: &Actor,
        agent_id: &Id,
        change: impl FnOnce(AgentSkillPolicy) -> AgentSkillPolicy,
    ) -> Result<AgentSkillPolicy> {
        board_only(actor)?;
        self.write(|tx, now| {
            let agent = load_agent(tx, agent_id)?;
            let before = load_policy(tx, agent_id)?;
            let after = change(before.clone());
            if after == before {
                return Ok(after);
            }
            tx.execute(
                "INSERT INTO agent_skill_policies (agent_id, org_id, mode, allowed, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (agent_id) DO UPDATE SET mode = excluded.mode, allowed = excluded.allowed, updated_at = excluded.updated_at",
                params![agent_id, agent.org_id, after.mode.as_str(), json!(after.allowed).to_string(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&agent.org_id, actor, "agent.skill_policy_set", "agent", agent_id).agent(agent_id).details(json!({ "mode": after.mode, "allowed": after.allowed })))?;
            Ok(after)
        })
    }
}
