//! Anthropic Managed Agents profiles (`managed_agent_profiles`;
//! feature `agents/managed-agent-setup`). One row per company profile key,
//! pinning the Anthropic Agent id/version and Environment id. Board-only
//! writes, with a Ledger entry.

use org_core::managed_agents::ManagedAgentProfile;
use org_core::{Actor, OrgError, Result};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

fn row_to_profile(r: &Row<'_>) -> rusqlite::Result<ManagedAgentProfile> {
    let qualification: String = r.get("qualification")?;
    Ok(ManagedAgentProfile {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        profile_key: r.get("profile_key")?,
        display_name: r.get("display_name")?,
        anthropic_agent_id: r.get("anthropic_agent_id")?,
        agent_version: r.get("agent_version")?,
        environment_id: r.get("environment_id")?,
        model: r.get("model")?,
        max_session_cost: org_core::Money(r.get("max_session_cost_micros")?),
        api_key_secret: r.get("api_key_secret")?,
        enabled: sql::get_bool(r, "enabled")?,
        retention_acknowledged: sql::get_bool(r, "retention_acknowledged")?,
        qualification: serde_json::from_str(&qualification).unwrap_or(serde_json::Value::Null),
        qualified_at: r.get("qualified_at")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

impl OrgStore {
    /// A company's managed-agent profiles.
    pub fn managed_agent_profiles(&self, org_id: &str) -> Result<Vec<ManagedAgentProfile>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT * FROM managed_agent_profiles WHERE org_id = ?1 ORDER BY display_name COLLATE NOCASE").map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_profile).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One profile by key or id.
    pub fn managed_agent_profile(&self, org_id: &str, key: &str) -> Result<ManagedAgentProfile> {
        self.read(|c| {
            c.query_row("SELECT * FROM managed_agent_profiles WHERE org_id = ?1 AND (profile_key = ?2 OR id = ?2)", params![org_id, key], row_to_profile)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Managed Agent profile"))
        })
    }

    /// Upsert a qualified profile (Board only).
    pub fn save_managed_agent_profile(
        &self,
        actor: &Actor,
        p: &ManagedAgentProfile,
    ) -> Result<ManagedAgentProfile> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board qualifies a Managed Agent",
            ));
        }
        let qualification = serde_json::to_string(&p.qualification)
            .map_err(|e| OrgError::storage(e.to_string()))?;
        self.write(|tx, now| {
            let existing: Option<String> = tx.query_row("SELECT id FROM managed_agent_profiles WHERE org_id = ?1 AND profile_key = ?2", params![p.org_id, p.profile_key], |r| r.get(0)).optional().map_err(sql::err)?;
            let id = existing.unwrap_or_else(sql::new_id);
            if tx.query_row("SELECT 1 FROM managed_agent_profiles WHERE id = ?1", [&id], |_| Ok(())).optional().map_err(sql::err)?.is_some() {
                tx.execute(
                    "UPDATE managed_agent_profiles SET display_name = ?2, anthropic_agent_id = ?3, agent_version = ?4, environment_id = ?5, model = ?6, max_session_cost_micros = ?7, api_key_secret = ?8, enabled = ?9, retention_acknowledged = ?10, qualification = ?11, qualified_at = ?12, updated_at = ?13 WHERE id = ?1",
                    params![id, p.display_name, p.anthropic_agent_id, p.agent_version, p.environment_id, p.model, p.max_session_cost.0, p.api_key_secret, p.enabled as i64, p.retention_acknowledged as i64, qualification, p.qualified_at, sql::ts(now)],
                )
                .map_err(sql::err)?;
            } else {
                tx.execute(
                    "INSERT INTO managed_agent_profiles (id, org_id, profile_key, display_name, anthropic_agent_id, agent_version, environment_id, model, max_session_cost_micros, api_key_secret, enabled, retention_acknowledged, qualification, qualified_at, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)",
                    params![id, p.org_id, p.profile_key, p.display_name, p.anthropic_agent_id, p.agent_version, p.environment_id, p.model, p.max_session_cost.0, p.api_key_secret, p.enabled as i64, p.retention_acknowledged as i64, qualification, p.qualified_at, sql::ts(now)],
                )
                .map_err(sql::err)?;
            }
            ledger::record(tx, now, Entry::new(&p.org_id, actor, "managed_agent.qualified", "managed_agent", &id).details(json!({ "profileKey": p.profile_key, "agentId": p.anthropic_agent_id, "version": p.agent_version })))?;
            tx.query_row("SELECT * FROM managed_agent_profiles WHERE id = ?1", [&id], row_to_profile).map_err(sql::err)
        })
    }
}
