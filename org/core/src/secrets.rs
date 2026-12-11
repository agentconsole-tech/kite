//! Secrets and agent API keys: pure rules (`doc/SPEC-implementation.md`,
//! `server/src/services/secrets.ts`, `server/src/services/agents.ts`; features
//! `secrets/company-secrets`, `secrets/user-secrets`, `secrets/runtime-delivery`,
//! `agents/api-keys`).
//!
//! - A value travels only as [`SecretValue`](crate::secrets::SecretValue), which can't be printed or serialized
//!   by accident. Rows in SQLite hold names and versions, never values.
//! - A binding puts a secret in one environment variable of an agent's or a
//!   project's runs. Names that could take over the CLI's process are refused.
//! - Agents can't read values through any tool; a run gets them as environment
//!   only, and they're redacted from what the run reports back ([`redact`](crate::secrets::redact)).
//!
//! Values live in the OS Keychain, not an encrypted
//! column. Only the current version is kept, so rotating removes the old value.

use serde::{Deserialize, Serialize};

use crate::error::{OrgError, Result};

/// Largest value accepted, in bytes (Keychain items and environments are small).
pub const MAX_VALUE_BYTES: usize = 64 * 1024;
/// Shorter values aren't redacted: replacing "abc" everywhere would ruin text and reveal nothing.
pub const MIN_REDACT_CHARS: usize = 4;
/// What a redacted value reads as.
pub const REDACTED: &str = "[redacted secret]";
/// The local Board's id, whose personal values runs use unless a person created the task.
pub const LOCAL_BOARD: &str = "board";
/// How agent API keys start, so a caller can tell them from run tokens.
pub const API_KEY_PREFIX: &str = "ka_";
/// What an API key may call. No gate, status changes, questions or documents:
/// those belong to a live run, so a leaked key can't approve or finish anything.
pub const API_KEY_METHODS: &[&str] = &[
    "task_get",
    "task_list",
    "task_comment",
    "task_create",
    "team_list",
];

/// Variables an agent's process depends on; binding them could redirect it.
const RESERVED_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "SHELL",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "PWD",
    "NODE_OPTIONS",
    "CLAUDE_CONFIG_DIR",
];
const RESERVED_ENV_PREFIXES: &[&str] = &["DYLD_", "LD_", "KITE_"];

/// A secret value in memory. `Debug` prints a placeholder, and there is no
/// `Display` or `Serialize`, so it can't reach a log or an IPC reply by accident.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(String);

impl SecretValue {
    /// Check and wrap a value: not blank, at most [`MAX_VALUE_BYTES`], no NUL
    /// (an environment variable can't hold one).
    pub fn new(value: String) -> Result<Self> {
        if value.trim().is_empty() {
            return Err(OrgError::invalid("A secret needs a value"));
        }
        if value.len() > MAX_VALUE_BYTES {
            return Err(OrgError::invalid("That value is too long (64 KB at most)"));
        }
        if value.contains('\0') {
            return Err(OrgError::invalid("A secret can't contain a NUL character"));
        }
        Ok(SecretValue(value))
    }

    /// The value itself. Call only to hand it to the vault or a process.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretValue(***)")
    }
}

/// The variables one run receives. `Debug` shows names only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RunEnv(pub Vec<(String, SecretValue)>);

impl RunEnv {
    /// The variable names, for the prompt and the Ledger.
    pub fn names(&self) -> Vec<String> {
        self.0.iter().map(|(k, _)| k.clone()).collect()
    }
    /// The values, for redacting what the run reports.
    pub fn values(&self) -> Vec<String> {
        self.0.iter().map(|(_, v)| v.expose().to_string()).collect()
    }
}

impl std::fmt::Debug for RunEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(k, _)| k))
            .finish()
    }
}

str_enum! {
    /// Whose runs a binding reaches.
    BindingTarget { Agent => "agent", Project => "project" }
}

/// A binding's variable name: `UPPER_SNAKE`, and not one the process depends on.
pub fn validate_env_key(key: &str) -> Result<()> {
    let mut chars = key.chars();
    let shaped = chars
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if !shaped {
        return Err(OrgError::invalid(
            "A variable name uses capital letters, digits and underscores, like STRIPE_KEY",
        ));
    }
    if RESERVED_ENV.contains(&key) || RESERVED_ENV_PREFIXES.iter().any(|p| key.starts_with(p)) {
        return Err(OrgError::invalid(format!(
            "{key} is reserved: the agent's own process depends on it"
        )));
    }
    Ok(())
}

/// A secret's or credential's display name, trimmed.
pub fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(OrgError::invalid("A secret needs a name"));
    }
    if name.chars().count() > 120 {
        return Err(OrgError::invalid(
            "That name is too long (120 characters at most)",
        ));
    }
    Ok(name.to_string())
}

/// `text` with every long-enough value replaced by [`REDACTED`], longest first
/// so a value containing another is removed whole.
pub fn redact(text: &str, values: &[String]) -> String {
    let mut sorted: Vec<&String> = values
        .iter()
        .filter(|v| v.chars().count() >= MIN_REDACT_CHARS)
        .collect();
    sorted.sort_by_key(|v| std::cmp::Reverse(v.len()));
    let mut out = text.to_string();
    for v in sorted {
        if out.contains(v.as_str()) {
            out = out.replace(v.as_str(), REDACTED);
        }
    }
    out
}

/// One binding as a run sees it; the store merges project and agent bindings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSecretRef {
    pub env_key: String,
    /// What the Board calls it, for messages and the Ledger.
    pub name: String,
    /// The value's secret and version; `None` when a person hasn't set theirs.
    pub secret_id: Option<String>,
    pub version: i64,
    pub required: bool,
}

/// Merge bindings for one run: an agent's binding wins over its project's on the same variable.
pub fn merge_refs(project: Vec<RunSecretRef>, agent: Vec<RunSecretRef>) -> Vec<RunSecretRef> {
    let mut map = std::collections::BTreeMap::new();
    for r in project.into_iter().chain(agent) {
        map.insert(r.env_key.clone(), r);
    }
    map.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_cannot_be_printed_by_accident() {
        let v = SecretValue::new("hunter2-abc".into()).unwrap();
        assert_eq!(format!("{v:?}"), "SecretValue(***)");
        let env = RunEnv(vec![("KEY".into(), v)]);
        assert_eq!(format!("{env:?}"), r#"["KEY"]"#);
    }

    #[test]
    fn values_are_checked() {
        for bad in ["", "   \n", "a\0b"] {
            assert!(SecretValue::new(bad.into()).is_err(), "{bad:?}");
        }
        assert!(SecretValue::new("x".repeat(MAX_VALUE_BYTES + 1)).is_err());
        assert!(SecretValue::new("x".repeat(MAX_VALUE_BYTES)).is_ok());
    }

    #[test]
    fn variable_names_are_shaped_and_not_reserved() {
        for ok in ["STRIPE_KEY", "_X", "A1", "ANTHROPIC_API_KEY"] {
            assert!(validate_env_key(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "lower",
            "1A",
            "A-B",
            "A B",
            "PATH",
            "HOME",
            "NODE_OPTIONS",
            "CLAUDE_CONFIG_DIR",
            "DYLD_INSERT_LIBRARIES",
            "LD_PRELOAD",
            "KITE_RUN_TOKEN",
        ] {
            assert!(validate_env_key(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn redaction_removes_whole_values_and_skips_tiny_ones() {
        let vals = vec![
            "abc".to_string(),
            "sk-live".to_string(),
            "sk-live-long".to_string(),
        ];
        assert_eq!(
            redact("key sk-live-long and sk-live, abc", &vals),
            format!("key {REDACTED} and {REDACTED}, abc")
        );
        assert_eq!(redact("nothing", &[]), "nothing");
    }

    #[test]
    fn an_agents_binding_beats_its_projects() {
        let r = |k: &str, n: &str| RunSecretRef {
            env_key: k.into(),
            name: n.into(),
            secret_id: Some(n.into()),
            version: 1,
            required: true,
        };
        let merged = merge_refs(
            vec![r("A", "project"), r("B", "project")],
            vec![r("A", "agent")],
        );
        assert_eq!(
            merged
                .iter()
                .map(|x| (x.env_key.as_str(), x.name.as_str()))
                .collect::<Vec<_>>(),
            [("A", "agent"), ("B", "project")]
        );
    }
}
