//! Anthropic Managed Agents setup (`cli/src/commands/managed-agent.ts`,
//! `server/src/services/managed-agent-profiles.ts`; feature
//! `agents/managed-agent-setup`).
//!
//! Kite can **probe**, **create** or **adopt** a locked-down Anthropic Agent
//! and Environment and store a company profile that pins the Agent version.
//! The beta API is stateful: enabling it requires an explicit retention
//! acknowledgement. No provider call is made without an API key the Board
//! already stored as a company secret.
//!
//! This module is pure validation and shapes; the HTTP calls live in the
//! engine behind a port so they can be tested with a fake.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{OrgError, Result};
use crate::money::Money;

/// Anthropic API origin.
pub const ANTHROPIC_ORIGIN: &str = "https://api.anthropic.com";
/// Anthropic API version header.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
/// The Managed Agents beta header.
pub const BETA: &str = "managed-agents-2026-04-01";
/// The one qualified model for this beta.
pub const QUALIFIED_MODEL: &str = "claude-sonnet-5";
/// The locked system prompt for a Kite remote agent.
pub const SYSTEM_PROMPT: &str = "You are a Kite remote agent. Follow the current user turn and use only the custom tools supplied for that session. Kite tool authority, completion, blocking, review, and yielding are enforced by the runner. Never request or infer a Kite endpoint or credential.";

/// What the Board fills in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedAgentSetup {
    pub org_id: String,
    /// Stable company profile key.
    pub profile_key: String,
    pub display_name: String,
    /// A company secret id or name holding `ANTHROPIC_API_KEY`.
    pub api_key_secret: String,
    #[serde(default = "default_model")]
    pub model: String,
    /// Hard session ceiling in micro-dollars.
    #[serde(default = "default_ceiling")]
    pub max_session_cost: Money,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub agent_version: Option<String>,
    #[serde(default)]
    pub environment_id: Option<String>,
    /// Read-only: qualify and return a preview, persist nothing.
    #[serde(default)]
    pub probe: bool,
    /// Required to enable the stateful beta.
    #[serde(default)]
    pub acknowledge_retention: bool,
}

fn default_model() -> String {
    QUALIFIED_MODEL.into()
}

fn default_ceiling() -> Money {
    Money(1_000_000)
}

/// A stored managed-agent profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedAgentProfile {
    pub id: String,
    pub org_id: String,
    pub profile_key: String,
    pub display_name: String,
    pub anthropic_agent_id: String,
    pub agent_version: String,
    pub environment_id: String,
    pub model: String,
    pub max_session_cost: Money,
    pub api_key_secret: String,
    pub enabled: bool,
    pub retention_acknowledged: bool,
    pub qualification: Value,
    pub qualified_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

fn uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, c) in b.iter().enumerate() {
        let ok = match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        };
        if !ok {
            return false;
        }
    }
    true
}

fn agent_version(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 10
        && s.chars().all(|c| c.is_ascii_digit())
        && s.parse::<u32>().is_ok_and(|n| n > 0)
}

/// Validate and normalize a setup request.
pub fn validate(input: &ManagedAgentSetup) -> Result<ManagedAgentSetup> {
    let mut s = input.clone();
    s.profile_key = s.profile_key.trim().to_string();
    s.display_name = s.display_name.trim().to_string();
    s.api_key_secret = s.api_key_secret.trim().to_string();
    s.model = s.model.trim().to_string();
    if s.profile_key.is_empty()
        || s.profile_key.len() > 80
        || s.profile_key.chars().any(|c| c.is_whitespace())
    {
        return Err(OrgError::invalid(
            "A profile key is 1–80 characters with no spaces",
        ));
    }
    if s.display_name.is_empty() || s.display_name.len() > 120 {
        return Err(OrgError::invalid("A display name is 1–120 characters"));
    }
    if s.api_key_secret.is_empty() {
        return Err(OrgError::invalid(
            "Choose the company secret that holds ANTHROPIC_API_KEY",
        ));
    }
    if s.model != QUALIFIED_MODEL {
        return Err(OrgError::invalid(format!(
            "The qualified Managed Agents model is {QUALIFIED_MODEL}"
        )));
    }
    if s.max_session_cost.0 <= 0 {
        return Err(OrgError::invalid(
            "The session ceiling must be more than zero",
        ));
    }
    if let Some(v) = &s.agent_version {
        if !agent_version(v) {
            return Err(OrgError::invalid("An agent version is a positive integer"));
        }
    }
    if s.probe {
        s.acknowledge_retention = true;
    } else if !s.acknowledge_retention {
        return Err(OrgError::invalid(
            "Enabling Managed Agents requires acknowledging the stateful beta retention",
        ));
    }
    Ok(s)
}

/// An Anthropic Environment must be cloud, limited, with no hosts, no package
/// managers and no added packages.
pub fn check_environment(v: &Value) -> Result<()> {
    let config = &v["config"];
    let networking = &config["networking"];
    let packages = &config["packages"];
    let installed = packages
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, _)| k.as_str() != "type")
                .filter(|(_, x)| x.as_array().is_some_and(|a| !a.is_empty()))
                .count()
        })
        .unwrap_or(0);
    let ok = v["archived_at"].is_null()
        && config["type"] == "cloud"
        && networking["type"] == "limited"
        && networking["allow_mcp_servers"] == false
        && networking["allow_package_managers"] == false
        && networking["allowed_hosts"]
            .as_array()
            .is_some_and(|a| a.is_empty())
        && installed == 0;
    if !ok {
        return Err(OrgError::conflict(
            "That Anthropic Environment isn't the locked no-network, no-package profile",
            None,
        ));
    }
    Ok(())
}

/// An Anthropic Agent must have no tools, MCP servers, skills or multi-agent setup,
/// and must use the locked system prompt and model.
pub fn check_agent(v: &Value, model: &str) -> Result<()> {
    let m = v["model"]
        .as_str()
        .or_else(|| v["model"]["id"].as_str())
        .unwrap_or_default();
    let ok = v["archived_at"].is_null()
        && v["system"] == SYSTEM_PROMPT
        && m == model
        && v["tools"].as_array().is_some_and(|a| a.is_empty())
        && v["mcp_servers"].as_array().is_some_and(|a| a.is_empty())
        && v["skills"].as_array().is_some_and(|a| a.is_empty())
        && v["multiagent"].is_null();
    if !ok {
        return Err(OrgError::conflict(
            "That Anthropic Agent isn't the locked no-tools, no-MCP, no-skills profile",
            None,
        ));
    }
    Ok(())
}

/// What a successful setup stores as its qualification attestation.
pub fn qualification(environment_id: &str, agent_id: &str, version: &str) -> Value {
    json!({
        "betaVersion": BETA,
        "environmentId": environment_id,
        "agentId": agent_id,
        "agentVersion": version,
        "environmentPolicy": "limited_no_hosts_no_packages",
        "agentCapabilities": "no_tools_no_mcp_no_skills_no_multiagent",
    })
}

/// The environment Kite creates.
pub fn new_environment(name: &str, profile_key: &str) -> Value {
    json!({
        "name": format!("Kite · {name}"),
        "description": "Kite remote-agent environment: no network or added packages.",
        "config": {
            "type": "cloud",
            "networking": { "type": "limited", "allow_mcp_servers": false, "allow_package_managers": false, "allowed_hosts": [] },
            "packages": { "apt": [], "cargo": [], "gem": [], "go": [], "npm": [], "pip": [] }
        },
        "metadata": { "kite_profile": profile_key }
    })
}

/// The agent Kite creates.
pub fn new_agent(name: &str, model: &str, profile_key: &str) -> Value {
    json!({
        "name": format!("Kite · {name}"),
        "description": "Versioned Kite remote agent; the runner supplies session tools.",
        "model": model,
        "system": SYSTEM_PROMPT,
        "tools": [],
        "mcp_servers": [],
        "skills": [],
        "metadata": { "kite_profile": profile_key }
    })
}

/// A matching resource by profile key, refusing duplicates.
pub fn by_profile<'a>(
    rows: &'a [Value],
    profile_key: &str,
    label: &str,
) -> Result<Option<&'a Value>> {
    let matches: Vec<&Value> = rows
        .iter()
        .filter(|r| r["id"].is_string() && r["metadata"]["kite_profile"] == profile_key)
        .collect();
    if matches.len() > 1 {
        return Err(OrgError::conflict(
            format!(
                "More than one Anthropic {label} uses profile {profile_key}; pass an explicit id"
            ),
            None,
        ));
    }
    Ok(matches.first().copied())
}

/// A secret id or name is never a UUID requirement; the engine resolves it.
pub fn check_secret_reference(s: &str) -> Result<()> {
    if s.trim().is_empty() {
        return Err(OrgError::invalid(
            "Choose the company secret that holds ANTHROPIC_API_KEY",
        ));
    }
    Ok(())
}

/// True when a string is UUID-shaped (used by tests and provider ids).
pub fn is_uuid(s: &str) -> bool {
    uuid(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> ManagedAgentSetup {
        ManagedAgentSetup {
            org_id: "o".into(),
            profile_key: "claude-managed".into(),
            display_name: "Managed Claude".into(),
            api_key_secret: "ANTHROPIC_API_KEY".into(),
            model: QUALIFIED_MODEL.into(),
            max_session_cost: Money(1_000_000),
            agent_id: None,
            agent_version: None,
            environment_id: None,
            probe: false,
            acknowledge_retention: true,
        }
    }

    #[test]
    fn setup_is_validated() {
        assert!(validate(&setup()).is_ok());
        assert!(validate(&ManagedAgentSetup {
            profile_key: " ".into(),
            ..setup()
        })
        .is_err());
        assert!(validate(&ManagedAgentSetup {
            model: "claude-opus".into(),
            ..setup()
        })
        .is_err());
        assert!(validate(&ManagedAgentSetup {
            acknowledge_retention: false,
            ..setup()
        })
        .is_err());
        assert!(
            validate(&ManagedAgentSetup {
                probe: true,
                acknowledge_retention: false,
                ..setup()
            })
            .is_ok(),
            "probe is read-only"
        );
        assert!(validate(&ManagedAgentSetup {
            agent_version: Some("0".into()),
            ..setup()
        })
        .is_err());
    }

    #[test]
    fn environments_and_agents_must_be_locked_down() {
        let env = json!({ "archived_at": null, "config": { "type": "cloud", "networking": { "type": "limited", "allow_mcp_servers": false, "allow_package_managers": false, "allowed_hosts": [] }, "packages": { "apt": [] } } });
        assert!(check_environment(&env).is_ok());
        assert!(check_environment(&json!({ "archived_at": null, "config": { "type": "cloud", "networking": { "type": "limited", "allow_mcp_servers": true, "allow_package_managers": false, "allowed_hosts": [] }, "packages": {} } })).is_err());
        let agent = new_agent("x", QUALIFIED_MODEL, "p");
        assert!(check_agent(&agent, QUALIFIED_MODEL).is_ok());
        assert!(check_agent(&json!({ "archived_at": null, "system": SYSTEM_PROMPT, "model": QUALIFIED_MODEL, "tools": [1], "mcp_servers": [], "skills": [], "multiagent": null }), QUALIFIED_MODEL).is_err());
    }
}
