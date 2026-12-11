//! Local plugin rows (`plugins`, `plugin_config`; features
//! `plugins/*`). Installation and lifecycle are instance-level; configuration
//! is per company. Board-only writes, each with a Ledger entry.
//!
//! The manifest and path come from `org_engine::plugins::install`; this module
//! only stores them. Pages and files are read by the engine, never here.

use org_core::plugins::{Plugin, PluginManifest};
use org_core::{Actor, Id, OrgError, Result};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::{json, Value};

use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden(
            "Only the Board installs or configures plugins",
        ))
    }
}

fn row_to_plugin(r: &Row<'_>) -> rusqlite::Result<Plugin> {
    let manifest: String = r.get("manifest")?;
    Ok(Plugin {
        id: r.get("id")?,
        name: r.get("name")?,
        version: r.get("version")?,
        description: r.get("description")?,
        path: r.get("path")?,
        enabled: sql::get_bool(r, "enabled")?,
        manifest: serde_json::from_str(&manifest).unwrap_or_else(|_| PluginManifest {
            name: "broken".into(),
            version: "0".into(),
            description: None,
            contributions: Default::default(),
        }),
        installed_at: r.get("installed_at")?,
        updated_at: r.get("updated_at")?,
    })
}

impl OrgStore {
    /// Every installed plugin, by name.
    pub fn plugins(&self) -> Result<Vec<Plugin>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM plugins ORDER BY name COLLATE NOCASE")
                .map_err(sql::err)?;
            let rows = stmt.query_map([], row_to_plugin).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One plugin by id.
    pub fn plugin(&self, id: &str) -> Result<Plugin> {
        self.read(|c| {
            c.query_row("SELECT * FROM plugins WHERE id = ?1", [id], row_to_plugin)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Plugin"))
        })
    }

    /// Install or reinstall a plugin by name (same name updates the path and manifest).
    pub fn save_plugin(
        &self,
        actor: &Actor,
        path: &str,
        manifest: &PluginManifest,
    ) -> Result<Plugin> {
        board_only(actor)?;
        self.write(|tx, now| {
            let existing: Option<String> = tx.query_row("SELECT id FROM plugins WHERE name = ?1", [&manifest.name], |r| r.get(0)).optional().map_err(sql::err)?;
            let id = existing.unwrap_or_else(sql::new_id);
            let text = serde_json::to_string(manifest).map_err(|e| OrgError::storage(e.to_string()))?;
            if tx.query_row("SELECT 1 FROM plugins WHERE id = ?1", [&id], |_| Ok(())).optional().map_err(sql::err)?.is_some() {
                tx.execute("UPDATE plugins SET version = ?2, description = ?3, path = ?4, manifest = ?5, updated_at = ?6 WHERE id = ?1", params![id, manifest.version, manifest.description, path, text, sql::ts(now)]).map_err(sql::err)?;
            } else {
                tx.execute("INSERT INTO plugins (id, name, version, description, path, manifest, enabled, installed_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?7)", params![id, manifest.name, manifest.version, manifest.description, path, text, sql::ts(now)]).map_err(sql::err)?;
            }
            ledger::record(tx, now, Entry::new("", actor, "plugin.installed", "plugin", &id).details(json!({ "name": manifest.name, "version": manifest.version })))?;
            tx.query_row("SELECT * FROM plugins WHERE id = ?1", [&id], row_to_plugin).map_err(sql::err)
        })
    }

    /// Enable or disable a plugin.
    pub fn set_plugin_enabled(&self, actor: &Actor, id: &Id, enabled: bool) -> Result<Plugin> {
        board_only(actor)?;
        self.write(|tx, now| {
            let p = tx
                .query_row("SELECT * FROM plugins WHERE id = ?1", [id], row_to_plugin)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Plugin"))?;
            tx.execute(
                "UPDATE plugins SET enabled = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, enabled as i64, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    "",
                    actor,
                    if enabled {
                        "plugin.enabled"
                    } else {
                        "plugin.disabled"
                    },
                    "plugin",
                    id,
                )
                .details(json!({ "name": p.name })),
            )?;
            tx.query_row("SELECT * FROM plugins WHERE id = ?1", [id], row_to_plugin)
                .map_err(sql::err)
        })
    }

    /// Remove a plugin and its configuration.
    pub fn remove_plugin(&self, actor: &Actor, id: &Id) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let p = tx
                .query_row("SELECT * FROM plugins WHERE id = ?1", [id], row_to_plugin)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Plugin"))?;
            tx.execute("DELETE FROM plugins WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new("", actor, "plugin.removed", "plugin", id)
                    .details(json!({ "name": p.name })),
            )?;
            Ok(())
        })
    }

    /// A company's saved configuration for a plugin (`{}` when none).
    pub fn plugin_config(&self, plugin_id: &str, org_id: &str) -> Result<Value> {
        self.read(|c| {
            let text: Option<String> = c
                .query_row(
                    "SELECT config FROM plugin_config WHERE plugin_id = ?1 AND org_id = ?2",
                    params![plugin_id, org_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?;
            Ok(text
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_else(|| json!({})))
        })
    }

    /// Save a company's configuration (validated by the caller).
    pub fn set_plugin_config(
        &self,
        actor: &Actor,
        plugin_id: &Id,
        org_id: &Id,
        config: &Value,
    ) -> Result<()> {
        board_only(actor)?;
        let text = serde_json::to_string(config).map_err(|e| OrgError::storage(e.to_string()))?;
        self.write(|tx, now| {
            let p = tx.query_row("SELECT * FROM plugins WHERE id = ?1", [plugin_id], row_to_plugin).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Plugin"))?;
            tx.execute(
                "INSERT INTO plugin_config (plugin_id, org_id, config, updated_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (plugin_id, org_id) DO UPDATE SET config = excluded.config, updated_at = excluded.updated_at",
                params![plugin_id, org_id, text, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "plugin.configured", "plugin", plugin_id).details(json!({ "name": p.name })))?;
            Ok(())
        })
    }
}
