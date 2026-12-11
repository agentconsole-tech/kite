//! Secret values and agent API keys, the parts with effects
//! (`server/src/services/secrets.ts`, `server/src/services/agents.ts`,
//! `server/src/middleware/auth.ts`; features `secrets/company-secrets`,
//! `secrets/user-secrets`, `secrets/runtime-delivery`, `agents/api-keys`).
//!
//! - **Vault first, row second.** A value goes in the vault before the row that
//!   names it, and is removed again if the row is refused. A crash between the
//!   two leaves an unreachable item, never a row without a value it claims.
//! - **Delivery.** Each run reads its bound values fresh, so rotating or
//!   unbinding applies from the next run. A required value that's missing stops
//!   the run and goes to the Board: never start without it, never retry.
//! - **Redaction.** What a run reports (final text, errors, tool arguments) has
//!   its values removed before it's stored. The CLI's own transcript and the
//!   files an agent writes aren't covered: the agent's process holds the value.
//! - **API keys** are 244 random bits shown once and stored as SHA-256, enough
//!   for a key this long. They authorize [`API_KEY_METHODS`](org_core::secrets::API_KEY_METHODS)
//!   only, and act as the agent.

use std::sync::Arc;
use std::time::Duration;

use org_core::secrets::{
    redact, RunEnv, SecretValue, API_KEY_METHODS, API_KEY_PREFIX, LOCAL_BOARD,
};
use org_core::{Actor, Agent, Id, OrgError, Result, Task};
use org_store::secrets::{AgentApiKey, Secret};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::ports::SecretVault;
use crate::tools::RunContext;
use crate::Engine;

/// A Keychain prompt nobody answers can't hold up other work for longer than this.
const VAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// A new key: its record, and the key itself, shown this once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedApiKey {
    pub key: AgentApiKey,
    pub token: String,
}

fn hash_token(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn vault_error(e: String) -> OrgError {
    OrgError::storage(format!("Couldn't reach the Keychain: {e}"))
}

impl Engine {
    /// Read a stored value for Kite's own use, off the async threads. Never handed to an agent.
    pub(crate) async fn read_secret_value(&self, id: &str, version: i64) -> Result<SecretValue> {
        read_value(self.vault()?.clone(), id.to_string(), version)
            .await
            .map_err(vault_error)?
            .ok_or_else(|| {
                OrgError::conflict(
                    "The key isn't in the Keychain any more. Connect again.",
                    None,
                )
            })
    }

    fn vault(&self) -> Result<&Arc<dyn SecretVault>> {
        self.config
            .vault
            .as_ref()
            .ok_or_else(|| OrgError::invalid("Secrets aren't available here"))
    }

    /// Store a new company secret.
    pub fn create_secret(
        &self,
        actor: &Actor,
        org_id: &Id,
        name: &str,
        description: Option<&str>,
        value: SecretValue,
    ) -> Result<Secret> {
        let vault = self.vault()?;
        let id = uuid::Uuid::new_v4().to_string();
        vault.put(&id, 1, &value).map_err(vault_error)?;
        match self
            .store
            .create_secret(actor, &id, org_id, name, description)
        {
            Ok(s) => Ok(s),
            Err(e) => {
                let _ = vault.delete(&id, 1);
                Err(e)
            }
        }
    }

    /// Replace a secret's value. Runs use it from their next start; the old value is removed.
    pub fn rotate_secret(
        &self,
        actor: &Actor,
        secret_id: &Id,
        value: SecretValue,
    ) -> Result<Secret> {
        let s = self.store.secret(secret_id)?;
        if s.external_ref.is_some() {
            return Err(OrgError::invalid(
                "This secret's value lives in an outside vault: change it there",
            ));
        }
        let current = s.latest_version;
        self.rotate(actor, secret_id, current, value)?;
        self.store.secret(secret_id)
    }

    fn rotate(
        &self,
        actor: &Actor,
        secret_id: &Id,
        current: i64,
        value: SecretValue,
    ) -> Result<()> {
        let vault = self.vault()?;
        vault
            .put(secret_id, current + 1, &value)
            .map_err(vault_error)?;
        if let Err(e) = self.store.record_rotation(actor, secret_id, current) {
            let _ = vault.delete(secret_id, current + 1);
            return Err(e);
        }
        if let Err(e) = vault.delete(secret_id, current) {
            tracing::warn!(target: "kite::org", "couldn't remove an old secret version: {e}");
        }
        Ok(())
    }

    /// Delete a company secret nothing uses, and its value.
    pub fn delete_secret(&self, actor: &Actor, secret_id: &Id) -> Result<()> {
        let version = self.store.delete_secret(actor, secret_id)?;
        self.remove_value(secret_id, version);
        Ok(())
    }

    fn remove_value(&self, secret_id: &str, version: i64) {
        if let Some(v) = &self.config.vault {
            if let Err(e) = v.delete(secret_id, version) {
                tracing::warn!(target: "kite::org", "couldn't remove a secret value: {e}");
            }
        }
    }

    /// Set or replace `actor`'s own value of a personal credential.
    pub fn set_user_secret(
        &self,
        actor: &Actor,
        definition_id: &Id,
        value: SecretValue,
    ) -> Result<()> {
        match self.store.my_user_secret(actor, definition_id)? {
            Some((id, version)) => self.rotate(actor, &id, version, value),
            None => {
                let vault = self.vault()?;
                let id = uuid::Uuid::new_v4().to_string();
                vault.put(&id, 1, &value).map_err(vault_error)?;
                self.store
                    .create_user_secret(actor, &id, definition_id)
                    .inspect_err(|_| {
                        let _ = vault.delete(&id, 1);
                    })
            }
        }
    }

    /// Remove `actor`'s own value of a personal credential.
    pub fn clear_user_secret(&self, actor: &Actor, definition_id: &Id) -> Result<()> {
        if let Some((id, version)) = self.store.clear_user_secret(actor, definition_id)? {
            self.remove_value(&id, version);
        }
        Ok(())
    }

    /// Delete a personal credential nothing uses, with everyone's values.
    pub fn delete_user_secret_definition(&self, actor: &Actor, id: &Id) -> Result<()> {
        for (secret, version) in self.store.delete_user_secret_definition(actor, id)? {
            self.remove_value(&secret, version);
        }
        Ok(())
    }

    /// The values a run gets. `Err` is a sentence for the Board naming what's
    /// missing, never a value.
    pub(crate) async fn resolve_run_env(
        &self,
        agent: &Agent,
        task: &Task,
        run_id: &str,
    ) -> std::result::Result<RunEnv, String> {
        // Personal credentials are the person's who asked; agent- and routine-made tasks use the local Board's.
        let owner = match &task.created_by {
            Actor::Board(id) => id.as_str(),
            _ => LOCAL_BOARD,
        };
        let refs = self
            .store
            .run_secret_refs(&agent.id, task.project_id.as_deref(), owner)
            .map_err(|e| e.to_string())?;
        // Observability variables (and their headers secret) come first; bound secrets may override.
        let mut env = self
            .observability_env(agent, task)
            .await
            .map_err(|e| format!("Couldn't set up observability: {e}"))?;
        if refs.is_empty() && env.is_empty() {
            return Ok(RunEnv::default());
        }
        let mut delivered = Vec::with_capacity(refs.len());
        for r in refs {
            // A secret kept in an outside vault is read with its CLI now; nothing is stored.
            let external = match &r.secret_id {
                Some(id) => self.store.secret(id).ok().and_then(|s| s.external_ref),
                None => None,
            };
            let value = match (&r.secret_id, &self.config.vault, external) {
                (Some(_), _, Some(reference)) => Some(
                    self.read_vault(&reference)
                        .await
                        .map_err(|e| format!("Couldn't read {} for {}: {e}", r.name, r.env_key))?,
                ),
                (Some(id), Some(vault), None) => read_value(vault.clone(), id.clone(), r.version)
                    .await
                    .map_err(|e| {
                        format!(
                            "Couldn't read {} from the Keychain for {}: {e}.",
                            r.name, r.env_key
                        )
                    })?,
                _ => None,
            };
            match value {
                Some(v) => {
                    env.retain(|(k, _)| k != &r.env_key);
                    env.push((r.env_key.clone(), v));
                    delivered.push(r);
                }
                None if r.required => {
                    return Err(format!(
                        "{} needs {} ({}), which has no value.",
                        agent.name, r.env_key, r.name
                    ))
                }
                None => {}
            }
        }
        let env = RunEnv(env);
        self.run_values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(run_id.to_string(), env.values());
        self.store
            .record_secret_delivery(&task.org_id, &agent.id, run_id, &delivered)
            .map_err(|e| e.to_string())?;
        Ok(env)
    }

    pub(crate) fn forget_run_values(&self, run_id: &str) {
        self.run_values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(run_id);
    }

    /// `text` without the values this run holds.
    pub(crate) fn redact_for_run(&self, run_id: &str, text: &str) -> String {
        match self
            .run_values
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(run_id)
        {
            Some(values) => redact(text, values),
            None => text.to_string(),
        }
    }

    /// Tool arguments without the values this run holds, at any depth.
    pub(crate) fn redact_params(&self, run_id: &str, params: Value) -> Value {
        let map = self.run_values.lock().unwrap_or_else(|p| p.into_inner());
        match map.get(run_id) {
            Some(values) => redact_value(params, values),
            None => params,
        }
    }

    // ─── Agent API keys ──────────────────────────────────────────────────

    /// Create a named key for an agent. The returned token is never available again.
    pub fn create_api_key(
        &self,
        actor: &Actor,
        agent_id: &Id,
        name: &str,
    ) -> Result<CreatedApiKey> {
        // Two v4 UUIDs: 244 random bits.
        let token = format!(
            "{API_KEY_PREFIX}{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let key = self
            .store
            .create_agent_api_key(actor, agent_id, name, &hash_token(&token))?;
        Ok(CreatedApiKey { key, token })
    }

    /// Who an API key acts for, if it may make this call. An unknown key and a
    /// revoked one get the same answer.
    pub(crate) fn api_key_context(&self, token: &str, method: &str) -> Result<RunContext> {
        let owner = self
            .store
            .use_agent_api_key(&hash_token(token))?
            .ok_or_else(|| OrgError::forbidden("This key isn't valid"))?;
        if !API_KEY_METHODS.contains(&method) {
            return Err(OrgError::forbidden(format!(
                "An API key can't call {method}; that needs a live run"
            )));
        }
        Ok(RunContext {
            run_id: format!("key:{}", owner.key_id),
            agent_id: owner.agent_id,
            org_id: owner.org_id,
            task_id: None,
            workdir: Default::default(),
        })
    }
}

fn redact_value(v: Value, values: &[String]) -> Value {
    match v {
        Value::String(s) => Value::String(redact(&s, values)),
        Value::Array(a) => Value::Array(a.into_iter().map(|x| redact_value(x, values)).collect()),
        Value::Object(o) => Value::Object(
            o.into_iter()
                .map(|(k, x)| (k, redact_value(x, values)))
                .collect(),
        ),
        other => other,
    }
}

/// Read off the async threads: a Keychain call can sit on a permission prompt.
pub(crate) async fn read_value(
    vault: Arc<dyn SecretVault>,
    id: String,
    version: i64,
) -> std::result::Result<Option<SecretValue>, String> {
    let job = tokio::task::spawn_blocking(move || vault.get(&id, version));
    match tokio::time::timeout(VAULT_TIMEOUT, job).await {
        Ok(Ok(result)) => result,
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("no answer from the Keychain".into()),
    }
}
