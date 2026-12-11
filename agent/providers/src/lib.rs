//! # agent-providers
//!
//! Adapters from each agent CLI's native output to the provider-neutral
//! [`agent_core::AgentEvent`] stream (PRD §11). One module per CLI:
//! `claude` (Claude Code) and `opencode`, both verified against the real
//! CLI. `codex` is built from documentation and waits for its live test in
//! the last milestone: see [`AgentProvider::verified`].
//!
//! An adapter has three jobs, all pure or near-pure so they're testable
//! against recorded fixtures (`tests/fixtures/<cli>-<version>-*.jsonl`):
//! 1. **detect** — is the CLI installed, where, which version;
//! 2. **build the command** for one turn ([`agent_supervisor::SpawnSpec`]);
//! 3. **parse** one output line into zero or more events.
//!
//! Running the process and folding events into a turn is
//! `agent-runtime`'s job, not this crate's.
//!
//! ## Why a login-shell PATH (`env`)
//! A macOS app launched from the Dock/Finder gets a minimal `PATH`
//! (`/usr/bin:/bin:…`). Agent CLIs usually live in nvm / Homebrew / npm
//! global dirs set up by the user's shell rc, and `claude` itself is a
//! `#!/usr/bin/env node` script — so both *finding* it and *running* it
//! need the PATH the user's terminal has. `env::login_shell_path` asks
//! the user's shell for it once.

pub mod claude;
pub mod codex;
pub mod env;
pub mod opencode;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_core::{AgentEvent, AuthStatus, PermissionMode, ProviderOptions, UserInput};
use agent_supervisor::SpawnSpec;
use serde::Serialize;

/// Where a provider's CLI is and the `PATH` to run it with — the output of
/// [`AgentProvider::detect`], reused for every turn.
#[derive(Debug, Clone)]
pub struct CliEnv {
    pub binary: PathBuf,
    pub path_env: String,
}

/// Options for one turn.
#[derive(Debug, Clone, Default)]
pub struct TurnOptions {
    /// Folder the agent works in.
    pub cwd: PathBuf,
    /// Continue this CLI session (the chat's stored `session_id`).
    pub resume: Option<String>,
    pub model: Option<String>,
    /// `--effort` level; `None` = CLI default.
    pub effort: Option<String>,
    pub permission_mode: PermissionMode,
    /// Extra folders the agent may access this turn (Claude: `--add-dir`).
    /// CLIs sandbox tools to the working directories, so an attachment
    /// outside the project needs its folder added — see
    /// [`AgentProvider::attachment_dirs`].
    pub extra_dirs: Vec<PathBuf>,
    /// The account's own CLI config dir (e.g. `CLAUDE_CONFIG_DIR`); `None` =
    /// the user's default login.
    pub config_dir: Option<PathBuf>,
    /// Label for the supervisor/pidfile.
    pub label: String,
    /// Extra MCP servers for this turn (Claude: `--mcp-config <file>`). Set
    /// by the org engine so agents get Kite's tools (`kite-mcp`).
    pub mcp_config: Option<PathBuf>,
    /// MCP tool that answers permission prompts (Claude:
    /// `--permission-prompt-tool`), e.g. `mcp__kite__permission`: Kite's
    /// policy gate instead of a silent denial.
    pub permission_prompt_tool: Option<String>,
    /// Permission rules that block tools this turn (Claude: one
    /// `--disallowedTools` each, e.g. `Skill(deploy)`).
    pub disallowed_tools: Vec<String>,
    /// Places the agent must never read or change, as globs (`*` crosses `/`):
    /// Kite's credentials and data, the user's credential folders. Claude's
    /// calls go through Kite's policy gate, which enforces these itself;
    /// OpenCode gets them as explicit deny rules (it has no gate to ask).
    pub deny_paths: Vec<String>,
    /// Extra CLI settings as JSON for this turn (Claude: `--settings`), e.g.
    /// the OS sandbox the org engine turns on per company. Others ignore it.
    pub settings: Option<String>,
}

/// Options for a one-shot text call ([`AgentProvider::text_spec`]): the CLI
/// used as a plain text generator — no tools, no saved session, no project
/// context. For callers that only want "prompt in, text out" (brain).
#[derive(Debug, Clone, Default)]
pub struct TextOptions {
    /// Replaces the CLI's own system prompt.
    pub system: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Empty folder to run in, so no project instructions get loaded.
    pub cwd: PathBuf,
    pub config_dir: Option<PathBuf>,
    pub label: String,
}

/// One agent CLI, as the runtime sees it (PRD §11 `AgentProvider`). Each
/// adapter module implements this; the runtime never names a provider.
/// Adding Codex/Gemini = a new module + a [`registry`] entry, with
/// recorded fixtures for its `parse_line` (as `claude` has).
pub trait AgentProvider: Send + Sync {
    /// Stored on chats/accounts (`"claude"`).
    fn id(&self) -> &'static str;
    /// Human name ("Claude Code").
    fn name(&self) -> &'static str;
    /// Whether this adapter has run against its real CLI. An unverified one is used only
    /// when asked for by id: [`detect_any`] never falls back to it, because that would quietly
    /// send someone's data to a vendor through untested code.
    fn verified(&self) -> bool {
        true
    }
    /// Find the CLI and read its version. Blocking.
    fn detect(&self) -> (ProviderStatus, Option<CliEnv>);
    /// Models and effort levels for the composer pickers.
    fn options(&self) -> ProviderOptions;
    /// The process for one turn.
    fn turn_spec(&self, env: &CliEnv, opts: &TurnOptions) -> SpawnSpec;
    /// The process for a one-shot text call. Input and output use the same
    /// [`input_line`](Self::input_line) / [`parse_line`](Self::parse_line)
    /// as a turn; only `TextDelta`/`AssistantText`/`Result` matter.
    fn text_spec(&self, env: &CliEnv, opts: &TextOptions) -> SpawnSpec;
    /// What to write to the turn's stdin (then stdin is closed, or, for a
    /// [`steerable`](Self::steerable) CLI, kept open until the turn's result).
    fn input_line(&self, input: &UserInput, memories: &[String]) -> String;
    /// Whether another [`input_line`](Self::input_line) written to stdin while
    /// a turn runs is taken into that same turn (steering). Off by default.
    fn steerable(&self) -> bool {
        false
    }
    /// One stdout line → normalized events.
    fn parse_line(&self, line: &str) -> Vec<AgentEvent>;
    /// Where plan mode writes plans, if the CLI does that.
    fn plans_dir(&self, config_dir: Option<&Path>) -> Option<PathBuf>;
    /// Extra folders a turn needs so the agent can read these attachments.
    fn attachment_dirs(&self, cwd: &Path, attachments: &[String]) -> Vec<PathBuf>;
    /// Environment for running as an account (its config dir).
    fn account_env(&self, env: &CliEnv, config_dir: Option<&Path>) -> Vec<(String, String)>;
    /// Args for the interactive login (run in a terminal sheet).
    fn login_args(&self) -> Vec<String>;
    /// Identity for an account. Blocking.
    fn auth_status(&self, env: &CliEnv, config_dir: Option<&Path>) -> Result<AuthStatus, String>;
    /// Sign the CLI out of an account's config dir. Blocking.
    fn logout(&self, env: &CliEnv, config_dir: &Path) -> Result<(), String>;
}

/// Every provider Kite knows, in picker order.
pub fn registry() -> Vec<Arc<dyn AgentProvider>> {
    vec![
        Arc::new(claude::ClaudeProvider),
        Arc::new(opencode::OpencodeProvider::default()),
        Arc::new(codex::CodexProvider),
    ]
}

/// Provider by id (`None` for an unknown/removed one).
pub fn get(id: &str) -> Option<Arc<dyn AgentProvider>> {
    registry().into_iter().find(|p| p.id() == id)
}

/// The first installed provider, in `preferred` then [`registry`] order. Skips
/// [unverified](AgentProvider::verified) providers unless `preferred` names them.
/// Blocking (runs each CLI's `--version`); call off the async runtime.
pub fn detect_any(preferred: Option<&str>) -> Option<(Arc<dyn AgentProvider>, CliEnv)> {
    candidates(preferred).into_iter().find_map(|p| {
        let (_, env) = p.detect();
        env.map(|env| (p, env))
    })
}

/// Who [`detect_any`] may try, in order: `preferred` first, and unverified providers only
/// when `preferred` names them.
fn candidates(preferred: Option<&str>) -> Vec<Arc<dyn AgentProvider>> {
    let mut providers = registry();
    if let Some(id) = preferred {
        providers.sort_by_key(|p| p.id() != id);
    }
    providers.retain(|p| p.verified() || preferred == Some(p.id()));
    providers
}

/// Install state of one provider CLI, for the UI's "install X first" states.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    /// Provider id (`"claude"`).
    pub id: String,
    pub installed: bool,
    /// Absolute path of the binary that will be run.
    pub path: Option<String>,
    /// Output of `--version`, trimmed.
    pub version: Option<String>,
    /// Plain-language hint when not installed or not runnable.
    pub hint: Option<String>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn registry_finds_claude_and_nothing_else_by_mistake() {
        let p = super::get("claude").expect("claude registered");
        assert_eq!((p.id(), p.name()), ("claude", "Claude Code"));
        assert!(!p.options().models.is_empty());
        assert!(p.verified());
        assert!(super::get("gemini").is_none());
    }

    #[test]
    fn opencode_is_registered_and_verified() {
        let p = super::get("opencode").expect("opencode registered");
        assert_eq!((p.id(), p.name()), ("opencode", "OpenCode"));
        assert!(p.verified(), "the adapter was checked against a live CLI");
        assert!(
            p.plans_dir(None).is_some(),
            "the plan agent writes plan files"
        );
    }

    #[test]
    fn codex_is_registered_but_unverified_until_the_last_milestone() {
        let p = super::get("codex").expect("codex registered");
        assert_eq!((p.id(), p.name()), ("codex", "Codex"));
        assert!(
            !p.verified(),
            "set this only after the live test in the codex module doc"
        );
        assert!(p.plans_dir(None).is_none());
    }

    #[test]
    fn nothing_falls_back_to_an_unverified_provider() {
        let ids = |preferred| {
            super::candidates(preferred)
                .iter()
                .map(|p| p.id())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(None), ["claude", "opencode"]);
        assert_eq!(ids(Some("claude")), ["claude", "opencode"]);
        assert_eq!(ids(Some("gemini")), ["claude", "opencode"]);
        assert_eq!(
            ids(Some("opencode")),
            ["opencode", "claude"],
            "preferred first"
        );
        assert_eq!(
            ids(Some("codex")),
            ["codex", "claude", "opencode"],
            "only when asked for by id"
        );
    }
}
