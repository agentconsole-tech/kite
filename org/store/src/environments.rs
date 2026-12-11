//! Execution environments and their assignments, store v40.
//! Rules (field checks, capabilities, probe reading, which one a run uses)
//! are `org_core::environments`. Every company has the implicit `local`
//! environment (no row); rows are added targets.
//! An agent or project can be bound to one; unbound means local.

use org_core::environments::{check_environment_target, EnvKind, ProbeResult, SshTarget};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::{sql, OrgStore};

/// A saved environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    pub kind: EnvKind,
    pub target: SshTarget,
    pub last_probe: Option<ProbeResult>,
    pub probed_at: Option<Timestamp>,
    /// Agents and projects bound to it, by name.
    pub assigned: Vec<String>,
    pub created_at: Timestamp,
}

/// Who a binding is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BindTarget {
    Agent,
    Project,
}

impl BindTarget {
    fn as_str(self) -> &'static str {
        match self {
            BindTarget::Agent => "agent",
            BindTarget::Project => "project",
        }
    }
}

fn row_to_env(r: &Row<'_>) -> rusqlite::Result<Environment> {
    let kind: String = r.get("kind")?;
    let target: String = r.get("target")?;
    let probe: Option<String> = r.get("last_probe")?;
    Ok(Environment {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        name: r.get("name")?,
        kind: EnvKind::parse(&kind).unwrap_or(EnvKind::Ssh),
        target: serde_json::from_str(&target).unwrap_or_default(),
        last_probe: probe.and_then(|p| serde_json::from_str(&p).ok()),
        probed_at: sql::get_ts_opt(r, "probed_at")?,
        assigned: Vec::new(),
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn assigned(c: &rusqlite::Connection, env_id: &str) -> Result<Vec<String>> {
    let mut stmt = c
        .prepare("SELECT COALESCE(a.name, p.name) FROM environment_bindings b LEFT JOIN agents a ON b.target_type = 'agent' AND a.id = b.target_id LEFT JOIN projects p ON b.target_type = 'project' AND p.id = b.target_id WHERE b.environment_id = ?1 ORDER BY 1")
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([env_id], |r| r.get::<_, Option<String>>(0))
        .map_err(sql::err)?;
    Ok(rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql::err)?
        .into_iter()
        .flatten()
        .collect())
}

fn load_env(c: &rusqlite::Connection, id: &str) -> Result<Environment> {
    let mut e = c
        .query_row("SELECT * FROM environments WHERE id = ?1", [id], row_to_env)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Environment"))?;
    e.assigned = assigned(c, id)?;
    Ok(e)
}

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden("Only the Board sets up environments"))
    }
}

impl OrgStore {
    /// Save an SSH environment (new, or replace one's name and target).
    pub fn save_environment(
        &self,
        actor: &Actor,
        org_id: &Id,
        id: Option<&Id>,
        name: &str,
        kind: EnvKind,
        target: &SshTarget,
    ) -> Result<Environment> {
        board_only(actor)?;
        let name: String = name.trim().chars().take(80).collect();
        if name.is_empty() || name.eq_ignore_ascii_case("local") {
            return Err(OrgError::invalid(
                "Name the environment (Local is taken by this Mac)",
            ));
        }
        let target = check_environment_target(kind, target)?;
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            let at = sql::ts(now);
            let t = json!(target).to_string();
            let unique = |e: rusqlite::Error| match &e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => OrgError::conflict("There's already an environment with that name", None),
                _ => sql::err(e),
            };
            let id = match id {
                Some(id) => {
                    // A changed target makes the old probe meaningless.
                    let n = tx.execute("UPDATE environments SET name = ?3, kind = ?4, target = ?5, last_probe = NULL, probed_at = NULL, updated_at = ?6 WHERE id = ?1 AND org_id = ?2", params![id, org_id, name, kind.as_str(), t, at]).map_err(unique)?;
                    if n == 0 {
                        return Err(OrgError::not_found("Environment"));
                    }
                    id.clone()
                }
                None => {
                    let id = sql::new_id();
                    tx.execute("INSERT INTO environments (id, org_id, name, kind, target, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)", params![id, org_id, name, kind.as_str(), t, at]).map_err(unique)?;
                    id
                }
            };
            ledger::record(tx, now, Entry::new(org_id, actor, "environment.saved", "environment", &id).details(json!({ "name": name, "kind": kind.as_str(), "host": target.host, "image": target.image })))?;
            load_env(tx, &id)
        })
    }

    /// A company's saved environments (local isn't a row).
    pub fn environments(&self, org_id: &str) -> Result<Vec<Environment>> {
        self.read(|c| {
            let ids: Vec<String> = {
                let mut stmt = c
                    .prepare("SELECT id FROM environments WHERE org_id = ?1 ORDER BY name")
                    .map_err(sql::err)?;
                let rows = stmt.query_map([org_id], |r| r.get(0)).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            ids.iter().map(|id| load_env(c, id)).collect()
        })
    }

    /// One environment.
    pub fn environment(&self, id: &str) -> Result<Environment> {
        self.read(|c| load_env(c, id))
    }

    /// Delete an environment; what was bound to it goes back to local.
    pub fn delete_environment(&self, actor: &Actor, id: &Id) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let e = load_env(tx, id)?;
            tx.execute("DELETE FROM environments WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&e.org_id, actor, "environment.deleted", "environment", id)
                    .details(json!({ "name": e.name })),
            )
        })
    }

    /// Keep a probe's result.
    pub fn record_probe(&self, id: &Id, result: &ProbeResult) -> Result<Environment> {
        let now = sql::ts(self.now());
        self.read(|c| {
            c.execute(
                "UPDATE environments SET last_probe = ?2, probed_at = ?3 WHERE id = ?1",
                params![id, json!(result).to_string(), now],
            )
            .map_err(sql::err)?;
            load_env(c, id)
        })
    }

    /// Bind an agent or project to an environment of its company, or back to local (`None`).
    pub fn bind_environment(
        &self,
        actor: &Actor,
        target: BindTarget,
        target_id: &Id,
        environment_id: Option<&Id>,
    ) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let org: String = match target {
                BindTarget::Agent => tx.query_row("SELECT org_id FROM agents WHERE id = ?1", [target_id], |r| r.get(0)),
                BindTarget::Project => tx.query_row("SELECT org_id FROM projects WHERE id = ?1", [target_id], |r| r.get(0)),
            }
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found(if target == BindTarget::Agent { "Agent" } else { "Project" }))?;
            match environment_id {
                Some(env) => {
                    if load_env(tx, env)?.org_id != org {
                        return Err(OrgError::not_found("Environment"));
                    }
                    tx.execute("INSERT INTO environment_bindings (target_type, target_id, environment_id) VALUES (?1, ?2, ?3) ON CONFLICT (target_type, target_id) DO UPDATE SET environment_id = excluded.environment_id", params![target.as_str(), target_id, env]).map_err(sql::err)?;
                }
                None => {
                    tx.execute("DELETE FROM environment_bindings WHERE target_type = ?1 AND target_id = ?2", params![target.as_str(), target_id]).map_err(sql::err)?;
                }
            }
            ledger::record(tx, now, Entry::new(&org, actor, "environment.assigned", target.as_str(), target_id).details(json!({ "environment": environment_id })))
        })
    }

    /// The environment bound to an agent or project, if any.
    pub fn bound_environment(
        &self,
        target: BindTarget,
        target_id: &str,
    ) -> Result<Option<Environment>> {
        self.read(|c| {
            let env: Option<String> = c.query_row("SELECT environment_id FROM environment_bindings WHERE target_type = ?1 AND target_id = ?2", params![target.as_str(), target_id], |r| r.get(0)).optional().map_err(sql::err)?;
            env.map(|e| load_env(c, &e)).transpose()
        })
    }
}
