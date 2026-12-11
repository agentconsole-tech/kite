//! Connected apps: what Kite remembers (`tool-connection` records; features
//! `connection-setup/*`, `app-permissions/*`). Rules are `org_core::connectors`.
//!
//! One Composio connection per org. Its key is an ordinary company secret, so its value is
//! only ever in the vault. App rows are a cache of the last check, for showing: what an
//! agent may run is decided by grants and policies, never by this cache. Activity is the
//! Ledger, on the connection, and holds action names and outcomes, never arguments or results.

use org_core::connectors::{
    clean_action, clean_toolkit, ActionPolicy, AppAccount, ConnectionStatus,
};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, Connection as Conn, OptionalExtension, Row};
use serde::Serialize;
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

/// The org's Composio connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConnection {
    pub id: Id,
    pub org_id: Id,
    pub secret_id: Id,
    pub status: ConnectionStatus,
    pub last_error: Option<String>,
    pub checked_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// An app seen through the connection, as of its last check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRow {
    pub toolkit: String,
    pub accounts: Vec<AppAccount>,
    /// Some account is `ACTIVE`, as of `checked_at`.
    pub active: bool,
    /// The last check failed, so `accounts` may be out of date.
    pub check_failed: bool,
    pub checked_at: Timestamp,
    /// Agents allowed to use it.
    pub agent_ids: Vec<Id>,
}

/// The Board's setting for one action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionRow {
    pub action: String,
    pub policy: ActionPolicy,
}

/// Everything the Connectors page draws.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorsView {
    pub connection: Option<AppConnection>,
    pub apps: Vec<AppRow>,
    pub actions: Vec<ActionRow>,
}

fn row_to_connection(r: &Row<'_>) -> rusqlite::Result<AppConnection> {
    Ok(AppConnection {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        secret_id: r.get("secret_id")?,
        status: sql::get_enum(r, "status", ConnectionStatus::parse)?,
        last_error: r.get("last_error")?,
        checked_at: sql::get_ts_opt(r, "checked_at")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn load_connection(c: &Conn, id: &str) -> Result<AppConnection> {
    c.query_row(
        "SELECT * FROM app_connections WHERE id = ?1",
        [id],
        row_to_connection,
    )
    .optional()
    .map_err(sql::err)?
    .ok_or_else(|| OrgError::not_found("Connection"))
}

impl OrgStore {
    /// The org's connection, if it has one.
    pub fn app_connection(&self, org_id: &str) -> Result<Option<AppConnection>> {
        self.read(|c| {
            c.query_row(
                "SELECT * FROM app_connections WHERE org_id = ?1",
                [org_id],
                row_to_connection,
            )
            .optional()
            .map_err(sql::err)
        })
    }

    /// Record a connection whose key has been checked and stored, or mark an existing one working.
    pub fn save_app_connection(
        &self,
        actor: &Actor,
        org_id: &Id,
        secret_id: &Id,
    ) -> Result<AppConnection> {
        self.write(|tx, now| {
            let id: Option<String> = tx.query_row("SELECT id FROM app_connections WHERE org_id = ?1", [org_id], |r| r.get(0)).optional().map_err(sql::err)?;
            let id = match id {
                Some(id) => {
                    tx.execute("UPDATE app_connections SET secret_id = ?2, status = 'active', last_error = NULL, checked_at = ?3, updated_at = ?3 WHERE id = ?1", params![id, secret_id, sql::ts(now)]).map_err(sql::err)?;
                    id
                }
                None => {
                    let id = sql::new_id();
                    tx.execute("INSERT INTO app_connections (id, org_id, secret_id, status, checked_at, created_at, updated_at) VALUES (?1, ?2, ?3, 'active', ?4, ?4, ?4)", params![id, org_id, secret_id, sql::ts(now)]).map_err(sql::err)?;
                    id
                }
            };
            ledger::record(tx, now, Entry::new(org_id, actor, "connector.connected", "connection", &id))?;
            load_connection(tx, &id)
        })
    }

    /// Note whether the key still works. Going wrong is recorded once, not on every call.
    pub fn set_connection_health(&self, id: &Id, error: Option<&str>) -> Result<()> {
        self.write(|tx, now| {
            let c = load_connection(tx, id)?;
            let status = if error.is_some() { "failed" } else { "active" };
            tx.execute("UPDATE app_connections SET status = ?2, last_error = ?3, checked_at = ?4, updated_at = ?4 WHERE id = ?1", params![id, status, error, sql::ts(now)]).map_err(sql::err)?;
            if error.is_some() && c.status == ConnectionStatus::Active {
                ledger::record(tx, now, Entry::new(&c.org_id, &Actor::System, "connector.failed", "connection", id))?;
            }
            Ok(())
        })
    }

    /// Remove the connection, its grants and settings. Returns the key's secret, for the
    /// caller to delete. Accounts stay in Composio.
    pub fn remove_app_connection(&self, actor: &Actor, id: &Id) -> Result<Id> {
        self.write(|tx, now| {
            let c = load_connection(tx, id)?;
            tx.execute("DELETE FROM app_connections WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&c.org_id, actor, "connector.removed", "connection", id),
            )?;
            Ok(c.secret_id)
        })
    }

    /// Save what a check found for an app. No Ledger entry: it's a cached observation.
    pub fn record_app_check(
        &self,
        connection_id: &Id,
        toolkit: &str,
        accounts: &[AppAccount],
    ) -> Result<()> {
        let toolkit = clean_toolkit(toolkit)?;
        self.write(|tx, now| {
            tx.execute(
                "INSERT INTO app_connection_apps (connection_id, toolkit, accounts, check_failed, checked_at) VALUES (?1, ?2, ?3, 0, ?4)
                 ON CONFLICT (connection_id, toolkit) DO UPDATE SET accounts = excluded.accounts, check_failed = 0, checked_at = excluded.checked_at",
                params![connection_id, toolkit, json!(accounts).to_string(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// A check failed: keep what was last seen, marked, so it can't read as current.
    pub fn record_app_check_failed(&self, connection_id: &Id, toolkit: &str) -> Result<()> {
        let toolkit = clean_toolkit(toolkit)?;
        self.write(|tx, now| {
            tx.execute(
                "INSERT INTO app_connection_apps (connection_id, toolkit, accounts, check_failed, checked_at) VALUES (?1, ?2, '[]', 1, ?3)
                 ON CONFLICT (connection_id, toolkit) DO UPDATE SET check_failed = 1, checked_at = excluded.checked_at",
                params![connection_id, toolkit, sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// Give or take an agent's access to an app. No one has access by default.
    pub fn set_app_grant(
        &self,
        actor: &Actor,
        connection_id: &Id,
        agent_id: &Id,
        toolkit: &str,
        granted: bool,
    ) -> Result<()> {
        let toolkit = clean_toolkit(toolkit)?;
        self.write(|tx, now| {
            let c = load_connection(tx, connection_id)?;
            let agent = load_agent(tx, agent_id)?;
            if agent.org_id != c.org_id {
                return Err(OrgError::invalid("That agent belongs to another org"));
            }
            let changed = if granted {
                tx.execute("INSERT OR IGNORE INTO app_connection_grants (connection_id, agent_id, toolkit, created_at) VALUES (?1, ?2, ?3, ?4)", params![connection_id, agent_id, toolkit, sql::ts(now)])
            } else {
                tx.execute("DELETE FROM app_connection_grants WHERE connection_id = ?1 AND agent_id = ?2 AND toolkit = ?3", params![connection_id, agent_id, toolkit])
            }
            .map_err(sql::err)?;
            if changed > 0 {
                let action = if granted { "connector.granted" } else { "connector.revoked" };
                ledger::record(tx, now, Entry::new(&c.org_id, actor, action, "connection", connection_id).agent(agent_id).details(json!({ "toolkit": toolkit })))?;
            }
            Ok(())
        })
    }

    /// The apps this agent may use, through the org's connection.
    pub fn agent_app_grants(&self, agent_id: &str) -> Result<Vec<String>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT toolkit FROM app_connection_grants WHERE agent_id = ?1 ORDER BY toolkit").map_err(sql::err)?;
            let rows = stmt.query_map([agent_id], |r| r.get(0)).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Set an action to off, ask or allowed; `None` returns it to unreviewed.
    pub fn set_action_policy(
        &self,
        actor: &Actor,
        connection_id: &Id,
        action: &str,
        policy: Option<ActionPolicy>,
    ) -> Result<()> {
        let action = clean_action(action)?;
        self.write(|tx, now| {
            let c = load_connection(tx, connection_id)?;
            match policy {
                Some(p) => tx.execute(
                    "INSERT INTO app_connection_policies (connection_id, action, policy, updated_at) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (connection_id, action) DO UPDATE SET policy = excluded.policy, updated_at = excluded.updated_at",
                    params![connection_id, action, p.as_str(), sql::ts(now)],
                ),
                None => tx.execute("DELETE FROM app_connection_policies WHERE connection_id = ?1 AND action = ?2", params![connection_id, action]),
            }
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&c.org_id, actor, "connector.policy_set", "connection", connection_id).details(json!({ "action": action, "policy": policy })))
        })
    }

    /// The Board's setting for an action, if any.
    pub fn action_policy(&self, connection_id: &str, action: &str) -> Result<Option<ActionPolicy>> {
        self.read(|c| {
            c.query_row("SELECT policy FROM app_connection_policies WHERE connection_id = ?1 AND action = ?2", [connection_id, action], |r| sql::get_enum(r, "policy", ActionPolicy::parse)).optional().map_err(sql::err)
        })
    }

    /// Record one action's outcome. Names only: arguments and results can be private.
    pub fn record_app_action(
        &self,
        connection_id: &Id,
        actor: &Actor,
        run_id: Option<&str>,
        action: &str,
        outcome: &str,
    ) -> Result<()> {
        self.write(|tx, now| {
            let c = load_connection(tx, connection_id)?;
            let mut e = Entry::new(
                &c.org_id,
                actor,
                "connector.action",
                "connection",
                connection_id,
            )
            .details(json!({ "action": action, "outcome": outcome }));
            if let Some(r) = run_id {
                e = e.run(r);
            }
            if let Actor::Agent(a) = actor {
                e = e.agent(a);
            }
            ledger::record(tx, now, e)
        })
    }

    /// What the Connectors page draws.
    pub fn connectors_view(&self, org_id: &str) -> Result<ConnectorsView> {
        let connection = self.app_connection(org_id)?;
        let Some(conn) = connection.clone() else {
            return Ok(ConnectorsView {
                connection,
                apps: Vec::new(),
                actions: Vec::new(),
            });
        };
        self.read(|c| {
            // An app appears once it has been checked or granted.
            let mut stmt = c
                .prepare("SELECT toolkit FROM app_connection_apps WHERE connection_id = ?1 UNION SELECT toolkit FROM app_connection_grants WHERE connection_id = ?1 ORDER BY toolkit")
                .map_err(sql::err)?;
            let names: Vec<String> = stmt.query_map([&conn.id], |r| r.get(0)).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            let mut apps = Vec::with_capacity(names.len());
            for toolkit in names {
                let row: Option<(String, bool, Timestamp)> = c
                    .query_row("SELECT accounts, check_failed, checked_at FROM app_connection_apps WHERE connection_id = ?1 AND toolkit = ?2", [&conn.id, &toolkit], |r| Ok((r.get(0)?, sql::get_bool(r, "check_failed")?, sql::get_ts(r, "checked_at")?)))
                    .optional()
                    .map_err(sql::err)?;
                let mut stmt = c.prepare("SELECT agent_id FROM app_connection_grants WHERE connection_id = ?1 AND toolkit = ?2 ORDER BY agent_id").map_err(sql::err)?;
                let agent_ids: Vec<Id> = stmt.query_map([&conn.id, &toolkit], |r| r.get(0)).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
                let (accounts_json, check_failed, checked_at) = row.unwrap_or_else(|| ("[]".into(), false, conn.created_at));
                let accounts: Vec<AppAccount> = serde_json::from_str(&accounts_json).unwrap_or_default();
                apps.push(AppRow { active: !check_failed && accounts.iter().any(|a| a.status == "ACTIVE"), toolkit, accounts, check_failed, checked_at, agent_ids });
            }
            let mut stmt = c.prepare("SELECT action, policy FROM app_connection_policies WHERE connection_id = ?1 ORDER BY action").map_err(sql::err)?;
            let actions = stmt.query_map([&conn.id], |r| Ok(ActionRow { action: r.get("action")?, policy: sql::get_enum(r, "policy", ActionPolicy::parse)? })).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            Ok(ConnectorsView { connection: Some(conn), apps, actions })
        })
    }
}
