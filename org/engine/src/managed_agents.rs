//! Anthropic Managed Agents setup (feature `agents/managed-agent-setup`).
//! The Board picks a company secret that holds `ANTHROPIC_API_KEY`; Kite
//! probes, creates or adopts a locked-down Agent and Environment and stores a
//! profile that pins the Agent version.
//!
//! A probe is read-only: it returns a preview and persists nothing. The key is
//! never in a profile, an error or a log.

use std::collections::HashSet;

use serde_json::Value;

use org_core::managed_agents::{self as rules, ManagedAgentProfile, ManagedAgentSetup};
use org_core::{Actor, OrgError, Result};

use crate::ports::ManagedProvider;
use crate::{Engine, OrgEvent};

/// The most pages one provider collection may span. Anthropic pages in tens of
/// records, so this is far beyond any real collection; it only bounds a
/// misbehaving server that never stops offering a next page.
const MAX_PAGES: usize = 100;

/// List every page of a provider collection.
///
/// `next_page` comes from the server, so it must not be trusted to advance:
/// a repeated cursor is an error (a server bug would otherwise loop forever),
/// and so is more than [`MAX_PAGES`] pages.
async fn list_all(
    provider: &dyn ManagedProvider,
    key: &org_core::secrets::SecretValue,
    path: &str,
) -> Result<Vec<Value>, String> {
    let mut rows = Vec::new();
    let mut page: Option<String> = None;
    let mut seen: HashSet<String> = HashSet::new();
    for _ in 0..MAX_PAGES {
        let url = match &page {
            Some(p) => format!(
                "{path}{}page={}",
                if path.contains('?') { '&' } else { '?' },
                p
            ),
            None => path.to_string(),
        };
        let body = provider.get(key, &url).await?;
        if let Some(items) = body["data"].as_array() {
            rows.extend(items.iter().cloned());
        }
        let next = body["next_page"]
            .as_str()
            .filter(|p| !p.is_empty())
            .map(str::to_string);
        match next {
            None => return Ok(rows),
            Some(next) => {
                if !seen.insert(next.clone()) {
                    return Err(format!(
                        "The provider repeated pagination cursor {next:?}; stopping instead of looping"
                    ));
                }
                page = Some(next);
            }
        }
    }
    Err(format!(
        "The provider returned more than {MAX_PAGES} pages; stopping instead of looping"
    ))
}

impl Engine {
    /// Probe, create or adopt a managed-agent profile.
    pub async fn setup_managed_agent(
        &self,
        actor: &Actor,
        input: &ManagedAgentSetup,
    ) -> Result<ManagedAgentProfile> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board sets up a Managed Agent",
            ));
        }
        let input = rules::validate(input)?;
        let provider =
            self.config.managed.as_deref().ok_or_else(|| {
                OrgError::invalid("Managed Agents aren't available in this build")
            })?;
        let secret = self
            .store
            .secrets(&input.org_id)?
            .into_iter()
            .find(|s| s.id == input.api_key_secret || s.name == input.api_key_secret)
            .ok_or_else(|| OrgError::invalid("That company secret doesn't exist"))?;
        let key = self
            .read_secret_value(&secret.id, secret.latest_version)
            .await?;

        let environment = match &input.environment_id {
            Some(id) => provider
                .get(&key, &format!("/v1/environments/{id}"))
                .await
                .map_err(keyless)?,
            None => match rules::by_profile(
                &list_all(provider, &key, "/v1/environments")
                    .await
                    .map_err(keyless)?,
                &input.profile_key,
                "Environment",
            )? {
                Some(v) => v.clone(),
                None if input.probe => {
                    return Err(OrgError::invalid(
                        "Probe found no matching Anthropic Environment",
                    ))
                }
                None => provider
                    .post(
                        &key,
                        "/v1/environments",
                        rules::new_environment(&input.display_name, &input.profile_key),
                    )
                    .await
                    .map_err(keyless)?,
            },
        };
        rules::check_environment(&environment)?;

        let agent = match &input.agent_id {
            Some(id) => provider
                .get(&key, &format!("/v1/agents/{id}"))
                .await
                .map_err(keyless)?,
            None => match rules::by_profile(
                &list_all(provider, &key, "/v1/agents")
                    .await
                    .map_err(keyless)?,
                &input.profile_key,
                "Agent",
            )? {
                Some(v) => v.clone(),
                None if input.probe => {
                    return Err(OrgError::invalid("Probe found no matching Anthropic Agent"))
                }
                None => provider
                    .post(
                        &key,
                        "/v1/agents",
                        rules::new_agent(&input.display_name, &input.model, &input.profile_key),
                    )
                    .await
                    .map_err(keyless)?,
            },
        };
        rules::check_agent(&agent, &input.model)?;
        let agent_id = agent["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| OrgError::invalid("Anthropic returned no Agent id"))?
            .to_string();
        let environment_id = environment["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| OrgError::invalid("Anthropic returned no Environment id"))?
            .to_string();

        let versions = list_all(provider, &key, &format!("/v1/agents/{agent_id}/versions"))
            .await
            .map_err(keyless)?;
        let version = match &input.agent_version {
            Some(v) => v.clone(),
            None => agent["version"]
                .as_i64()
                .map(|v| v.to_string())
                .or_else(|| {
                    versions
                        .last()
                        .and_then(|v| v["version"].as_i64())
                        .map(|v| v.to_string())
                })
                .ok_or_else(|| OrgError::invalid("Anthropic returned no usable Agent version"))?,
        };
        let pinned = versions
            .iter()
            .find(|v| {
                v["version"].as_i64().map(|n| n.to_string()).as_deref() == Some(version.as_str())
            })
            .ok_or_else(|| OrgError::invalid("Anthropic didn't return the pinned Agent version"))?;
        if pinned["id"].as_str() != Some(agent_id.as_str()) {
            return Err(OrgError::invalid(
                "The pinned Agent version belongs to another Agent",
            ));
        }
        rules::check_agent(pinned, &input.model)?;

        let now = chrono::Utc::now().to_rfc3339();
        let profile = ManagedAgentProfile {
            id: String::new(),
            org_id: input.org_id.clone(),
            profile_key: input.profile_key.clone(),
            display_name: input.display_name.clone(),
            anthropic_agent_id: agent_id.clone(),
            agent_version: version.clone(),
            environment_id: environment_id.clone(),
            model: input.model.clone(),
            max_session_cost: input.max_session_cost,
            api_key_secret: secret.id.clone(),
            enabled: !input.probe,
            retention_acknowledged: input.acknowledge_retention,
            qualification: rules::qualification(&environment_id, &agent_id, &version),
            qualified_at: (!input.probe).then(|| now.clone()),
            created_at: now.clone(),
            updated_at: now,
        };
        if input.probe {
            return Ok(profile);
        }
        let saved = self.store.save_managed_agent_profile(actor, &profile)?;
        self.emit(OrgEvent::Org(input.org_id));
        Ok(saved)
    }
}

/// Keep the API key out of an error.
fn keyless(e: String) -> OrgError {
    OrgError::invalid(format!(
        "Anthropic refused the request: {}",
        e.chars().take(300).collect::<String>()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use org_core::secrets::SecretValue;
    use serde_json::json;

    /// A provider that always offers another page. `repeat` makes it hand back
    /// the same cursor forever, like a buggy server; otherwise each cursor is new.
    #[derive(Debug)]
    struct FakePages {
        calls: AtomicUsize,
        repeat: bool,
    }

    #[async_trait::async_trait]
    impl ManagedProvider for FakePages {
        async fn get(&self, _key: &SecretValue, _path: &str) -> Result<Value, String> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            let next = if self.repeat {
                "same".to_string()
            } else {
                format!("page-{n}")
            };
            Ok(json!({ "data": [{ "n": n }], "next_page": next }))
        }

        async fn post(
            &self,
            _key: &SecretValue,
            _path: &str,
            _body: Value,
        ) -> Result<Value, String> {
            unreachable!("list_all only reads")
        }
    }

    fn key() -> SecretValue {
        SecretValue::new("test-key".into()).unwrap()
    }

    #[tokio::test]
    async fn a_repeated_cursor_is_an_error_not_a_loop() {
        let provider = FakePages {
            calls: AtomicUsize::new(0),
            repeat: true,
        };
        let err = list_all(&provider, &key(), "/v1/agents").await.unwrap_err();
        assert!(err.contains("repeated pagination cursor"), "{err}");
        // The first page offers the cursor, the second repeats it: stop there.
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn pagination_stops_at_the_page_cap() {
        let provider = FakePages {
            calls: AtomicUsize::new(0),
            repeat: false,
        };
        let err = list_all(&provider, &key(), "/v1/agents").await.unwrap_err();
        assert!(err.contains(&format!("{MAX_PAGES} pages")), "{err}");
        assert_eq!(provider.calls.load(Ordering::SeqCst), MAX_PAGES);
    }
}
