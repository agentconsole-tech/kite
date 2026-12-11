//! Secret metadata, bindings and agent API keys (`company_secrets`,
//! `company_secret_versions`, `company_secret_bindings`, `user_secret_definitions`,
//! `user_secret_declarations`, `agent_api_keys`; features `secrets/*`, `agents/api-keys`).
//!
//! **No value ever reaches this module.** Values are in the vault, written by
//! `org-engine` before these rows, and API keys are stored as a hash. Only the
//! Board can manage any of this: an agent gets values only as run environment.
//!
//! Access history is the Ledger: `secret.delivered` per secret per run, on the
//! secret's own entity, names only (`secret_access_events`).
//!
//! Marking a key as used updates `last_used_at` with no Ledger entry, the one
//! exception to the Ledger rule: the call it authorizes writes its own entry, and
//! a line per read would bury the rest.

use org_core::secrets::{clean_name, merge_refs, validate_env_key, BindingTarget, RunSecretRef};
use org_core::{Actor, AgentStatus, Id, OrgError, Result, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::work::load_project;
use crate::OrgStore;

fn board_only(actor: &Actor) -> Result<()> {
    match actor {
        Actor::Board(_) => Ok(()),
        _ => Err(OrgError::forbidden(
            "Only the Board can manage secrets and keys",
        )),
    }
}

/// Where a secret or credential is used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretUse {
    pub binding_id: Id,
    pub target_type: BindingTarget,
    pub target_id: Id,
    /// The agent or project name.
    pub target_name: String,
    pub env_key: String,
    pub required: bool,
}

/// A company secret. Never carries its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Secret {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    pub description: Option<String>,
    pub latest_version: i64,
    pub last_rotated_at: Option<Timestamp>,
    pub last_resolved_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub used_by: Vec<SecretUse>,
    /// Set when the value lives in an outside vault (`op://…`, `aws-sm://…`, …):
    /// read with that vault's CLI at use time, never stored in Kite.
    pub external_ref: Option<String>,
}

/// A credential each person supplies for themselves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserSecretDefinition {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    pub usage_guidance: Option<String>,
    /// This person's value, if they set one (id and version only).
    pub my_secret_id: Option<Id>,
    pub my_version: Option<i64>,
    pub created_at: Timestamp,
    pub used_by: Vec<SecretUse>,
}

/// What a binding puts where.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewBinding {
    pub org_id: Id,
    pub target_type: BindingTarget,
    pub target_id: Id,
    pub env_key: String,
    /// A company secret, or `definition_id` for a personal credential. Exactly one.
    #[serde(default)]
    pub secret_id: Option<Id>,
    #[serde(default)]
    pub definition_id: Option<Id>,
    /// A required value that's missing stops the run and asks the Board.
    #[serde(default = "yes")]
    pub required: bool,
}

fn yes() -> bool {
    true
}

/// A binding as an agent's or project's page lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub id: Id,
    pub target_type: BindingTarget,
    pub target_id: Id,
    pub env_key: String,
    pub required: bool,
    pub secret_id: Option<Id>,
    pub definition_id: Option<Id>,
    /// The secret's or credential's name.
    pub name: String,
    /// A personal credential nobody has set yet for the local Board.
    pub missing: bool,
}

/// A named agent credential. Never carries the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentApiKey {
    pub id: Id,
    pub org_id: Id,
    pub agent_id: Id,
    pub name: String,
    pub last_used_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// Who a valid API key acts for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyOwner {
    pub key_id: Id,
    pub agent_id: Id,
    pub org_id: Id,
}

fn uses(c: &Connection, column: &str, id: &str) -> Result<Vec<SecretUse>> {
    let mut stmt = c
        .prepare(&format!(
            "SELECT b.id, b.target_type, b.target_id, b.env_key, b.required,
                    COALESCE(a.name, p.name, '') AS target_name
             FROM secret_bindings b
             LEFT JOIN agents a ON b.target_type = 'agent' AND a.id = b.target_id
             LEFT JOIN projects p ON b.target_type = 'project' AND p.id = b.target_id
             WHERE b.{column} = ?1 ORDER BY target_name, b.env_key"
        ))
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([id], |r| {
            Ok(SecretUse {
                binding_id: r.get("id")?,
                target_type: sql::get_enum(r, "target_type", BindingTarget::parse)?,
                target_id: r.get("target_id")?,
                target_name: r.get("target_name")?,
                env_key: r.get("env_key")?,
                required: sql::get_bool(r, "required")?,
            })
        })
        .map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

fn row_to_secret(r: &Row<'_>) -> rusqlite::Result<Secret> {
    Ok(Secret {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        name: r.get("name")?,
        description: r.get("description")?,
        latest_version: r.get("latest_version")?,
        last_rotated_at: sql::get_ts_opt(r, "last_rotated_at")?,
        last_resolved_at: sql::get_ts_opt(r, "last_resolved_at")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
        used_by: Vec::new(),
        external_ref: r.get("external_ref")?,
    })
}

fn load_secret(c: &Connection, id: &str) -> Result<Secret> {
    let mut s = c
        .query_row(
            "SELECT * FROM secrets WHERE id = ?1 AND deleted_at IS NULL AND scope = 'company'",
            [id],
            row_to_secret,
        )
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Secret"))?;
    s.used_by = uses(c, "secret_id", id)?;
    Ok(s)
}

fn name_taken(e: rusqlite::Error, name: &str) -> OrgError {
    match &e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            OrgError::conflict(format!("There is already one called {name}"), None)
        }
        _ => sql::err(e),
    }
}

fn insert_version(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    secret_id: &str,
    version: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO secret_versions (secret_id, version, created_by_type, created_by_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![secret_id, version, actor.type_str(), actor.id_str(), sql::ts(now)],
    )
    .map_err(sql::err)?;
    Ok(())
}

/// A row's `(secret, version)` for one person's value of a credential.
fn personal_value(
    c: &Connection,
    definition_id: &str,
    owner: &str,
) -> Result<Option<(String, i64)>> {
    c.query_row(
        "SELECT id, latest_version FROM secrets WHERE definition_id = ?1 AND owner_user_id = ?2 AND scope = 'user' AND deleted_at IS NULL",
        params![definition_id, owner],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(sql::err)
}

fn target_refs(
    c: &Connection,
    target: BindingTarget,
    target_id: &str,
    owner: &str,
) -> Result<Vec<RunSecretRef>> {
    let mut stmt = c
        .prepare(
            "SELECT b.env_key, b.required, b.secret_id, b.definition_id,
                    COALESCE(s.name, d.name) AS name, s.latest_version AS version
             FROM secret_bindings b
             LEFT JOIN secrets s ON s.id = b.secret_id AND s.deleted_at IS NULL
             LEFT JOIN user_secret_definitions d ON d.id = b.definition_id
             WHERE b.target_type = ?1 AND b.target_id = ?2",
        )
        .map_err(sql::err)?;
    type Row4 = (
        String,
        bool,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
    );
    let rows: Vec<Row4> = stmt
        .query_map(params![target.as_str(), target_id], |r| {
            Ok((
                r.get(0)?,
                sql::get_bool(r, "required")?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .map_err(sql::err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql::err)?;
    let mut out = Vec::with_capacity(rows.len());
    for (env_key, required, secret_id, definition_id, name, version) in rows {
        let (secret_id, version) = match definition_id {
            Some(d) => personal_value(c, &d, owner)?.map_or((None, 0), |(s, v)| (Some(s), v)),
            None => (secret_id, version.unwrap_or(0)),
        };
        out.push(RunSecretRef {
            env_key,
            name: name.unwrap_or_default(),
            secret_id,
            version,
            required,
        });
    }
    Ok(out)
}

impl OrgStore {
    // ─── Company secrets ─────────────────────────────────────────────────

    /// The org's company secrets with where each is used.
    pub fn secrets(&self, org_id: &str) -> Result<Vec<Secret>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT * FROM secrets WHERE org_id = ?1 AND scope = 'company' AND deleted_at IS NULL ORDER BY name COLLATE NOCASE").map_err(sql::err)?;
            let mut list: Vec<Secret> = stmt.query_map([org_id], row_to_secret).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            for s in &mut list {
                s.used_by = uses(c, "secret_id", &s.id)?;
            }
            Ok(list)
        })
    }

    /// One company secret.
    pub fn secret(&self, id: &str) -> Result<Secret> {
        self.read(|c| load_secret(c, id))
    }

    /// Record a company secret whose value is already in the vault under `id`, version 1.
    pub fn create_secret(
        &self,
        actor: &Actor,
        id: &Id,
        org_id: &Id,
        name: &str,
        description: Option<&str>,
    ) -> Result<Secret> {
        board_only(actor)?;
        let name = clean_name(name)?;
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            tx.execute(
                "INSERT INTO secrets (id, org_id, scope, name, description, latest_version, created_at, updated_at) VALUES (?1, ?2, 'company', ?3, ?4, 1, ?5, ?5)",
                params![id, org_id, name, description, sql::ts(now)],
            )
            .map_err(|e| name_taken(e, &name))?;
            insert_version(tx, now, actor, id, 1)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "secret.created", "secret", id).details(json!({ "name": name })))?;
            load_secret(tx, id)
        })
    }

    /// Create a company secret whose value lives in an outside vault (Board only).
    /// `reference` is checked by `org_core::vault_refs::parse_ref`; nothing goes to the Keychain.
    pub fn create_external_secret(
        &self,
        actor: &Actor,
        id: &Id,
        org_id: &Id,
        name: &str,
        reference: &str,
    ) -> Result<Secret> {
        board_only(actor)?;
        let name = clean_name(name)?;
        let parsed = org_core::vault_refs::parse_ref(reference)?;
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            tx.execute(
                "INSERT INTO secrets (id, org_id, scope, name, description, latest_version, created_at, updated_at, external_ref) VALUES (?1, ?2, 'company', ?3, ?4, 1, ?5, ?5, ?6)",
                params![id, org_id, name, format!("From {}", parsed.reference), sql::ts(now), parsed.reference],
            )
            .map_err(|e| name_taken(e, &name))?;
            insert_version(tx, now, actor, id, 1)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "secret.imported", "secret", id).details(json!({ "name": name, "vault": parsed.program })))?;
            load_secret(tx, id)
        })
    }

    /// Rename or re-describe a company secret. Its value and version don't change.
    pub fn update_secret(
        &self,
        actor: &Actor,
        id: &Id,
        name: &str,
        description: Option<&str>,
    ) -> Result<Secret> {
        board_only(actor)?;
        let name = clean_name(name)?;
        self.write(|tx, now| {
            let s = load_secret(tx, id)?;
            tx.execute(
                "UPDATE secrets SET name = ?2, description = ?3, updated_at = ?4 WHERE id = ?1",
                params![id, name, description, sql::ts(now)],
            )
            .map_err(|e| name_taken(e, &name))?;
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "secret.updated", "secret", id)
                    .details(json!({ "name": name })),
            )?;
            load_secret(tx, id)
        })
    }

    /// Move a company or personal secret from `from` to `from + 1`, whose value is
    /// already in the vault. Guarded: a stale `from` is a conflict.
    pub fn record_rotation(&self, actor: &Actor, id: &Id, from: i64) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let org_id: String = tx.query_row("SELECT org_id FROM secrets WHERE id = ?1 AND deleted_at IS NULL", [id], |r| r.get(0)).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Secret"))?;
            let changed = tx
                .execute("UPDATE secrets SET latest_version = ?2 + 1, last_rotated_at = ?3, updated_at = ?3 WHERE id = ?1 AND latest_version = ?2", params![id, from, sql::ts(now)])
                .map_err(sql::err)?;
            if changed == 0 {
                return Err(OrgError::conflict("Someone else rotated this secret first", None));
            }
            insert_version(tx, now, actor, id, from + 1)?;
            ledger::record(tx, now, Entry::new(&org_id, actor, "secret.rotated", "secret", id).details(json!({ "version": from + 1 })))
        })
    }

    /// Delete a company secret that nothing uses, returning the version whose
    /// value the caller should now remove from the vault.
    pub fn delete_secret(&self, actor: &Actor, id: &Id) -> Result<i64> {
        board_only(actor)?;
        self.write(|tx, now| {
            let s = load_secret(tx, id)?;
            let connection: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM app_connections WHERE secret_id = ?1",
                    [id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            if connection > 0 {
                return Err(OrgError::conflict(
                    format!(
                        "{} is the key for connected apps. Disconnect Composio first.",
                        s.name
                    ),
                    None,
                ));
            }
            if let Some(u) = s.used_by.first() {
                return Err(OrgError::conflict(
                    format!(
                        "{} is still used by {} as {}. Remove that first.",
                        s.name, u.target_name, u.env_key
                    ),
                    None,
                ));
            }
            tx.execute(
                "UPDATE secrets SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1",
                params![id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "secret.deleted", "secret", id)
                    .details(json!({ "name": s.name })),
            )?;
            Ok(s.latest_version)
        })
    }

    // ─── Personal credentials ────────────────────────────────────────────

    /// The credentials this org asks people for, with `actor`'s own state only.
    pub fn user_secret_definitions(
        &self,
        actor: &Actor,
        org_id: &str,
    ) -> Result<Vec<UserSecretDefinition>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT id, org_id, name, usage_guidance, created_at FROM user_secret_definitions WHERE org_id = ?1 ORDER BY name COLLATE NOCASE").map_err(sql::err)?;
            let rows = stmt
                .query_map([org_id], |r| {
                    Ok(UserSecretDefinition {
                        id: r.get("id")?,
                        org_id: r.get("org_id")?,
                        name: r.get("name")?,
                        usage_guidance: r.get("usage_guidance")?,
                        my_secret_id: None,
                        my_version: None,
                        created_at: sql::get_ts(r, "created_at")?,
                        used_by: Vec::new(),
                    })
                })
                .map_err(sql::err)?;
            let mut list: Vec<UserSecretDefinition> = rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            for d in &mut list {
                if let Some((id, v)) = personal_value(c, &d.id, actor.id_str())? {
                    d.my_secret_id = Some(id);
                    d.my_version = Some(v);
                }
                d.used_by = uses(c, "definition_id", &d.id)?;
            }
            Ok(list)
        })
    }

    /// Declare a credential each person supplies themselves.
    pub fn create_user_secret_definition(
        &self,
        actor: &Actor,
        org_id: &Id,
        name: &str,
        usage_guidance: Option<&str>,
    ) -> Result<Id> {
        board_only(actor)?;
        let name = clean_name(name)?;
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            let id = sql::new_id();
            tx.execute("INSERT INTO user_secret_definitions (id, org_id, name, usage_guidance, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, org_id, name, usage_guidance, sql::ts(now)]).map_err(|e| name_taken(e, &name))?;
            ledger::record(tx, now, Entry::new(org_id, actor, "secret.definition_created", "user_secret_definition", &id).details(json!({ "name": name })))?;
            Ok(id)
        })
    }

    /// Delete a credential nothing uses, returning every person's `(secret, version)`
    /// so the caller can remove those values from the vault.
    pub fn delete_user_secret_definition(&self, actor: &Actor, id: &Id) -> Result<Vec<(Id, i64)>> {
        board_only(actor)?;
        self.write(|tx, now| {
            let (org_id, name): (String, String) = tx.query_row("SELECT org_id, name FROM user_secret_definitions WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Credential"))?;
            if let Some(u) = uses(tx, "definition_id", id)?.first() {
                return Err(OrgError::conflict(format!("{name} is still used by {} as {}. Remove that first.", u.target_name, u.env_key), None));
            }
            let values: Vec<(Id, i64)> = {
                let mut stmt = tx.prepare("SELECT id, latest_version FROM secrets WHERE definition_id = ?1 AND deleted_at IS NULL").map_err(sql::err)?;
                let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            tx.execute("UPDATE secrets SET deleted_at = ?2, definition_id = NULL WHERE definition_id = ?1", params![id, sql::ts(now)]).map_err(sql::err)?;
            tx.execute("DELETE FROM user_secret_definitions WHERE id = ?1", [id]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&org_id, actor, "secret.definition_deleted", "user_secret_definition", id).details(json!({ "name": name })))?;
            Ok(values)
        })
    }

    /// `actor`'s current value of a credential, as `(secret, version)`.
    pub fn my_user_secret(&self, actor: &Actor, definition_id: &str) -> Result<Option<(Id, i64)>> {
        self.read(|c| personal_value(c, definition_id, actor.id_str()))
    }

    /// Record `actor`'s first value of a credential, already in the vault under `id`, version 1.
    pub fn create_user_secret(&self, actor: &Actor, id: &Id, definition_id: &Id) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let (org_id, name): (String, String) = tx.query_row("SELECT org_id, name FROM user_secret_definitions WHERE id = ?1", [definition_id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Credential"))?;
            tx.execute(
                "INSERT INTO secrets (id, org_id, scope, owner_user_id, definition_id, name, latest_version, created_at, updated_at) VALUES (?1, ?2, 'user', ?3, ?4, ?5, 1, ?6, ?6)",
                params![id, org_id, actor.id_str(), definition_id, name, sql::ts(now)],
            )
            .map_err(|e| name_taken(e, &name))?;
            insert_version(tx, now, actor, id, 1)?;
            ledger::record(tx, now, Entry::new(&org_id, actor, "secret.user_value_set", "secret", id).details(json!({ "name": name })))
        })
    }

    /// Remove `actor`'s value of a credential, returning what to remove from the vault.
    pub fn clear_user_secret(
        &self,
        actor: &Actor,
        definition_id: &Id,
    ) -> Result<Option<(Id, i64)>> {
        board_only(actor)?;
        self.write(|tx, now| {
            let Some((id, version)) = personal_value(tx, definition_id, actor.id_str())? else {
                return Ok(None);
            };
            let org_id: String = tx
                .query_row("SELECT org_id FROM secrets WHERE id = ?1", [&id], |r| {
                    r.get(0)
                })
                .map_err(sql::err)?;
            tx.execute(
                "UPDATE secrets SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1",
                params![id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&org_id, actor, "secret.user_value_cleared", "secret", &id),
            )?;
            Ok(Some((id, version)))
        })
    }

    // ─── Bindings ────────────────────────────────────────────────────────

    /// What's bound to an agent or project. `missing` is for `viewer`'s own value.
    pub fn secret_bindings(
        &self,
        viewer: &Actor,
        target: BindingTarget,
        target_id: &str,
    ) -> Result<Vec<Binding>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT b.id, b.target_type, b.target_id, b.env_key, b.required, b.secret_id, b.definition_id, COALESCE(s.name, d.name, '') AS name
                     FROM secret_bindings b
                     LEFT JOIN secrets s ON s.id = b.secret_id
                     LEFT JOIN user_secret_definitions d ON d.id = b.definition_id
                     WHERE b.target_type = ?1 AND b.target_id = ?2 ORDER BY b.env_key",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(params![target.as_str(), target_id], |r| {
                    Ok(Binding {
                        id: r.get("id")?,
                        target_type: sql::get_enum(r, "target_type", BindingTarget::parse)?,
                        target_id: r.get("target_id")?,
                        env_key: r.get("env_key")?,
                        required: sql::get_bool(r, "required")?,
                        secret_id: r.get("secret_id")?,
                        definition_id: r.get("definition_id")?,
                        name: r.get("name")?,
                        missing: false,
                    })
                })
                .map_err(sql::err)?;
            let mut list: Vec<Binding> = rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            for b in &mut list {
                if let Some(d) = &b.definition_id {
                    b.missing = personal_value(c, d, viewer.id_str())?.is_none();
                }
            }
            Ok(list)
        })
    }

    /// Put a secret in one variable of an agent's or project's runs. Everything
    /// named must be in `org_id`; one binding per variable per target.
    pub fn bind_secret(&self, actor: &Actor, new: NewBinding) -> Result<Binding> {
        board_only(actor)?;
        validate_env_key(&new.env_key)?;
        if new.secret_id.is_some() == new.definition_id.is_some() {
            return Err(OrgError::invalid(
                "Bind either a company secret or a personal credential",
            ));
        }
        let id = self.write(|tx, now| {
            let target_org = match new.target_type {
                BindingTarget::Agent => load_agent(tx, &new.target_id)?.org_id,
                BindingTarget::Project => load_project(tx, &new.target_id)?.org_id,
            };
            if target_org != new.org_id {
                return Err(OrgError::invalid("That agent or project belongs to another org"));
            }
            if let Some(s) = &new.secret_id {
                if load_secret(tx, s)?.org_id != new.org_id {
                    return Err(OrgError::not_found("Secret"));
                }
            }
            if let Some(d) = &new.definition_id {
                let org: Option<String> = tx.query_row("SELECT org_id FROM user_secret_definitions WHERE id = ?1", [d], |r| r.get(0)).optional().map_err(sql::err)?;
                if org.as_deref() != Some(new.org_id.as_str()) {
                    return Err(OrgError::not_found("Credential"));
                }
            }
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO secret_bindings (id, org_id, target_type, target_id, env_key, secret_id, definition_id, required, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![id, new.org_id, new.target_type.as_str(), new.target_id, new.env_key, new.secret_id, new.definition_id, new.required, sql::ts(now)],
            )
            .map_err(|e| match &e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => OrgError::conflict(format!("{} is already set here", new.env_key), None),
                _ => sql::err(e),
            })?;
            ledger::record(tx, now, Entry::new(&new.org_id, actor, "secret.bound", new.target_type.as_str(), &new.target_id).details(json!({ "envKey": new.env_key, "secretId": new.secret_id, "definitionId": new.definition_id })))?;
            Ok(id)
        })?;
        let list = self.secret_bindings(actor, new.target_type, &new.target_id)?;
        list.into_iter()
            .find(|b| b.id == id)
            .ok_or_else(|| OrgError::not_found("Binding"))
    }

    /// Remove a binding. Live runs keep what they started with; the next run doesn't get it.
    pub fn unbind_secret(&self, actor: &Actor, binding_id: &Id) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let (org, target_type, target_id, env_key): (String, String, String, String) = tx
                .query_row("SELECT org_id, target_type, target_id, env_key FROM secret_bindings WHERE id = ?1", [binding_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Binding"))?;
            tx.execute("DELETE FROM secret_bindings WHERE id = ?1", [binding_id]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&org, actor, "secret.unbound", &target_type, &target_id).details(json!({ "envKey": env_key })))
        })
    }

    // ─── Delivery ────────────────────────────────────────────────────────

    /// What one run should receive: the agent's and its project's bindings
    /// merged. Personal credentials use `owner`'s value and no one else's.
    pub fn run_secret_refs(
        &self,
        agent_id: &str,
        project_id: Option<&str>,
        owner: &str,
    ) -> Result<Vec<RunSecretRef>> {
        self.read(|c| {
            let project = match project_id {
                Some(p) => target_refs(c, BindingTarget::Project, p, owner)?,
                None => Vec::new(),
            };
            Ok(merge_refs(
                project,
                target_refs(c, BindingTarget::Agent, agent_id, owner)?,
            ))
        })
    }

    /// Record that a run received these secrets: Ledger names only, and `last_resolved_at`.
    pub fn record_secret_delivery(
        &self,
        org_id: &str,
        agent_id: &str,
        run_id: &str,
        delivered: &[RunSecretRef],
    ) -> Result<()> {
        self.write(|tx, now| {
            for r in delivered {
                let Some(secret) = &r.secret_id else { continue };
                tx.execute(
                    "UPDATE secrets SET last_resolved_at = ?2 WHERE id = ?1",
                    params![secret, sql::ts(now)],
                )
                .map_err(sql::err)?;
                ledger::record(
                    tx,
                    now,
                    Entry::new(org_id, &Actor::System, "secret.delivered", "secret", secret)
                        .agent(agent_id)
                        .run(run_id)
                        .details(
                            json!({ "name": r.name, "envKey": r.env_key, "version": r.version }),
                        ),
                )?;
            }
            Ok(())
        })
    }

    // ─── Agent API keys ──────────────────────────────────────────────────

    /// An agent's keys, newest first, revoked ones included.
    pub fn agent_api_keys(&self, agent_id: &str) -> Result<Vec<AgentApiKey>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT * FROM agent_api_keys WHERE agent_id = ?1 ORDER BY created_at DESC, id",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([agent_id], row_to_key).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Store a new key by its hash. Not for an agent awaiting approval or terminated.
    pub fn create_agent_api_key(
        &self,
        actor: &Actor,
        agent_id: &Id,
        name: &str,
        key_hash: &str,
    ) -> Result<AgentApiKey> {
        board_only(actor)?;
        let name = clean_name(name)?;
        self.write(|tx, now| {
            let agent = load_agent(tx, agent_id)?;
            if matches!(agent.status, AgentStatus::Terminated | AgentStatus::PendingApproval) {
                return Err(OrgError::conflict(format!("{} can't have keys while {}", agent.name, agent.status), None));
            }
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO agent_api_keys (id, org_id, agent_id, name, key_hash, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, agent.org_id, agent_id, name, key_hash, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&agent.org_id, actor, "agent.key_created", "agent", agent_id).agent(agent_id).details(json!({ "keyId": id, "name": name })))?;
            tx.query_row("SELECT * FROM agent_api_keys WHERE id = ?1", [&id], row_to_key).map_err(sql::err)
        })
    }

    /// Revoke a key for good. Revoking twice changes nothing.
    pub fn revoke_agent_api_key(&self, actor: &Actor, key_id: &Id) -> Result<AgentApiKey> {
        board_only(actor)?;
        self.write(|tx, now| {
            let key = tx.query_row("SELECT * FROM agent_api_keys WHERE id = ?1", [key_id], row_to_key).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Key"))?;
            let changed = tx.execute("UPDATE agent_api_keys SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL", params![key_id, sql::ts(now)]).map_err(sql::err)?;
            if changed > 0 {
                ledger::record(tx, now, Entry::new(&key.org_id, actor, "agent.key_revoked", "agent", &key.agent_id).agent(&key.agent_id).details(json!({ "keyId": key_id, "name": key.name })))?;
            }
            tx.query_row("SELECT * FROM agent_api_keys WHERE id = ?1", [key_id], row_to_key).map_err(sql::err)
        })
    }

    /// Who a key hash acts for, and mark it used. `None` for an unknown or
    /// revoked key, or an agent that's terminated or awaiting approval.
    pub fn use_agent_api_key(&self, key_hash: &str) -> Result<Option<ApiKeyOwner>> {
        self.write(|tx, now| {
            let owner: Option<ApiKeyOwner> = tx
                .query_row(
                    "SELECT k.id, k.agent_id, k.org_id FROM agent_api_keys k JOIN agents a ON a.id = k.agent_id
                     WHERE k.key_hash = ?1 AND k.revoked_at IS NULL AND a.status NOT IN ('terminated', 'pending_approval')",
                    [key_hash],
                    |r| Ok(ApiKeyOwner { key_id: r.get(0)?, agent_id: r.get(1)?, org_id: r.get(2)? }),
                )
                .optional()
                .map_err(sql::err)?;
            if let Some(o) = &owner {
                tx.execute("UPDATE agent_api_keys SET last_used_at = ?2 WHERE id = ?1", params![o.key_id, sql::ts(now)]).map_err(sql::err)?;
            }
            Ok(owner)
        })
    }
}

fn row_to_key(r: &Row<'_>) -> rusqlite::Result<AgentApiKey> {
    Ok(AgentApiKey {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        agent_id: r.get("agent_id")?,
        name: r.get("name")?,
        last_used_at: sql::get_ts_opt(r, "last_used_at")?,
        revoked_at: sql::get_ts_opt(r, "revoked_at")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}
