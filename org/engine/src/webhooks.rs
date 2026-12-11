//! Webhook triggers for routines in the engine (feature `routines/triggers`;
//! rules `org_core::webhooks`, rows `org_store::webhooks`, listener
//! `org_api::webhooks`). The signing secret is made here, shown once, and kept
//! in the vault under `routine-webhook:<id>` at the webhook's secret version;
//! Rotate writes a new version and removes the old one. A delivery is checked
//! (size, signature, replay), its payload goes through the prompt-injection
//! guard before it reaches the task, and the routine fires with `source:
//! webhook`. Refusals are recorded on the webhook and in the Ledger.

use org_core::secrets::SecretValue;
use org_core::webhooks::{self, Delivery, WebhookSigning};
use org_core::{Actor, Id, OrgError, Result};
use org_store::webhooks::{RoutineWebhook, WebhookOutcome};
use serde::Serialize;

use crate::{Engine, OrgEvent};

/// A webhook with its URL (`None` until the listener is up).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookView {
    #[serde(flatten)]
    pub webhook: RoutineWebhook,
    pub url: Option<String>,
    /// How to call it, worded for the signing mode.
    pub how: String,
}

/// A webhook and its secret, returned once on create and rotate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookSecret {
    pub view: WebhookView,
    pub secret: String,
}

fn vault_key(id: &str) -> String {
    format!("routine-webhook:{id}")
}

fn new_secret() -> String {
    format!(
        "kw_{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// How to sign a call, for the Routine page.
fn how(signing: WebhookSigning) -> String {
    match signing {
        WebhookSigning::Bearer => "POST JSON with the header Authorization: Bearer <secret>.".into(),
        WebhookSigning::Hmac => "POST JSON with X-Kite-Timestamp: <unix seconds> and X-Kite-Signature: sha256=<hex HMAC-SHA256 of \"<timestamp>.<body>\" with the secret>. Each signature works once, within the replay window.".into(),
        WebhookSigning::Github => "Use as a GitHub (or Sentry) webhook: content type application/json, the secret as its secret. It checks X-Hub-Signature-256.".into(),
    }
}

impl Engine {
    /// Where the webhook listener answers; set by whoever started it.
    pub fn set_webhook_base(&self, base: Option<String>) {
        *self.webhook_base.lock().unwrap_or_else(|p| p.into_inner()) = base;
    }

    fn view(&self, w: RoutineWebhook) -> WebhookView {
        let url = self
            .webhook_base
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .map(|b| format!("{b}/hooks/{}", w.public_id));
        WebhookView {
            how: how(w.signing),
            url,
            webhook: w,
        }
    }

    fn webhook_vault(&self) -> Result<&std::sync::Arc<dyn crate::ports::SecretVault>> {
        self.config.vault.as_ref().ok_or_else(|| {
            OrgError::invalid("Secrets are off on this Mac, so webhooks can't be signed")
        })
    }

    /// A routine's webhooks with their URLs.
    pub fn webhooks(&self, routine_id: &Id) -> Result<Vec<WebhookView>> {
        Ok(self
            .store
            .webhooks(routine_id)?
            .into_iter()
            .map(|w| self.view(w))
            .collect())
    }

    /// Add a webhook; the secret is in the answer and nowhere readable later.
    pub fn create_webhook(
        &self,
        actor: &Actor,
        routine_id: &Id,
        label: &str,
        signing: WebhookSigning,
        replay_window_secs: Option<i64>,
    ) -> Result<WebhookSecret> {
        let vault = self.webhook_vault()?.clone();
        let w = self.store.create_webhook(
            actor,
            routine_id,
            label,
            signing,
            replay_window_secs.unwrap_or(webhooks::DEFAULT_REPLAY_WINDOW_SECS),
        )?;
        let secret = new_secret();
        if let Err(e) = vault.put(
            &vault_key(&w.id),
            w.secret_version,
            &SecretValue::new(secret.clone())?,
        ) {
            let _ = self.store.delete_webhook(actor, &w.id);
            return Err(OrgError::storage(format!(
                "Couldn't save the webhook's secret: {e}"
            )));
        }
        self.emit(OrgEvent::Org(w.org_id.clone()));
        Ok(WebhookSecret {
            view: self.view(w),
            secret,
        })
    }

    /// New secret; the old one stops working at once.
    pub fn rotate_webhook(&self, actor: &Actor, id: &Id) -> Result<WebhookSecret> {
        let vault = self.webhook_vault()?.clone();
        let old = self.store.webhook(id)?;
        let w = self.store.rotate_webhook(actor, id)?;
        let secret = new_secret();
        vault
            .put(
                &vault_key(id),
                w.secret_version,
                &SecretValue::new(secret.clone())?,
            )
            .map_err(|e| OrgError::storage(format!("Couldn't save the new secret: {e}")))?;
        let _ = vault.delete(&vault_key(id), old.secret_version);
        self.emit(OrgEvent::Org(w.org_id.clone()));
        Ok(WebhookSecret {
            view: self.view(w),
            secret,
        })
    }

    /// Turn a webhook on or off.
    pub fn set_webhook_enabled(
        &self,
        actor: &Actor,
        id: &Id,
        enabled: bool,
    ) -> Result<WebhookView> {
        let w = self.store.set_webhook_enabled(actor, id, enabled)?;
        self.emit(OrgEvent::Org(w.org_id.clone()));
        Ok(self.view(w))
    }

    /// Delete a webhook and its secret.
    pub fn delete_webhook(&self, actor: &Actor, id: &Id) -> Result<()> {
        let w = self.store.delete_webhook(actor, id)?;
        if let Ok(v) = self.webhook_vault() {
            let _ = v.delete(&vault_key(id), w.secret_version);
        }
        self.emit(OrgEvent::Org(w.org_id));
        Ok(())
    }

    /// One delivery to `/hooks/<public_id>`. Unknown URLs are "not found";
    /// a bad signature or an inactive routine is refused and recorded.
    pub async fn receive_webhook(
        &self,
        public_id: &str,
        d: Delivery<'_>,
    ) -> Result<WebhookOutcome> {
        let w = self.store.webhook_by_public_id(public_id)?;
        if d.body.len() > webhooks::MAX_BODY {
            self.store
                .reject_webhook_delivery(&w.id, "rejected", "body too large")?;
            return Err(OrgError::invalid("The body is too large (256 KB at most)"));
        }
        let secret = crate::secrets::read_value(
            self.webhook_vault()?.clone(),
            vault_key(&w.id),
            w.secret_version,
        )
        .await
        .map_err(OrgError::storage)?
        .ok_or_else(|| OrgError::storage("The webhook's secret is missing; rotate it"))?;
        let replay = match webhooks::verify(
            w.signing,
            secret.expose(),
            &d,
            chrono::Utc::now(),
            w.replay_window_secs,
        ) {
            Ok(k) => k,
            Err(e) => {
                self.store
                    .reject_webhook_delivery(&w.id, "rejected", &e.to_string())?;
                self.emit(OrgEvent::Org(w.org_id.clone()));
                return Err(e);
            }
        };
        let payload = match webhooks::parse_body(d.body) {
            Ok(p) => p,
            Err(e) => {
                self.store
                    .reject_webhook_delivery(&w.id, "rejected", &e.to_string())?;
                return Err(e);
            }
        };
        let appendix = match webhooks::payload_appendix(&payload) {
            Some(a) => Some(
                self.guard_incoming(
                    &w.org_id,
                    &format!("the webhook {}", w.label),
                    &a,
                    None,
                    None,
                )
                .await?
                .text,
            ),
            None => None,
        };
        let out = match self.store.fire_webhook(
            &w.id,
            replay.as_deref(),
            &webhooks::inputs_of(&payload),
            appendix.as_deref(),
        ) {
            Ok(o) => o,
            Err(e) => {
                self.store
                    .reject_webhook_delivery(&w.id, "inactive", &e.to_string())?;
                self.emit(OrgEvent::Org(w.org_id.clone()));
                return Err(e);
            }
        };
        if let Some(t) = out.run.as_ref().and_then(|r| r.task_id.clone()) {
            self.emit(OrgEvent::Task(t));
        }
        self.emit(OrgEvent::Org(w.org_id));
        self.poke();
        Ok(out)
    }
}
