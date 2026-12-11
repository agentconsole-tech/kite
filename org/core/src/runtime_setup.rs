//! Agent runtime setup (`instance-operations/runtime-setup`): what
//! each supported agent CLI needs on this Mac, how to install and sign in,
//! and whether the installed version is one Kite has been verified with.
//! Pure: the install hints and version comparison; detection is the
//! engine's (through `agent-providers`).

use serde::{Deserialize, Serialize};

/// How to set up one harness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeHint {
    pub provider: String,
    pub install: String,
    pub sign_in: String,
    /// Oldest version Kite's adapter was verified against.
    pub min_version: String,
    pub docs: String,
}

/// Hints for the harnesses Kite knows.
pub fn hints() -> Vec<RuntimeHint> {
    vec![
        RuntimeHint {
            provider: "claude".into(),
            install: "npm install -g @anthropic-ai/claude-code".into(),
            sign_in: "claude (then /login)".into(),
            min_version: "2.1.310".into(),
            docs: "https://docs.anthropic.com/en/docs/claude-code".into(),
        },
        RuntimeHint {
            provider: "opencode".into(),
            install: "npm install -g @opencode/cli".into(),
            sign_in: "opencode auth login".into(),
            min_version: "2.2.6".into(),
            docs: "https://opencode.ai/docs/".into(),
        },
        RuntimeHint {
            provider: "codex".into(),
            install: "npm install -g @openai/codex".into(),
            sign_in: "codex login".into(),
            min_version: "0.1.0".into(),
            docs: "https://github.com/openai/codex".into(),
        },
    ]
}

/// The hint for one provider.
pub fn hint(provider: &str) -> Option<RuntimeHint> {
    hints().into_iter().find(|h| h.provider == provider)
}

/// The first `x.y.z` in a version string ("2.1.312 (Claude Code)" → [2, 1, 312]).
pub fn version_of(s: &str) -> Option<Vec<u64>> {
    s.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find(|p| p.contains('.') && p.split('.').all(|x| !x.is_empty()))
        .map(|p| p.split('.').filter_map(|x| x.parse().ok()).collect())
}

/// Is `installed` at least `min`? `None` when the installed version can't be read.
pub fn at_least(installed: &str, min: &str) -> Option<bool> {
    let (a, b) = (version_of(installed)?, version_of(min)?);
    Some(a >= b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert_eq!(version_of("2.1.312 (Claude Code)"), Some(vec![2, 1, 312]));
        assert_eq!(at_least("2.1.312", "2.1.310"), Some(true));
        assert_eq!(
            at_least("2.1.99", "2.1.310"),
            Some(false),
            "not string order"
        );
        assert_eq!(at_least("unknown", "1.0.0"), None);
        assert!(hint("claude").is_some() && hint("x").is_none());
    }
}
