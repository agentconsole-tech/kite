//! Webhook triggers for routines, store v41 `routine_webhooks` and
//! `routine_webhook_receipts` (rules: `org_core::webhooks`). The signing
//! secret is never here: the engine keeps it in the Keychain under the
//! webhook's id and `secret_version`. Receipts hold a hash of each accepted
//! signature so a signed delivery fires once.

use std::collections::BTreeMap;

use org_core::routines::{RoutineSource, RoutineStatus};
use org_core::webhooks::{self, WebhookSigning};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::ledger::{self, Entry};
use crate::routines::{board_only, fire_in_tx, load, RoutineRun};
use crate::{sql, OrgStore};

/// A webhook trigger, as the Routine page lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineWebhook {
    pub id: Id,
    pub org_id: Id,
    pub routine_id: Id,
    pub label: String,
    /// The URL's last segment; unguessable.
    pub public_id: String,
    pub signing: WebhookSigning,
    pub replay_window_secs: i64,
    pub enabled: bool,
    /// Which Keychain version holds the secret (bumped by Rotate).
    pub secret_version: i64,
    pub last_delivery_at: Option<Timestamp>,
    /// `received`, `rejected`, `replayed`, or `inactive`.
    pub last_delivery_status: Option<String>,
    pub created_at: Timestamp,
    pub rotated_at: Option<Timestamp>,
}

fn row_to_webhook(r: &Row<'_>) -> rusqlite::Result<RoutineWebhook> {
    Ok(RoutineWebhook {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        routine_id: r.get("routine_id")?,
        label: r.get("label")?,
        public_id: r.get("public_id")?,
        signing: sql::get_enum(r, "signing", WebhookSigning::parse)?,
        replay_window_secs: r.get("replay_window_secs")?,
        enabled: sql::get_bool(r, "enabled")?,
        secret_version: r.get("secret_version")?,
        last_delivery_at: sql::get_ts_opt(r, "last_delivery_at")?,
        last_delivery_status: r.get("last_delivery_status")?,
        created_at: sql::get_ts(r, "created_at")?,
        rotated_at: sql::get_ts_opt(r, "rotated_at")?,
    })
}

fn load_webhook(c: &Connection, id: &str) -> Result<RoutineWebhook> {
    c.query_row(
        "SELECT * FROM routine_webhooks WHERE id = ?1",
        [id],
        row_to_webhook,
    )
    .optional()
    .map_err(sql::err)?
    .ok_or_else(|| OrgError::not_found("Webhook"))
}

/// What a delivery did.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookOutcome {
    /// `received` (fired), `replayed` (seen before; nothing fired).
    pub status: String,
    pub run: Option<RoutineRun>,
}

impl OrgStore {
    /// Add a webhook to a routine. The engine stores its secret right after.
    pub fn create_webhook(
        &self,
        actor: &Actor,
        routine_id: &Id,
        label: &str,
        signing: WebhookSigning,
        replay_window_secs: i64,
    ) -> Result<RoutineWebhook> {
        board_only(actor)?;
        webhooks::check_settings(label, replay_window_secs)?;
        self.write(|tx, now| {
            let r = load(tx, routine_id)?;
            let id = sql::new_id();
            // Two v4 UUIDs: 244 random bits in the URL.
            let public_id = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
            tx.execute(
                "INSERT INTO routine_webhooks (id, org_id, routine_id, label, public_id, signing, replay_window_secs, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![id, r.org_id, r.id, label.trim(), public_id, signing.as_str(), replay_window_secs, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&r.org_id, actor, "routine.webhook_created", "routine", &r.id).details(json!({ "webhookId": id, "label": label.trim(), "signing": signing })))?;
            load_webhook(tx, &id)
        })
    }

    /// A routine's webhooks, oldest first.
    pub fn webhooks(&self, routine_id: &Id) -> Result<Vec<RoutineWebhook>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT * FROM routine_webhooks WHERE routine_id = ?1 ORDER BY created_at, rowid").map_err(sql::err)?;
            let rows = stmt.query_map([routine_id], row_to_webhook).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One webhook.
    pub fn webhook(&self, id: &Id) -> Result<RoutineWebhook> {
        self.read(|c| load_webhook(c, id))
    }

    /// The webhook a URL names; "not found" for anything else.
    pub fn webhook_by_public_id(&self, public_id: &str) -> Result<RoutineWebhook> {
        self.read(|c| {
            c.query_row(
                "SELECT * FROM routine_webhooks WHERE public_id = ?1",
                [public_id],
                row_to_webhook,
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found("Webhook"))
        })
    }

    /// Turn a webhook on or off.
    pub fn set_webhook_enabled(
        &self,
        actor: &Actor,
        id: &Id,
        enabled: bool,
    ) -> Result<RoutineWebhook> {
        board_only(actor)?;
        self.write(|tx, now| {
            let w = load_webhook(tx, id)?;
            tx.execute(
                "UPDATE routine_webhooks SET enabled = ?2 WHERE id = ?1",
                params![id, enabled],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    &w.org_id,
                    actor,
                    if enabled {
                        "routine.webhook_enabled"
                    } else {
                        "routine.webhook_disabled"
                    },
                    "routine",
                    &w.routine_id,
                )
                .details(json!({ "webhookId": id })),
            )?;
            load_webhook(tx, id)
        })
    }

    /// Start a new secret version (Rotate); the engine writes the new secret.
    pub fn rotate_webhook(&self, actor: &Actor, id: &Id) -> Result<RoutineWebhook> {
        board_only(actor)?;
        self.write(|tx, now| {
            let w = load_webhook(tx, id)?;
            tx.execute("UPDATE routine_webhooks SET secret_version = secret_version + 1, rotated_at = ?2 WHERE id = ?1", params![id, sql::ts(now)]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&w.org_id, actor, "routine.webhook_rotated", "routine", &w.routine_id).details(json!({ "webhookId": id })))?;
            load_webhook(tx, id)
        })
    }

    /// Delete a webhook; its URL stops working at once.
    pub fn delete_webhook(&self, actor: &Actor, id: &Id) -> Result<RoutineWebhook> {
        board_only(actor)?;
        self.write(|tx, now| {
            let w = load_webhook(tx, id)?;
            tx.execute("DELETE FROM routine_webhooks WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    &w.org_id,
                    actor,
                    "routine.webhook_deleted",
                    "routine",
                    &w.routine_id,
                )
                .details(json!({ "webhookId": id, "label": w.label })),
            )?;
            Ok(w)
        })
    }

    /// Record a refused delivery (bad signature, inactive), with a Ledger row.
    pub fn reject_webhook_delivery(&self, id: &Id, status: &str, why: &str) -> Result<()> {
        self.write(|tx, now| {
            let w = load_webhook(tx, id)?;
            tx.execute("UPDATE routine_webhooks SET last_delivery_at = ?2, last_delivery_status = ?3 WHERE id = ?1", params![id, sql::ts(now), status]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&w.org_id, &Actor::System, "routine.webhook_rejected", "routine", &w.routine_id).details(json!({ "webhookId": id, "status": status, "reason": why })))?;
            Ok(())
        })
    }

    /// Fire the webhook's routine for a delivery that passed its checks:
    /// refuses an inactive routine or webhook, accepts each `replay_key`
    /// once, and creates the task with `inputs` and the payload `appendix`.
    pub fn fire_webhook(
        &self,
        id: &Id,
        replay_key: Option<&str>,
        inputs: &BTreeMap<String, Value>,
        appendix: Option<&str>,
    ) -> Result<WebhookOutcome> {
        self.write(|tx, now| {
            let w = load_webhook(tx, id)?;
            let r = load(tx, &w.routine_id)?;
            let archived_org = crate::orgs::load_org(tx, &w.org_id)?.archived_at.is_some();
            if !w.enabled || r.status != RoutineStatus::Active || archived_org {
                return Err(OrgError::conflict("This webhook's routine isn't active", None));
            }
            let mark = |status: &str| tx.execute("UPDATE routine_webhooks SET last_delivery_at = ?2, last_delivery_status = ?3 WHERE id = ?1", params![id, sql::ts(now), status]).map_err(sql::err);
            if let Some(key) = replay_key {
                let hash: String = Sha256::digest(format!("{id}:{key}").as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
                let fresh = tx.execute("INSERT OR IGNORE INTO routine_webhook_receipts (webhook_id, key_hash, received_at) VALUES (?1, ?2, ?3)", params![id, hash, sql::ts(now)]).map_err(sql::err)?;
                if fresh == 0 {
                    mark("replayed")?;
                    return Ok(WebhookOutcome { status: "replayed".into(), run: None });
                }
            }
            mark("received")?;
            let run = fire_in_tx(tx, now, &Actor::System, &r, RoutineSource::Webhook, Some(&w.id), inputs, None, appendix)?;
            Ok(WebhookOutcome { status: "received".into(), run: Some(run) })
        })
    }
}
