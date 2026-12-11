//! Anthropic Managed Agents HTTP client
//! (`cli/src/commands/managed-agent.ts`; feature `agents/managed-agent-setup`).
//! The beta headers and API version are fixed; the key is passed per call and
//! never appears in an error.

use std::time::Duration;

use async_trait::async_trait;
use org_core::managed_agents::{ANTHROPIC_ORIGIN, ANTHROPIC_VERSION, BETA};
use org_core::secrets::SecretValue;
use org_engine::ports::ManagedProvider;
use serde_json::Value;

/// [`ManagedProvider`] over `https://api.anthropic.com`.
#[derive(Debug, Clone)]
pub struct AnthropicManaged {
    origin: String,
    http: reqwest::Client,
}

impl Default for AnthropicManaged {
    fn default() -> Self {
        Self::at(ANTHROPIC_ORIGIN)
    }
}

impl AnthropicManaged {
    /// A client for `origin` (the real API, or a local fake in tests).
    pub fn at(origin: &str) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        AnthropicManaged {
            origin: origin.trim_end_matches('/').to_string(),
            http,
        }
    }

    fn request(
        &self,
        key: &SecretValue,
        method: reqwest::Method,
        path: &str,
    ) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{}", self.origin, path))
            .header("x-api-key", key.expose())
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("anthropic-beta", BETA)
            .header("accept", "application/json")
    }

    async fn answer(&self, res: reqwest::Response) -> Result<Value, String> {
        let status = res.status();
        if !status.is_success() {
            return Err(format!("HTTP {}", status.as_u16()));
        }
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(Value::Object(Default::default()));
        }
        res.json()
            .await
            .map_err(|e| format!("The answer wasn't JSON: {}", e.without_url()))
    }
}

#[async_trait]
impl ManagedProvider for AnthropicManaged {
    async fn get(&self, key: &SecretValue, path: &str) -> Result<Value, String> {
        let res = self
            .request(key, reqwest::Method::GET, path)
            .send()
            .await
            .map_err(|e| format!("Can't reach Anthropic: {}", e.without_url()))?;
        self.answer(res).await
    }

    async fn post(&self, key: &SecretValue, path: &str, body: Value) -> Result<Value, String> {
        let res = self
            .request(key, reqwest::Method::POST, path)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Can't reach Anthropic: {}", e.without_url()))?;
        self.answer(res).await
    }
}
