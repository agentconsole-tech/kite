//! Tool gateways and access profiles, store v39 (`gateways-profiles/*`).
//! Profiles and gateways are company data (each change has a Ledger row);
//! the activity log records every tool listing and call at a gateway, with
//! the action name and outcome only (never arguments or results, as for
//! agents' app calls). Rules are `org_core::gateways`.

use org_core::gateways::{check_actions, ActivityKind};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::{sql, OrgStore};

/// A reusable list of app actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolProfile {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    pub actions: Vec<String>,
    /// Gateways using it.
    pub gateways: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// An MCP endpoint backed by one profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gateway {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    pub profile_id: Id,
    pub profile_name: String,
    pub actions: Vec<String>,
    pub enabled: bool,
    /// Live client tokens.
    pub clients: i64,
    pub created_at: Timestamp,
}

/// One listing or call at a gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayActivity {
    pub id: Id,
    pub gateway_id: Id,
    /// The client token's name.
    pub client: Option<String>,
    pub kind: ActivityKind,
    pub action: Option<String>,
    pub ok: bool,
    pub error: Option<String>,
    pub duration_ms: i64,
    pub created_at: Timestamp,
}

fn actions_of(r: &Row<'_>, col: &str) -> rusqlite::Result<Vec<String>> {
    let s: String = r.get(col)?;
    Ok(serde_json::from_str(&s).unwrap_or_default())
}

fn row_to_profile(r: &Row<'_>) -> rusqlite::Result<ToolProfile> {
    Ok(ToolProfile {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        name: r.get("name")?,
        actions: actions_of(r, "actions")?,
        gateways: r.get("gateways")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

fn row_to_gateway(r: &Row<'_>) -> rusqlite::Result<Gateway> {
    Ok(Gateway {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        name: r.get("name")?,
        profile_id: r.get("profile_id")?,
        profile_name: r.get("profile_name")?,
        actions: actions_of(r, "actions")?,
        enabled: sql::get_bool(r, "enabled")?,
        clients: r.get("clients")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

const PROFILE_SELECT: &str = "SELECT p.*, (SELECT COUNT(*) FROM gateways g WHERE g.profile_id = p.id) AS gateways FROM tool_profiles p";
const GATEWAY_SELECT: &str = "SELECT g.*, p.name AS profile_name, p.actions AS actions, (SELECT COUNT(*) FROM cli_tokens t WHERE t.gateway_id = g.id AND t.revoked_at IS NULL) AS clients FROM gateways g JOIN tool_profiles p ON p.id = g.profile_id";

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden("Only the Board sets up gateways"))
    }
}

fn clean_name(name: &str, what: &str) -> Result<String> {
    let n: String = name.trim().chars().take(80).collect();
    if n.is_empty() {
        return Err(OrgError::invalid(format!("Name the {what}")));
    }
    Ok(n)
}

fn unique(e: rusqlite::Error, what: &str) -> OrgError {
    match &e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            OrgError::conflict(format!("There's already a {what} with that name"), None)
        }
        _ => sql::err(e),
    }
}

impl OrgStore {
    /// Create (no `id`) or replace a profile's name and actions.
    pub fn save_tool_profile(
        &self,
        actor: &Actor,
        org_id: &Id,
        id: Option<&Id>,
        name: &str,
        actions: &[String],
    ) -> Result<ToolProfile> {
        board_only(actor)?;
        let name = clean_name(name, "profile")?;
        let actions = check_actions(actions)?;
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            let at = sql::ts(now);
            let list = json!(actions).to_string();
            let id = match id {
                Some(id) => {
                    let n = tx.execute("UPDATE tool_profiles SET name = ?3, actions = ?4, updated_at = ?5 WHERE id = ?1 AND org_id = ?2", params![id, org_id, name, list, at]).map_err(|e| unique(e, "profile"))?;
                    if n == 0 {
                        return Err(OrgError::not_found("Profile"));
                    }
                    id.clone()
                }
                None => {
                    let id = sql::new_id();
                    tx.execute("INSERT INTO tool_profiles (id, org_id, name, actions, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)", params![id, org_id, name, list, at]).map_err(|e| unique(e, "profile"))?;
                    id
                }
            };
            ledger::record(tx, now, Entry::new(org_id, actor, "tool_profile.saved", "tool_profile", &id).details(json!({ "name": name, "actions": actions.len() })))?;
            tx.query_row(&format!("{PROFILE_SELECT} WHERE p.id = ?1"), [&id], row_to_profile).map_err(sql::err)
        })
    }

    /// A company's profiles.
    pub fn tool_profiles(&self, org_id: &str) -> Result<Vec<ToolProfile>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!(
                    "{PROFILE_SELECT} WHERE p.org_id = ?1 ORDER BY p.name"
                ))
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_profile).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Delete a profile no gateway uses.
    pub fn delete_tool_profile(&self, actor: &Actor, id: &Id) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let p = tx
                .query_row(
                    &format!("{PROFILE_SELECT} WHERE p.id = ?1"),
                    [id],
                    row_to_profile,
                )
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Profile"))?;
            if p.gateways > 0 {
                return Err(OrgError::conflict(
                    "A gateway uses this profile. Delete or change that gateway first.",
                    None,
                ));
            }
            tx.execute("DELETE FROM tool_profiles WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&p.org_id, actor, "tool_profile.deleted", "tool_profile", id)
                    .details(json!({ "name": p.name })),
            )
        })
    }

    /// Create a gateway on a profile of the same company.
    pub fn create_gateway(
        &self,
        actor: &Actor,
        org_id: &Id,
        name: &str,
        profile_id: &Id,
    ) -> Result<Gateway> {
        board_only(actor)?;
        let name = clean_name(name, "gateway")?;
        self.write(|tx, now| {
            let owner: Option<String> = tx.query_row("SELECT org_id FROM tool_profiles WHERE id = ?1", [profile_id], |r| r.get(0)).optional().map_err(sql::err)?;
            if owner.as_deref() != Some(org_id.as_str()) {
                return Err(OrgError::not_found("Profile"));
            }
            let id = sql::new_id();
            tx.execute("INSERT INTO gateways (id, org_id, name, profile_id, enabled, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)", params![id, org_id, name, profile_id, sql::ts(now)]).map_err(|e| unique(e, "gateway"))?;
            ledger::record(tx, now, Entry::new(org_id, actor, "gateway.created", "gateway", &id).details(json!({ "name": name })))?;
            tx.query_row(&format!("{GATEWAY_SELECT} WHERE g.id = ?1"), [&id], row_to_gateway).map_err(sql::err)
        })
    }

    /// Turn a gateway on or off (off: every client call is refused).
    pub fn set_gateway_enabled(&self, actor: &Actor, id: &Id, enabled: bool) -> Result<Gateway> {
        board_only(actor)?;
        self.write(|tx, now| {
            let g = tx
                .query_row(
                    &format!("{GATEWAY_SELECT} WHERE g.id = ?1"),
                    [id],
                    row_to_gateway,
                )
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Gateway"))?;
            tx.execute(
                "UPDATE gateways SET enabled = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, enabled, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    &g.org_id,
                    actor,
                    if enabled {
                        "gateway.enabled"
                    } else {
                        "gateway.disabled"
                    },
                    "gateway",
                    id,
                ),
            )?;
            tx.query_row(
                &format!("{GATEWAY_SELECT} WHERE g.id = ?1"),
                [id],
                row_to_gateway,
            )
            .map_err(sql::err)
        })
    }

    /// Delete a gateway; its client tokens go with it.
    pub fn delete_gateway(&self, actor: &Actor, id: &Id) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let g = tx
                .query_row(
                    &format!("{GATEWAY_SELECT} WHERE g.id = ?1"),
                    [id],
                    row_to_gateway,
                )
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Gateway"))?;
            tx.execute("DELETE FROM cli_tokens WHERE gateway_id = ?1", [id])
                .map_err(sql::err)?;
            tx.execute("DELETE FROM gateways WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&g.org_id, actor, "gateway.deleted", "gateway", id)
                    .details(json!({ "name": g.name })),
            )
        })
    }

    /// One gateway.
    pub fn gateway(&self, id: &str) -> Result<Gateway> {
        self.read(|c| {
            c.query_row(
                &format!("{GATEWAY_SELECT} WHERE g.id = ?1"),
                [id],
                row_to_gateway,
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found("Gateway"))
        })
    }

    /// A company's gateways.
    pub fn gateways(&self, org_id: &str) -> Result<Vec<Gateway>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!(
                    "{GATEWAY_SELECT} WHERE g.org_id = ?1 ORDER BY g.name"
                ))
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_gateway).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Record one listing or call (action name and outcome only).
    pub fn record_gateway_activity(
        &self,
        gateway_id: &str,
        token_id: Option<&str>,
        kind: ActivityKind,
        action: Option<&str>,
        error: Option<&str>,
        duration_ms: i64,
    ) -> Result<()> {
        let now = sql::ts(self.now());
        let kind = match kind {
            ActivityKind::Discover => "discover",
            ActivityKind::Call => "call",
        };
        self.read(|c| {
            c.execute(
                "INSERT INTO gateway_activity (id, gateway_id, token_id, kind, action, ok, error, duration_ms, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![sql::new_id(), gateway_id, token_id, kind, action, error.is_none(), error, duration_ms, now],
            )
            .map(|_| ())
            .map_err(sql::err)
        })
    }

    /// A gateway's newest 100 events.
    pub fn gateway_activity(&self, gateway_id: &str) -> Result<Vec<GatewayActivity>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT a.*, t.name AS client FROM gateway_activity a LEFT JOIN cli_tokens t ON t.id = a.token_id WHERE a.gateway_id = ?1 ORDER BY a.created_at DESC, a.rowid DESC LIMIT 100")
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([gateway_id], |r| {
                    let kind: String = r.get("kind")?;
                    Ok(GatewayActivity {
                        id: r.get("id")?,
                        gateway_id: r.get("gateway_id")?,
                        client: r.get("client")?,
                        kind: if kind == "call" { ActivityKind::Call } else { ActivityKind::Discover },
                        action: r.get("action")?,
                        ok: sql::get_bool(r, "ok")?,
                        error: r.get("error")?,
                        duration_ms: r.get("duration_ms")?,
                        created_at: sql::get_ts(r, "created_at")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
