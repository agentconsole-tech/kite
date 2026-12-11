//! Claude Code adapter.
//!
//! One turn = one process (verified against CLI 2.1.310):
//!
//! ```text
//! claude -p --input-format stream-json --output-format stream-json --verbose
//!        --include-partial-messages --permission-mode <mode> [--resume <id>]
//!        [--model <m>] [--effort <e>]   (one JSON user message on stdin)
//! ```
//!
//! - **Process per turn, not one long-lived stream-json session.** Resuming
//!   by `session_id` is native to the CLI, so continuity costs nothing, and
//!   a per-turn process makes Stop trivial (kill the tree), crash recovery
//!   free (nothing to reattach), and the queue simple (start the next
//!   process when this one exits). The ~1s spawn cost is what the PLAN's
//!   warm pool (6.d) exists to hide later.
//! - **Steering**: stdin stays open until the turn's `result`, and another
//!   stream-json user message written meanwhile joins the running turn
//!   (verified on 2.1.319: a message sent during a tool call was answered in
//!   the same result). The runtime closes stdin at the result, so the
//!   process still exits after one turn.
//! - **Prompt on stdin**, not argv: no argument-length limit, and the
//!   prompt doesn't show up in `ps`. As a **stream-json message**
//!   ([`input_line`]), not plain text: plain-text `-p` gives up after 3s
//!   without input ("no stdin data received in 3s"), which made a
//!   pre-started (warm) process impossible; stream-json input waits.
//!   Measured on 2.1.310: warm start cut init 0.67s → 0.03s and first
//!   token 2.27s → 1.81s.
//! - **`--include-partial-messages`** turns on token-level `stream_event`
//!   lines (Anthropic SSE events wrapped in JSON). Text and thinking are
//!   built from those deltas; the complete `assistant` lines that follow
//!   each block are used only for what deltas lack (a tool call's full
//!   input) or as a fallback when a message wasn't streamed.
//! - **Subagent traffic is skipped** (`parent_tool_use_id != null`): those
//!   events belong *inside* a Task tool call and would otherwise interleave
//!   with the main answer. The Task call itself still shows as a tool block.
//!
//! Line shapes handled (one JSON object per line):
//! `system/init` → Session · `stream_event` content_block_start/delta →
//! BlockStart/TextDelta/ThinkingDelta · `assistant` tool_use/text →
//! ToolInput/AssistantText · `user` tool_result → ToolResult ·
//! `rate_limit_event` → RateLimit · `result` → Result. Anything else (status
//! pings, hooks, unknown future types) is ignored, never an error.

use std::path::PathBuf;

use agent_core::{
    AgentEvent, AuthStatus, BlockKind, ModelOption, ProviderOptions, Usage, UserInput,
};
use agent_supervisor::SpawnSpec;
use serde_json::Value;

use crate::{env, ProviderStatus};
// Provider-neutral types live in the crate root; Claude-era names kept.
pub use crate::{CliEnv as ClaudeEnv, TurnOptions};

/// Provider id stored on chats.
pub const ID: &str = "claude";

/// Longest tool output kept on a turn, in characters. Tool results can be
/// whole files; the UI shows a collapsible preview, not an archive.
pub const MAX_TOOL_OUTPUT_CHARS: usize = 4000;

/// Find `claude` and read its version. Blocking (spawns the user's shell
/// and `claude --version`); call off the UI thread.
pub fn detect() -> (ProviderStatus, Option<ClaudeEnv>) {
    let path_env = env::effective_path();
    let Some(binary) = env::find_binary("claude", &path_env) else {
        return (
            ProviderStatus {
                id: ID.into(),
                installed: false,
                path: None,
                version: None,
                hint: Some(
                    "Install Claude Code first: npm install -g @anthropic-ai/claude-code".into(),
                ),
            },
            None,
        );
    };

    let version = std::process::Command::new(&binary)
        .arg("--version")
        .env("PATH", &path_env)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());

    let status = ProviderStatus {
        id: ID.into(),
        installed: version.is_some(),
        path: Some(binary.display().to_string()),
        hint: version.is_none().then(|| {
            format!(
                "{} was found but didn't run. Is Node.js installed?",
                binary.display()
            )
        }),
        version,
    };
    let env = status.installed.then(|| ClaudeEnv { binary, path_env });
    (status, env)
}

/// Folders to add (`--add-dir`) so the agent can read `attachments` that
/// live outside `cwd`: each such file's parent folder, deduplicated. Files
/// inside the project need nothing. Scoped to one turn; note the whole
/// folder becomes reachable for that turn (read-only in "Ask first",
/// editable in "Accept edits").
pub fn attachment_dirs(cwd: &std::path::Path, attachments: &[String]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for a in attachments {
        let path = std::path::Path::new(a);
        if path.starts_with(cwd) {
            continue;
        }
        if let Some(parent) = path.parent() {
            if !dirs.iter().any(|d| d == parent) {
                dirs.push(parent.to_path_buf());
            }
        }
    }
    dirs
}

/// The process to start for one turn. The caller writes the prompt to
/// stdin and closes it.
pub fn turn_spec(env: &ClaudeEnv, opts: &TurnOptions) -> SpawnSpec {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-mode",
        opts.permission_mode.cli_value(),
    ]
    .map(String::from)
    .to_vec();
    if let Some(id) = &opts.resume {
        args.extend(["--resume".into(), id.clone()]);
    }
    if let Some(model) = &opts.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = &opts.effort {
        args.extend(["--effort".into(), effort.clone()]);
    }
    for dir in &opts.extra_dirs {
        args.extend(["--add-dir".into(), dir.display().to_string()]);
    }
    if let Some(cfg) = &opts.mcp_config {
        args.extend(["--mcp-config".into(), cfg.display().to_string()]);
    }
    if let Some(tool) = &opts.permission_prompt_tool {
        args.extend(["--permission-prompt-tool".into(), tool.clone()]);
    }
    for rule in &opts.disallowed_tools {
        args.extend(["--disallowedTools".into(), rule.clone()]);
    }
    if let Some(settings) = &opts.settings {
        args.extend(["--settings".into(), settings.clone()]);
    }
    SpawnSpec {
        label: opts.label.clone(),
        program: env.binary.display().to_string(),
        args,
        cwd: Some(opts.cwd.clone()),
        env: account_env(env, opts.config_dir.as_deref()),
        pipe_stdin: true,
        stream_lines: true,
    }
}

/// The process for a one-shot text call: tools off (`--tools ""`), no MCP
/// servers, no user/project settings or hooks, no slash commands, no
/// session written to disk, and `--system-prompt` replacing Claude Code's
/// own. Verified on 2.1.310 with a subscription login (no API key).
pub fn text_spec(env: &ClaudeEnv, opts: &crate::TextOptions) -> SpawnSpec {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--tools",
        "",
        "--strict-mcp-config",
        "--setting-sources",
        "",
        "--disable-slash-commands",
        "--no-session-persistence",
        "--system-prompt",
    ]
    .map(String::from)
    .to_vec();
    args.push(opts.system.clone());
    if let Some(model) = &opts.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = &opts.effort {
        args.extend(["--effort".into(), effort.clone()]);
    }
    SpawnSpec {
        label: opts.label.clone(),
        program: env.binary.display().to_string(),
        args,
        cwd: Some(opts.cwd.clone()),
        env: account_env(env, opts.config_dir.as_deref()),
        pipe_stdin: true,
        stream_lines: true,
    }
}

/// Model aliases Claude Code resolves to its current models, newest
/// first (from `claude --help`: "'fable', 'opus', or 'sonnet'"), and its
/// effort levels (`--effort low|medium|high|xhigh|max`, CLI 2.1.310).
pub fn options() -> ProviderOptions {
    let m = |id: &str, label: &str, note: Option<&str>| ModelOption {
        id: id.into(),
        label: label.into(),
        note: note.map(Into::into),
    };
    ProviderOptions {
        provider: ID.into(),
        models: vec![
            m("fable", "Fable", Some("newest")),
            m("opus", "Opus", None),
            m("sonnet", "Sonnet", None),
            m("haiku", "Haiku", Some("fastest")),
        ],
        efforts: ["low", "medium", "high", "xhigh", "max"]
            .map(String::from)
            .to_vec(),
    }
}

/// Where plan mode writes plans for an account: `<config dir>/plans`, the
/// config dir being `CLAUDE_CONFIG_DIR` or `~/.claude` for the default.
pub fn plans_dir(config_dir: Option<&std::path::Path>) -> Option<PathBuf> {
    match config_dir {
        Some(dir) => Some(dir.join("plans")),
        None => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude").join("plans")),
    }
}

/// Environment for running `claude` as a given account: the user's PATH,
/// plus `CLAUDE_CONFIG_DIR` for extra accounts. A separate config dir is a
/// fully separate login (credentials, sessions, settings) — verified:
/// a fresh dir reports `loggedIn: false` while `~/.claude` stays signed in.
pub fn account_env(env: &ClaudeEnv, config_dir: Option<&std::path::Path>) -> Vec<(String, String)> {
    let mut vars = vec![("PATH".to_string(), env.path_env.clone())];
    if let Some(dir) = config_dir {
        vars.push(("CLAUDE_CONFIG_DIR".to_string(), dir.display().to_string()));
    }
    vars
}

/// `claude auth login` — interactive (opens the browser, may ask to paste
/// a code), so the app runs it in a terminal sheet, never headless.
pub fn login_args() -> Vec<String> {
    vec!["auth".into(), "login".into()]
}

/// Read an account's identity: `claude auth status --json`. Blocking;
/// call off the UI thread. Identity comes only from here (PRD AC-3).
pub fn auth_status(
    env: &ClaudeEnv,
    config_dir: Option<&std::path::Path>,
) -> Result<AuthStatus, String> {
    let out = std::process::Command::new(&env.binary)
        .args(["auth", "status", "--json"])
        .envs(account_env(env, config_dir))
        .output()
        .map_err(|e| format!("Couldn't run claude: {e}"))?;
    parse_auth_status(&String::from_utf8_lossy(&out.stdout))
}

/// Log an account's CLI out (clears its stored credentials) before Kite
/// deletes its config dir. Blocking.
pub fn logout(env: &ClaudeEnv, config_dir: &std::path::Path) -> Result<(), String> {
    let status = std::process::Command::new(&env.binary)
        .args(["auth", "logout"])
        .envs(account_env(env, Some(config_dir)))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run claude: {e}"))?;
    if status.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&status.stderr).trim().to_string())
    }
}

/// `auth status --json` → [`AuthStatus`]. `subscriptionType` is the plan.
pub fn parse_auth_status(json: &str) -> Result<AuthStatus, String> {
    let v: Value = serde_json::from_str(json.trim())
        .map_err(|e| format!("Unexpected auth status output: {e}"))?;
    Ok(AuthStatus {
        logged_in: v["loggedIn"].as_bool().unwrap_or(false),
        email: str_of(&v["email"]),
        plan: str_of(&v["subscriptionType"]),
    })
}

/// The text written to `claude`'s stdin for one message. Attachments are
/// passed as absolute paths the agent reads with its own tools (Read
/// handles text, images and PDFs) — no copying, and it works in every
/// permission mode since reading is always allowed.
pub fn render_prompt(input: &UserInput) -> String {
    if input.attachments.is_empty() {
        return input.text.clone();
    }
    let list: String = input
        .attachments
        .iter()
        .map(|p| format!("\n- {p}"))
        .collect();
    let header = "Attached files (read them as needed):";
    if input.text.is_empty() {
        format!("{header}{list}")
    } else {
        format!("{}\n\n{header}{list}", input.text)
    }
}

/// The single stdin line for a turn: a stream-json user message carrying
/// [`render_prompt`]'s text. The caller closes stdin after it, so the CLI
/// answers this one message and exits (one process per turn).
///
/// `memories` (6.e) are prepended as a short context block. They go in the
/// message, not `--append-system-prompt`, because a per-turn flag would
/// change the command and defeat the warm pool.
pub fn input_line(input: &UserInput, memories: &[String]) -> String {
    let mut text = String::new();
    if !memories.is_empty() {
        text.push_str("Things I've asked you to remember (use them when relevant; no need to mention this list):\n");
        for m in memories {
            text.push_str(&format!("- {}\n", m.replace('\n', " ")));
        }
        text.push('\n');
    }
    text.push_str(&render_prompt(input));
    let msg = serde_json::json!({
        "type": "user",
        "message": { "role": "user", "content": [{ "type": "text", "text": text }] }
    });
    format!("{msg}\n")
}

/// The Claude Code adapter as an [`crate::AgentProvider`] — delegates to
/// this module's tested functions.
pub struct ClaudeProvider;

impl crate::AgentProvider for ClaudeProvider {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Claude Code"
    }
    fn detect(&self) -> (ProviderStatus, Option<ClaudeEnv>) {
        detect()
    }
    fn options(&self) -> ProviderOptions {
        options()
    }
    fn turn_spec(&self, env: &ClaudeEnv, opts: &TurnOptions) -> SpawnSpec {
        turn_spec(env, opts)
    }
    fn text_spec(&self, env: &ClaudeEnv, opts: &crate::TextOptions) -> SpawnSpec {
        text_spec(env, opts)
    }
    fn input_line(&self, input: &UserInput, memories: &[String]) -> String {
        input_line(input, memories)
    }
    /// Verified live on 2.1.319: a stream-json user message written while a
    /// turn runs (here, during a tool call) is answered in the same turn and
    /// its one `result`.
    fn steerable(&self) -> bool {
        true
    }
    fn parse_line(&self, line: &str) -> Vec<AgentEvent> {
        parse_line(line)
    }
    fn plans_dir(&self, config_dir: Option<&std::path::Path>) -> Option<PathBuf> {
        plans_dir(config_dir)
    }
    fn attachment_dirs(&self, cwd: &std::path::Path, attachments: &[String]) -> Vec<PathBuf> {
        attachment_dirs(cwd, attachments)
    }
    fn account_env(
        &self,
        env: &ClaudeEnv,
        config_dir: Option<&std::path::Path>,
    ) -> Vec<(String, String)> {
        account_env(env, config_dir)
    }
    fn login_args(&self) -> Vec<String> {
        login_args()
    }
    fn auth_status(
        &self,
        env: &ClaudeEnv,
        config_dir: Option<&std::path::Path>,
    ) -> Result<AuthStatus, String> {
        auth_status(env, config_dir)
    }
    fn logout(&self, env: &ClaudeEnv, config_dir: &std::path::Path) -> Result<(), String> {
        logout(env, config_dir)
    }
}

/// Translate one stdout line into events. Non-JSON and unknown lines
/// yield nothing.
pub fn parse_line(line: &str) -> Vec<AgentEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    // Subagent internals — see module doc.
    if v.get("parent_tool_use_id").is_some_and(|p| !p.is_null()) {
        return Vec::new();
    }
    match v["type"].as_str() {
        Some("system") if v["subtype"] == "init" => session(&v).into_iter().collect(),
        Some("stream_event") => stream_event(&v).into_iter().collect(),
        Some("assistant") => assistant(&v),
        Some("user") => tool_results(&v),
        Some("rate_limit_event") => rate_limits(&v),
        Some("result") => vec![result(&v)],
        _ => Vec::new(),
    }
}

fn session(v: &Value) -> Option<AgentEvent> {
    // Skills first, then other slash commands, without duplicates.
    let mut commands: Vec<String> = Vec::new();
    for key in ["skills", "slash_commands"] {
        for c in v[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str())
        {
            if !commands.iter().any(|x| x == c) {
                commands.push(c.to_string());
            }
        }
    }
    Some(AgentEvent::Session {
        session_id: v["session_id"].as_str()?.into(),
        model: str_of(&v["model"]),
        commands,
    })
}

/// Token-level events. Block key = `<api message id>:<content index>`,
/// unique within a turn because every API message has its own id.
fn stream_event(v: &Value) -> Option<AgentEvent> {
    let ev = &v["event"];
    let key = || {
        format!(
            "{}:{}",
            v["api_message_id"].as_str().unwrap_or(""),
            ev["index"].as_u64().unwrap_or(0)
        )
    };
    match ev["type"].as_str()? {
        "content_block_start" => {
            let block = &ev["content_block"];
            let kind = match block["type"].as_str()? {
                "text" => BlockKind::Text,
                "thinking" | "redacted_thinking" => BlockKind::Thinking,
                "tool_use" | "server_tool_use" => BlockKind::Tool {
                    id: block["id"].as_str()?.into(),
                    name: block["name"].as_str()?.into(),
                },
                _ => return None,
            };
            Some(AgentEvent::BlockStart { key: key(), kind })
        }
        "content_block_delta" => {
            let delta = &ev["delta"];
            match delta["type"].as_str()? {
                "text_delta" => Some(AgentEvent::TextDelta {
                    key: key(),
                    text: delta["text"].as_str()?.into(),
                }),
                "thinking_delta" => Some(AgentEvent::ThinkingDelta {
                    key: key(),
                    est_tokens: delta["estimated_tokens"].as_u64().unwrap_or(0),
                }),
                // input_json_delta: the full input arrives on the
                // `assistant` line; signature_delta: opaque.
                _ => None,
            }
        }
        _ => None,
    }
}

/// Complete content blocks: tool inputs always; text only as fallback.
fn assistant(v: &Value) -> Vec<AgentEvent> {
    let message_id = v["message"]["id"].as_str().unwrap_or("").to_string();
    let Some(content) = v["message"]["content"].as_array() else {
        return Vec::new();
    };
    content
        .iter()
        .filter_map(|c| match c["type"].as_str()? {
            "tool_use" | "server_tool_use" => Some(AgentEvent::ToolInput {
                id: c["id"].as_str()?.into(),
                name: c["name"].as_str()?.into(),
                input: c["input"].clone(),
            }),
            "text" => Some(AgentEvent::AssistantText {
                message_id: message_id.clone(),
                text: c["text"].as_str()?.into(),
            }),
            _ => None,
        })
        .collect()
}

/// Tool results come back as a synthetic `user` message.
fn tool_results(v: &Value) -> Vec<AgentEvent> {
    let Some(content) = v["message"]["content"].as_array() else {
        return Vec::new();
    };
    content
        .iter()
        .filter(|c| c["type"] == "tool_result")
        .filter_map(|c| {
            Some(AgentEvent::ToolResult {
                id: c["tool_use_id"].as_str()?.into(),
                output: truncate(&result_text(&c["content"]), MAX_TOOL_OUTPUT_CHARS),
                is_error: c["is_error"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

/// Tool result content is either a string or a list of `{type:"text"}`
/// parts (images etc. are dropped).
fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// One event per quota window (`five_hour`, `seven_day`, …).
fn rate_limits(v: &Value) -> Vec<AgentEvent> {
    let Some(windows) = v["rate_limit_info"]["unifiedWindows"].as_object() else {
        return Vec::new();
    };
    windows
        .iter()
        .filter_map(|(name, w)| {
            Some(AgentEvent::RateLimit {
                window: name.clone(),
                utilization: w["utilization"].as_f64()?,
                resets_at: w["resetsAt"].as_i64()?,
            })
        })
        .collect()
}

fn result(v: &Value) -> AgentEvent {
    let u = &v["usage"];
    let usage = u.is_object().then(|| Usage {
        input_tokens: u["input_tokens"].as_u64().unwrap_or(0),
        output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
        cache_read_tokens: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
        cache_write_tokens: u["cache_creation_input_tokens"].as_u64().unwrap_or(0),
    });
    // modelUsage is keyed by model; the first (usually only) entry names
    // the model and its context window.
    let (model, context_window) = v["modelUsage"]
        .as_object()
        .and_then(|m| m.iter().next())
        .map(|(name, info)| (Some(name.clone()), info["contextWindow"].as_u64()))
        .unwrap_or((None, None));
    let denied_tools = v["permission_denials"]
        .as_array()
        .map(|d| d.iter().filter_map(|x| str_of(&x["tool_name"])).collect())
        .unwrap_or_default();
    AgentEvent::Result {
        is_error: v["is_error"].as_bool().unwrap_or(false),
        text: str_of(&v["result"]),
        duration_ms: v["duration_ms"].as_u64(),
        usage,
        cost_usd: v["total_cost_usd"].as_f64(),
        model,
        context_window,
        denied_tools,
        session_id: str_of(&v["session_id"]),
    }
}

fn str_of(v: &Value) -> Option<String> {
    v.as_str().map(String::from)
}

/// Cut to `max` chars on a char boundary, marking the cut.
fn truncate(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}\n… (truncated)", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::PermissionMode;

    #[test]
    fn text_spec_turns_off_tools_sessions_and_settings() {
        let env = ClaudeEnv {
            binary: "/bin/claude".into(),
            path_env: "/bin".into(),
        };
        let opts = crate::TextOptions {
            system: "be terse".into(),
            model: Some("haiku".into()),
            ..Default::default()
        };
        let args = text_spec(&env, &opts).args;
        let after = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .map(|i| args[i + 1].as_str())
        };
        assert_eq!(after("--tools"), Some(""));
        assert_eq!(after("--setting-sources"), Some(""));
        assert_eq!(after("--system-prompt"), Some("be terse"));
        assert_eq!(after("--model"), Some("haiku"));
        assert!(args.iter().any(|a| a == "--no-session-persistence"));
        assert!(args.iter().any(|a| a == "--strict-mcp-config"));
        assert!(!args
            .iter()
            .any(|a| a == "--resume" || a == "--permission-mode"));
    }

    fn fixture(name: &str) -> Vec<AgentEvent> {
        let path = format!(
            "{}/tests/fixtures/claude-2.1.310-{name}.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .flat_map(parse_line)
            .collect()
    }

    #[test]
    fn text_turn_streams_deltas_and_ends_with_usage() {
        let ev = fixture("text");
        assert!(
            matches!(&ev[0], AgentEvent::Session { model: Some(m), .. } if m.contains("haiku"))
        );
        let text: String = ev
            .iter()
            .filter_map(|e| match e {
                AgentEvent::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "hello from kite");
        assert!(ev
            .iter()
            .any(|e| matches!(e, AgentEvent::RateLimit { window, .. } if window == "five_hour")));
        match ev.last().unwrap() {
            AgentEvent::Result {
                is_error,
                usage: Some(u),
                context_window,
                duration_ms,
                ..
            } => {
                assert!(!is_error);
                assert_eq!(u.output_tokens, 7);
                assert!(u.cache_read_tokens > 0);
                assert_eq!(*context_window, Some(1_000_000));
                assert!(duration_ms.is_some());
            }
            other => panic!("expected Result last, got {other:?}"),
        }
    }

    #[test]
    fn tool_turn_yields_call_input_and_result() {
        let ev = fixture("tool");
        let start = ev.iter().find_map(|e| match e {
            AgentEvent::BlockStart {
                kind: BlockKind::Tool { id, name },
                ..
            } => Some((id.clone(), name.clone())),
            _ => None,
        });
        let (id, name) = start.expect("tool block start");
        assert_eq!(name, "Read");
        assert!(ev
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolInput { id: i, input, .. }
            if *i == id && input["file_path"].as_str().unwrap().ends_with("a.txt"))));
        assert!(ev.iter().any(
            |e| matches!(e, AgentEvent::ToolResult { id: i, output, is_error: false }
            if *i == id && output.contains("alpha"))
        ));
        assert!(ev.iter().any(|e| matches!(
            e,
            AgentEvent::BlockStart {
                kind: BlockKind::Thinking,
                ..
            }
        )));
    }

    #[test]
    fn denied_tool_is_an_error_result_and_listed_in_the_summary() {
        let ev = fixture("denied");
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::ToolResult { is_error: true, output, .. } if output.contains("needs approval"))));
        match ev.last().unwrap() {
            AgentEvent::Result { denied_tools, .. } => {
                assert_eq!(denied_tools, &vec!["Bash".to_string()])
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn each_blocked_tool_gets_its_own_flag() {
        let env = ClaudeEnv {
            binary: "/bin/claude".into(),
            path_env: String::new(),
        };
        let spec = turn_spec(
            &env,
            &TurnOptions {
                cwd: "/r".into(),
                disallowed_tools: vec!["Skill(a)".into(), "Skill(b)".into()],
                ..Default::default()
            },
        );
        let found: Vec<&[String]> = spec
            .args
            .windows(2)
            .filter(|w| w[0] == "--disallowedTools")
            .collect();
        assert_eq!(
            found.iter().map(|w| w[1].as_str()).collect::<Vec<_>>(),
            ["Skill(a)", "Skill(b)"]
        );
    }

    #[test]
    fn init_reports_available_skills_and_commands() {
        let line = r#"{"type":"system","subtype":"init","session_id":"s","model":"m",
            "skills":["design","kite-hello"],"slash_commands":["kite-hello","compact","design"]}"#;
        match &parse_line(&line.replace('\n', ""))[0] {
            AgentEvent::Session { commands, .. } => {
                assert_eq!(commands, &["design", "kite-hello", "compact"])
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn junk_and_subagent_lines_are_ignored() {
        assert!(parse_line("not json").is_empty());
        assert!(parse_line(r#"{"type":"system","subtype":"status"}"#).is_empty());
        let sub = r#"{"type":"stream_event","parent_tool_use_id":"toolu_x","api_message_id":"m","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"inner"}}}"#;
        assert!(parse_line(sub).is_empty());
    }

    #[test]
    fn spec_resumes_and_uses_stdin() {
        let env = ClaudeEnv {
            binary: "/bin/claude".into(),
            path_env: "/bin".into(),
        };
        let spec = turn_spec(
            &env,
            &TurnOptions {
                cwd: "/repo".into(),
                disallowed_tools: Vec::new(),
                resume: Some("s1".into()),
                model: Some("opus".into()),
                permission_mode: PermissionMode::AcceptEdits,
                effort: Some("high".into()),
                extra_dirs: vec!["/Users/me/Downloads".into()],
                config_dir: Some("/data/accounts/work".into()),
                label: "t".into(),
                mcp_config: Some("/data/org/runs/r1.mcp.json".into()),
                permission_prompt_tool: Some("mcp__kite__permission".into()),
                settings: Some(r#"{"sandbox":{"enabled":true}}"#.into()),
                deny_paths: Vec::new(),
            },
        );
        assert!(spec.args.join(" ").contains("--mcp-config /data/org/runs/r1.mcp.json --permission-prompt-tool mcp__kite__permission"));
        let at = spec.args.iter().position(|a| a == "--settings").expect("--settings passed");
        assert_eq!(spec.args[at + 1], r#"{"sandbox":{"enabled":true}}"#);
        assert!(spec.env.contains(&(
            "CLAUDE_CONFIG_DIR".to_string(),
            "/data/accounts/work".to_string()
        )));
        assert!(spec
            .args
            .join(" ")
            .contains("--add-dir /Users/me/Downloads"));
        assert!(spec.args.join(" ").contains("--effort high"));
        let args = spec.args.join(" ");
        assert!(args.contains("--permission-mode acceptEdits"));
        assert!(args.contains("--resume s1") && args.contains("--model opus"));
        assert!(spec.pipe_stdin && spec.stream_lines);
        assert_eq!(spec.env[0], ("PATH".to_string(), "/bin".to_string()));
    }

    #[test]
    fn ask_first_uses_the_documented_cli_name() {
        let env = ClaudeEnv {
            binary: "/bin/claude".into(),
            path_env: "/bin".into(),
        };
        let spec = turn_spec(
            &env,
            &TurnOptions {
                cwd: "/r".into(),
                ..Default::default()
            },
        );
        assert!(
            spec.args.join(" ").contains("--permission-mode manual"),
            "{:?}",
            spec.args
        );
    }

    #[test]
    fn plan_fixture_writes_the_plan_into_the_plans_dir() {
        let ev = fixture("plan");
        let write = ev.iter().find_map(|e| match e {
            AgentEvent::ToolInput { name, input, .. } if name == "Write" => Some(input.clone()),
            _ => None,
        });
        let input = write.expect("plan mode writes the plan file");
        assert!(input["file_path"]
            .as_str()
            .unwrap()
            .contains("/.claude/plans/"));
        assert!(input["content"].as_str().unwrap().contains("README"));
    }

    #[test]
    fn parses_auth_status_json() {
        // Shape from CLI 2.1.310 (`claude auth status --json`), identity redacted.
        let json = r#"{"loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty",
            "email": "dev@example.com", "orgId": "x", "subscriptionType": "pro"}"#;
        let a = parse_auth_status(json).unwrap();
        assert_eq!(
            (a.logged_in, a.email.as_deref(), a.plan.as_deref()),
            (true, Some("dev@example.com"), Some("pro"))
        );
        let out = parse_auth_status(r#"{"loggedIn": false, "authMethod": "none"}"#).unwrap();
        assert_eq!(out, AuthStatus::default());
        assert!(parse_auth_status("not json").is_err());
    }

    #[test]
    fn only_outside_attachments_add_their_folder() {
        let dirs = attachment_dirs(
            std::path::Path::new("/repo"),
            &[
                "/repo/src/a.rs".into(),
                "/Users/me/Downloads/x.png".into(),
                "/Users/me/Downloads/y.pdf".into(),
                "/tmp/z".into(),
            ],
        );
        assert_eq!(
            dirs,
            vec![PathBuf::from("/Users/me/Downloads"), PathBuf::from("/tmp")]
        );
    }

    #[test]
    fn input_is_one_stream_json_user_message() {
        let line = input_line(&UserInput::plain("say \"hi\"\nplease"), &[]);
        assert!(
            line.ends_with('\n') && line.matches('\n').count() == 1,
            "exactly one line"
        );
        let v: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(v["type"], "user");
        assert_eq!(v["message"]["content"][0]["text"], "say \"hi\"\nplease");
        let env = ClaudeEnv {
            binary: "/bin/claude".into(),
            path_env: "/bin".into(),
        };
        assert!(turn_spec(&env, &TurnOptions::default())
            .args
            .join(" ")
            .contains("--input-format stream-json"));
        let with_memory = input_line(&UserInput::plain("go"), &["Deploys use\nRailway".into()]);
        let v: Value = serde_json::from_str(with_memory.trim()).unwrap();
        let text = v["message"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("Things I've asked you to remember")
                && text.contains("- Deploys use Railway\n")
                && text.ends_with("go"),
            "{text}"
        );
    }

    #[test]
    fn prompt_lists_attachments_after_the_text() {
        assert_eq!(render_prompt(&UserInput::plain("hi")), "hi");
        let p = render_prompt(&UserInput {
            text: "Review".into(),
            attachments: vec!["/a/b.png".into(), "/c.txt".into()],
        });
        assert_eq!(
            p,
            "Review\n\nAttached files (read them as needed):\n- /a/b.png\n- /c.txt"
        );
        let only = render_prompt(&UserInput {
            text: String::new(),
            attachments: vec!["/x".into()],
        });
        assert!(only.starts_with("Attached files"));
    }

    #[test]
    fn truncate_is_char_safe() {
        assert_eq!(truncate("héllo", 10), "héllo");
        assert!(truncate("héllo", 2).starts_with("hé\n…"));
    }
}
