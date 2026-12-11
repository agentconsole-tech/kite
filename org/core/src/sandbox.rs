//! The OS sandbox for agent runs (audit 2026-11-13, "no OS sandbox"). Kite's
//! gate decides each tool call, but the agent's shell still runs as the
//! user's own OS account; Claude Code's sandbox confines Bash commands at
//! the OS level (writes limited to the working folders, network through its
//! proxy). It's a per-company switch, off by default until tried live, and
//! applies to Claude Code runs only.

use serde::{Deserialize, Serialize};

/// A company's sandbox setting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SandboxSettings {
    /// Run Claude Code's Bash commands inside its OS sandbox.
    pub enabled: bool,
}

/// The providers the sandbox applies to (others ignore the setting).
pub const SANDBOX_PROVIDERS: &[&str] = &["claude"];

/// The `--settings` JSON for a run, or `None` when the sandbox is off or the
/// provider has no sandbox. Commands may not ask to leave the sandbox, and a
/// sandboxed command still goes through Kite's gate (it isn't auto-allowed).
pub fn claude_settings(s: &SandboxSettings, provider: &str) -> Option<String> {
    (s.enabled && SANDBOX_PROVIDERS.contains(&provider)).then(|| {
        serde_json::json!({
            "sandbox": {
                "enabled": true,
                "autoAllowBashIfSandboxed": false,
                "allowUnsandboxedCommands": false
            }
        })
        .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_when_on_and_for_claude() {
        let on = SandboxSettings { enabled: true };
        assert_eq!(claude_settings(&SandboxSettings::default(), "claude"), None);
        assert_eq!(claude_settings(&on, "opencode"), None);
        let json: serde_json::Value = serde_json::from_str(&claude_settings(&on, "claude").unwrap()).unwrap();
        assert_eq!(json["sandbox"]["enabled"], true);
        assert_eq!(json["sandbox"]["allowUnsandboxedCommands"], false);
        assert_eq!(json["sandbox"]["autoAllowBashIfSandboxed"], false);
    }
}
