//! OpenAI Codex CLI adapter.
//!
//! ## Status: built from documentation, not yet run (plan/v2 04-roadmap M4, M5)
//!
//! **This adapter has never run against the real CLI, because no subscription was available
//! while it was built. It will be tested live in the last milestone (M5, Launch).** Until then
//! [`CodexProvider`]'s `verified` is `false`, so nothing falls back to it, and no picker offers
//! it. The `tests/fixtures/codex-docs-*.jsonl` files are written by hand from these sources,
//! not recorded, so they prove the parser matches the docs, not that it matches the CLI:
//! - `learn.chatgpt.com/docs/non-interactive-mode`: `codex exec`, `--json` and sample events
//! - `learn.chatgpt.com/docs/developer-commands`: flags, `login`, `logout`, `CODEX_HOME`
//! - `learn.chatgpt.com/docs/extend/mcp`: `mcp_servers` keys
//! - `openai/codex` `codex-rs/exec/src/exec_events.rs`: item and failure fields
//!
//! The M5 test must, on a real login:
//! 1. Replace the fixtures with sanitized recordings, then check `parse_line` against them.
//! 2. Confirm flags before `resume` are accepted, and `-` reads the prompt from stdin.
//! 3. Confirm `developer_instructions`, `approval_policy` and `model_reasoning_effort` work as `-c` overrides.
//! 4. Confirm `-c mcp_servers.kite.*` starts `kite-mcp` with its environment, and
//!    `default_tools_approval_mode = "approve"` lets its tools run in `exec`.
//! 5. Confirm `KITE_RUN_TOKEN` reaches `kite-mcp` but not the agent's shell commands.
//! 6. Confirm an attachment outside the project can be read, and a warm process waits on stdin.
//! 7. Check the effort levels against current models, and offer a model list.
//! 8. Confirm a write fails in the read-only sandbox, and set `verified` to `true`.
//!
//! ## How a turn runs
//! ```text
//! codex exec --json --skip-git-repo-check --sandbox <s> -c approval_policy="never"
//!            [-m <model>] [-c model_reasoning_effort="<e>"] [-c mcp_servers.…] [resume <id>] -
//! ```
//! One process per turn, with the prompt on stdin, like Claude Code.
//!
//! ## Where Codex differs from Claude Code, and what Kite does
//! - **No permission prompt tool.** Kite's policy gate can't see Codex's commands and edits.
//!   So permissions are the sandbox, and approvals are off: "Ask first" and Plan are
//!   `read-only`, and only "Accept edits" is `workspace-write`. A blocked action fails instead
//!   of asking. Org runs use "Ask first" when they have tools, so a Codex org agent can read
//!   and use Kite's tools, which Kite still judges, but can't change files until this is solved.
//! - **`--add-dir` grants write access**, where Claude's grants reading. Attachments and extra
//!   folders are never passed, so as not to widen writing. An attachment outside the project
//!   is listed by path, and whether the sandbox lets the agent read it is for M5 to confirm.
//! - **Skill rules don't apply.** `TurnOptions::disallowed_tools` are Claude Code permission
//!   rules, and `.claude/skills` isn't read by Codex, so Kite's skills don't reach this agent.
//! - **No text streaming.** `--json` gives whole items, so text arrives one message at a time.
//! - **No identity or plans.** `codex login status` only reports that a login exists, and
//!   Codex doesn't write plan files. There's no cost either: only tokens are reported.
//! - **The run token is in the environment, not `-c`.** Anything in argv shows in `ps`, so
//!   `env_vars` forwards it to the MCP server.
//! - **`usage.input_tokens` includes cached tokens**, as the docs' sample shows, so
//!   [`parse_line`] subtracts them to match [`Usage`]'s fresh + cached split.

use std::path::{Path, PathBuf};

use agent_core::{
    AgentEvent, AuthStatus, BlockKind, PermissionMode, ProviderOptions, Usage, UserInput,
};
use agent_supervisor::SpawnSpec;
use serde_json::{json, Value};

use crate::claude::{render_prompt, MAX_TOOL_OUTPUT_CHARS};
use crate::{env, CliEnv, ProviderStatus, TextOptions, TurnOptions};

/// Provider id stored on chats.
pub const ID: &str = "codex";

/// Find `codex` and read its version. Blocking; call off the UI thread.
pub fn detect() -> (ProviderStatus, Option<CliEnv>) {
    let path_env = env::effective_path();
    let Some(binary) = env::find_binary("codex", &path_env) else {
        return (
            ProviderStatus {
                id: ID.into(),
                installed: false,
                path: None,
                version: None,
                hint: Some("Install Codex first: npm install -g @openai/codex".into()),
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
        hint: version
            .is_none()
            .then(|| format!("{} was found but didn't run.", binary.display())),
        version,
    };
    let env = status.installed.then_some(CliEnv { binary, path_env });
    (status, env)
}

/// The sandbox for a permission mode. Never anything broader than the project, because
/// Kite's policy gate can't see inside a Codex run.
pub fn sandbox(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::AcceptEdits => "workspace-write",
        PermissionMode::Default | PermissionMode::Plan => "read-only",
    }
}

/// A string as a TOML value for `-c`. JSON string escapes are valid in a TOML basic string.
fn toml_string(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

fn config(args: &mut Vec<String>, key: &str, value: String) {
    args.extend(["-c".into(), format!("{key}={value}")]);
}

/// `-c` overrides and environment for the servers in an MCP config file (`{"mcpServers": …}`,
/// the form the org engine writes). Values go in the environment, never argv. A file that
/// can't be read gives nothing: the agent then has no Kite tools, rather than unjudged ones.
pub fn mcp_overrides(path: &Path) -> (Vec<String>, Vec<(String, String)>) {
    let mut args = Vec::new();
    let mut vars = Vec::new();
    let Some(file) = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    else {
        return (args, vars);
    };
    for (name, server) in file["mcpServers"].as_object().into_iter().flatten() {
        let Some(command) = server["command"].as_str() else {
            continue;
        };
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            continue;
        }
        let key = |k: &str| format!("mcp_servers.{name}.{k}");
        config(&mut args, &key("command"), toml_string(command));
        let list = server["args"].as_array().map_or_else(Vec::new, |a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect::<Vec<_>>()
        });
        config(&mut args, &key("args"), json!(list).to_string());
        let env = server["env"].as_object();
        let names: Vec<&String> = env.into_iter().flat_map(|e| e.keys()).collect();
        config(&mut args, &key("env_vars"), json!(names).to_string());
        // Without this server there's no gate for Kite's tools, so the run must not start.
        config(&mut args, &key("required"), "true".into());
        // Kite judges its own tools, and `exec` has nobody to ask.
        config(
            &mut args,
            &key("default_tools_approval_mode"),
            toml_string("approve"),
        );
        for (k, v) in env.into_iter().flatten() {
            if let Some(v) = v.as_str() {
                vars.push((k.clone(), v.to_string()));
            }
        }
    }
    (args, vars)
}

/// The process for one turn. The caller writes the prompt to stdin and closes it. See the
/// module doc for the options Codex has no equivalent for, which are left out on purpose.
pub fn turn_spec(env: &CliEnv, opts: &TurnOptions) -> SpawnSpec {
    let mut args: Vec<String> = [
        "exec",
        "--json",
        "--skip-git-repo-check",
        "--sandbox",
        sandbox(opts.permission_mode),
    ]
    .map(String::from)
    .to_vec();
    config(&mut args, "approval_policy", toml_string("never"));
    if let Some(model) = &opts.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = &opts.effort {
        config(&mut args, "model_reasoning_effort", toml_string(effort));
    }
    let mut vars = account_env(env, opts.config_dir.as_deref());
    if let Some(file) = &opts.mcp_config {
        let (mcp_args, mcp_vars) = mcp_overrides(file);
        args.extend(mcp_args);
        vars.extend(mcp_vars);
    }
    if let Some(id) = &opts.resume {
        args.extend(["resume".into(), id.clone()]);
    }
    args.push("-".into());
    SpawnSpec {
        label: opts.label.clone(),
        program: env.binary.display().to_string(),
        args,
        cwd: Some(opts.cwd.clone()),
        env: vars,
        pipe_stdin: true,
        stream_lines: true,
    }
}

/// The process for a one-shot text call: read-only, no saved session, and without the user's
/// config, so their MCP servers don't load. Codex can't turn its tools off entirely.
pub fn text_spec(env: &CliEnv, opts: &TextOptions) -> SpawnSpec {
    let mut args: Vec<String> = [
        "exec",
        "--json",
        "--ephemeral",
        "--skip-git-repo-check",
        "--ignore-user-config",
        "--sandbox",
        "read-only",
    ]
    .map(String::from)
    .to_vec();
    config(&mut args, "approval_policy", toml_string("never"));
    config(
        &mut args,
        "developer_instructions",
        toml_string(&opts.system),
    );
    if let Some(model) = &opts.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Some(effort) = &opts.effort {
        config(&mut args, "model_reasoning_effort", toml_string(effort));
    }
    args.push("-".into());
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

/// The common effort levels, unchecked against current models, and no models: names change
/// often and vary by plan, so the picker offers the CLI's default until M5 can check a real list.
pub fn options() -> ProviderOptions {
    ProviderOptions {
        provider: ID.into(),
        models: Vec::new(),
        efforts: ["low", "medium", "high"].map(String::from).to_vec(),
    }
}

/// The environment for an account: the user's `PATH`, plus `CODEX_HOME` for an extra login.
pub fn account_env(env: &CliEnv, config_dir: Option<&Path>) -> Vec<(String, String)> {
    let mut vars = vec![("PATH".to_string(), env.path_env.clone())];
    if let Some(dir) = config_dir {
        vars.push(("CODEX_HOME".to_string(), dir.display().to_string()));
    }
    vars
}

/// `codex login`: interactive, so the app runs it in a terminal sheet.
pub fn login_args() -> Vec<String> {
    vec!["login".into()]
}

/// Whether an account is signed in: `codex login status` exits 0 when it is. It doesn't report
/// an email or plan. Blocking.
pub fn auth_status(env: &CliEnv, config_dir: Option<&Path>) -> Result<AuthStatus, String> {
    let out = std::process::Command::new(&env.binary)
        .args(["login", "status"])
        .envs(account_env(env, config_dir))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run codex: {e}"))?;
    Ok(AuthStatus {
        logged_in: out.status.success(),
        email: None,
        plan: None,
    })
}

/// Remove an account's saved credentials. Blocking.
pub fn logout(env: &CliEnv, config_dir: &Path) -> Result<(), String> {
    let out = std::process::Command::new(&env.binary)
        .arg("logout")
        .envs(account_env(env, Some(config_dir)))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run codex: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// What goes on stdin: plain text, since `-` reads the whole prompt from there. Memories come
/// first, in the same words as Claude Code's.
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
    text.push('\n');
    text
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_TOOL_OUTPUT_CHARS).collect()
}

/// A tool item as Kite's tool name and input. Names follow Claude Code's where they mean the
/// same thing, so tool cards read the same. `None` for items that aren't tools.
fn tool_of(item: &Value) -> Option<(String, Value)> {
    match item["type"].as_str()? {
        "command_execution" => Some(("Bash".into(), json!({ "command": item["command"] }))),
        "file_change" => Some((
            "Edit".into(),
            json!({ "file_path": item["changes"][0]["path"], "changes": item["changes"] }),
        )),
        "mcp_tool_call" => Some((
            format!(
                "mcp__{}__{}",
                item["server"].as_str()?,
                item["tool"].as_str()?
            ),
            item["arguments"].clone(),
        )),
        "web_search" => Some(("WebSearch".into(), json!({ "query": item["query"] }))),
        _ => None,
    }
}

/// A finished tool item's output, and whether it failed.
fn tool_output(item: &Value) -> (String, bool) {
    let failed = item["status"] == "failed" || item["status"] == "declined";
    match item["type"].as_str() {
        Some("command_execution") => (
            clip(item["aggregated_output"].as_str().unwrap_or("")),
            failed || item["exit_code"].as_i64().is_some_and(|c| c != 0),
        ),
        Some("mcp_tool_call") => {
            if let Some(message) = item["error"]["message"].as_str() {
                return (clip(message), true);
            }
            let text: Vec<&str> = item["result"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["text"].as_str())
                .collect();
            (clip(&text.join("\n")), failed)
        }
        _ => (String::new(), failed),
    }
}

fn item_events(v: &Value, finished: bool) -> Vec<AgentEvent> {
    let item = &v["item"];
    let Some(id) = item["id"].as_str() else {
        return Vec::new();
    };
    if let Some((name, input)) = tool_of(item) {
        // Some items only ever arrive as finished, so a finished one also opens its block.
        // Opening one twice does nothing.
        let mut events = vec![
            AgentEvent::BlockStart {
                key: id.into(),
                kind: BlockKind::Tool {
                    id: id.into(),
                    name: name.clone(),
                },
            },
            AgentEvent::ToolInput {
                id: id.into(),
                name,
                input,
            },
        ];
        if finished {
            let (output, is_error) = tool_output(item);
            events.push(AgentEvent::ToolResult {
                id: id.into(),
                output,
                is_error,
            });
        }
        return events;
    }
    if !finished {
        return Vec::new();
    }
    match item["type"].as_str() {
        Some("agent_message") => item["text"].as_str().map_or_else(Vec::new, |text| {
            vec![AgentEvent::AssistantText {
                message_id: id.into(),
                text: text.into(),
            }]
        }),
        Some("reasoning") => {
            let est_tokens = item["text"].as_str().map_or(0, |t| t.len() as u64 / 4);
            vec![
                AgentEvent::BlockStart {
                    key: id.into(),
                    kind: BlockKind::Thinking,
                },
                AgentEvent::ThinkingDelta {
                    key: id.into(),
                    est_tokens,
                },
            ]
        }
        _ => Vec::new(),
    }
}

fn result(is_error: bool, text: Option<String>, usage: Option<Usage>) -> AgentEvent {
    AgentEvent::Result {
        is_error,
        text,
        duration_ms: None,
        usage,
        cost_usd: None,
        model: None,
        context_window: None,
        denied_tools: Vec::new(),
        session_id: None,
    }
}

/// Translate one stdout line into events. Non-JSON and unknown lines yield nothing. A
/// top-level `error` line yields nothing too: the CLI also reports retries that way, and a real
/// failure ends in `turn.failed` or a non-zero exit.
pub fn parse_line(line: &str) -> Vec<AgentEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    match v["type"].as_str() {
        Some("thread.started") => v["thread_id"].as_str().map_or_else(Vec::new, |id| {
            vec![AgentEvent::Session {
                session_id: id.into(),
                model: None,
                commands: Vec::new(),
            }]
        }),
        Some("item.started") => item_events(&v, false),
        Some("item.completed") => item_events(&v, true),
        Some("turn.completed") => {
            let u = &v["usage"];
            let cached = u["cached_input_tokens"].as_u64().unwrap_or(0);
            let usage = u.is_object().then(|| Usage {
                input_tokens: u["input_tokens"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_sub(cached),
                output_tokens: u["output_tokens"].as_u64().unwrap_or(0),
                cache_read_tokens: cached,
                cache_write_tokens: 0,
            });
            vec![result(false, None, usage)]
        }
        Some("turn.failed") => vec![result(
            true,
            Some(
                v["error"]["message"]
                    .as_str()
                    .unwrap_or("Codex reported an error")
                    .to_string(),
            ),
            None,
        )],
        _ => Vec::new(),
    }
}

/// The Codex adapter as an [`crate::AgentProvider`]. Not `verified` until M5: see the module doc.
pub struct CodexProvider;

impl crate::AgentProvider for CodexProvider {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "Codex"
    }
    fn verified(&self) -> bool {
        false
    }
    fn detect(&self) -> (ProviderStatus, Option<CliEnv>) {
        detect()
    }
    fn options(&self) -> ProviderOptions {
        options()
    }
    fn turn_spec(&self, env: &CliEnv, opts: &TurnOptions) -> SpawnSpec {
        turn_spec(env, opts)
    }
    fn text_spec(&self, env: &CliEnv, opts: &TextOptions) -> SpawnSpec {
        text_spec(env, opts)
    }
    fn input_line(&self, input: &UserInput, memories: &[String]) -> String {
        input_line(input, memories)
    }
    fn parse_line(&self, line: &str) -> Vec<AgentEvent> {
        parse_line(line)
    }
    fn plans_dir(&self, _config_dir: Option<&Path>) -> Option<PathBuf> {
        None
    }
    fn attachment_dirs(&self, _cwd: &Path, _attachments: &[String]) -> Vec<PathBuf> {
        Vec::new()
    }
    fn account_env(&self, env: &CliEnv, config_dir: Option<&Path>) -> Vec<(String, String)> {
        account_env(env, config_dir)
    }
    fn login_args(&self) -> Vec<String> {
        login_args()
    }
    fn auth_status(&self, env: &CliEnv, config_dir: Option<&Path>) -> Result<AuthStatus, String> {
        auth_status(env, config_dir)
    }
    fn logout(&self, env: &CliEnv, config_dir: &Path) -> Result<(), String> {
        logout(env, config_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<AgentEvent> {
        let path = format!(
            "{}/tests/fixtures/codex-docs-{name}.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .flat_map(parse_line)
            .collect()
    }

    fn cli() -> CliEnv {
        CliEnv {
            binary: "/bin/codex".into(),
            path_env: "/bin".into(),
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> &'a str {
        &args[args.iter().position(|a| a == flag).unwrap() + 1]
    }

    #[test]
    fn a_text_turn_gives_session_message_and_fresh_usage() {
        let ev = fixture("text");
        assert!(
            matches!(&ev[0], AgentEvent::Session { session_id, .. } if session_id == "0199a213-81c0-7800-8aa1-bbab2a035a53")
        );
        assert!(ev.iter().any(|e| matches!(e, AgentEvent::AssistantText { text, .. } if text.starts_with("Repo contains"))));
        match ev.last().unwrap() {
            AgentEvent::Result {
                is_error,
                usage: Some(u),
                ..
            } => {
                assert!(!is_error);
                assert_eq!(
                    (u.input_tokens, u.cache_read_tokens, u.output_tokens),
                    (315, 24448, 122),
                    "cached tokens aren't counted twice"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn tools_map_to_kite_names_with_output_and_failures() {
        let ev = fixture("tool");
        let result = |id: &str| {
            ev.iter()
                .find_map(|e| {
                    matches!(e, AgentEvent::ToolResult { id: i, .. } if i == id).then(|| e.clone())
                })
                .unwrap()
        };
        let named = |id: &str| {
            ev.iter()
                .find_map(|e| match e {
                    AgentEvent::ToolInput { id: i, name, input } if i == id => {
                        Some((name.clone(), input.clone()))
                    }
                    _ => None,
                })
                .unwrap()
        };

        assert_eq!(named("item_1").0, "Bash");
        assert_eq!(named("item_1").1["command"], "bash -lc ls");
        assert!(
            matches!(result("item_1"), AgentEvent::ToolResult { output, is_error: false, .. } if output == "docs\nsdk\n")
        );
        assert!(
            matches!(
                result("item_2"),
                AgentEvent::ToolResult { is_error: true, .. }
            ),
            "a non-zero exit failed"
        );
        assert_eq!(named("item_3").0, "Edit");
        assert_eq!(named("item_3").1["file_path"], "src/a.rs");
        assert_eq!(named("item_4").0, "mcp__kite__task_get");
        assert!(
            matches!(result("item_4"), AgentEvent::ToolResult { output, is_error: false, .. } if output == "a task")
        );
        assert!(
            matches!(result("item_5"), AgentEvent::ToolResult { output, is_error: true, .. } if output == "The Board said no")
        );
        assert_eq!(named("item_6").1["query"], "codex docs");
        assert!(
            !ev.iter()
                .any(|e| matches!(e, AgentEvent::ToolInput { id, .. } if id == "item_7")),
            "a todo list isn't a tool"
        );
    }

    #[test]
    fn a_failed_turn_is_an_error_but_a_retry_notice_is_not() {
        let ev = fixture("failed");
        let results: Vec<_> = ev
            .iter()
            .filter(|e| matches!(e, AgentEvent::Result { .. }))
            .collect();
        assert_eq!(results.len(), 1);
        assert!(
            matches!(results[0], AgentEvent::Result { is_error: true, text: Some(t), .. } if t.contains("usage limit"))
        );
        assert!(parse_line("not json").is_empty());
        assert!(parse_line(r#"{"type":"from.the.future"}"#).is_empty());
    }

    #[test]
    fn long_output_is_clipped() {
        let line = json!({ "type": "item.completed", "item": { "id": "i", "type": "command_execution", "command": "x", "aggregated_output": "é".repeat(MAX_TOOL_OUTPUT_CHARS + 5), "exit_code": 0, "status": "completed" } }).to_string();
        let out = parse_line(&line)
            .into_iter()
            .find_map(|e| match e {
                AgentEvent::ToolResult { output, .. } => Some(output),
                _ => None,
            })
            .unwrap();
        assert_eq!(out.chars().count(), MAX_TOOL_OUTPUT_CHARS);
    }

    #[test]
    fn only_accept_edits_can_write_and_nothing_bypasses_the_sandbox() {
        assert_eq!(sandbox(PermissionMode::Default), "read-only");
        assert_eq!(sandbox(PermissionMode::Plan), "read-only");
        assert_eq!(sandbox(PermissionMode::AcceptEdits), "workspace-write");
        let spec = turn_spec(
            &cli(),
            &TurnOptions {
                extra_dirs: vec!["/outside".into()],
                disallowed_tools: vec!["Skill(x)".into()],
                ..Default::default()
            },
        );
        assert_eq!(after(&spec.args, "--sandbox"), "read-only");
        assert!(spec.args.contains(&"approval_policy=\"never\"".to_string()));
        for banned in [
            "--yolo",
            "--dangerously-bypass-approvals-and-sandbox",
            "--approve-for-me",
            "--add-dir",
            "danger-full-access",
        ] {
            assert!(!spec.args.iter().any(|a| a == banned), "{banned}");
        }
        assert!(CodexProvider.attachment_dirs_are_empty());
    }

    impl CodexProvider {
        fn attachment_dirs_are_empty(&self) -> bool {
            crate::AgentProvider::attachment_dirs(
                self,
                Path::new("/repo"),
                &["/outside/a.png".to_string()],
            )
            .is_empty()
        }
    }

    #[test]
    fn a_turn_passes_its_options_and_reads_the_prompt_from_stdin() {
        let spec = turn_spec(
            &cli(),
            &TurnOptions {
                cwd: "/repo".into(),
                resume: Some("t-1".into()),
                model: Some("m".into()),
                effort: Some("high".into()),
                config_dir: Some("/acct".into()),
                label: "l".into(),
                ..Default::default()
            },
        );
        assert_eq!(&spec.args[..2], ["exec", "--json"]);
        assert_eq!(after(&spec.args, "--model"), "m");
        assert!(spec
            .args
            .contains(&"model_reasoning_effort=\"high\"".to_string()));
        let n = spec.args.len();
        assert_eq!(
            &spec.args[n - 3..],
            ["resume", "t-1", "-"],
            "the prompt comes last, from stdin"
        );
        assert!(spec
            .env
            .contains(&("CODEX_HOME".to_string(), "/acct".to_string())));
        assert!(spec.pipe_stdin && spec.stream_lines);
        assert_eq!(spec.cwd.as_deref(), Some(Path::new("/repo")));
        assert_eq!(*spec.args.last().unwrap(), "-");
        let fresh = turn_spec(&cli(), &TurnOptions::default());
        assert!(!fresh.args.contains(&"resume".to_string()));
    }

    #[test]
    fn the_run_token_never_goes_on_the_command_line() {
        let path = std::env::temp_dir().join(format!("codex-mcp-{}.json", std::process::id()));
        std::fs::write(&path, json!({ "mcpServers": { "kite": { "type": "stdio", "command": "/app/kite", "args": ["--kite-mcp"], "env": { "KITE_API_SOCKET": "/s.sock", "KITE_RUN_TOKEN": "secret-token" } } } }).to_string()).unwrap();
        let spec = turn_spec(
            &cli(),
            &TurnOptions {
                mcp_config: Some(path.clone()),
                ..Default::default()
            },
        );
        std::fs::remove_file(&path).unwrap();

        assert!(!spec.args.iter().any(|a| a.contains("secret-token")));
        assert!(spec
            .env
            .contains(&("KITE_RUN_TOKEN".to_string(), "secret-token".to_string())));
        assert!(spec
            .args
            .contains(&"mcp_servers.kite.command=\"/app/kite\"".to_string()));
        assert!(spec
            .args
            .contains(&"mcp_servers.kite.args=[\"--kite-mcp\"]".to_string()));
        assert!(
            spec.args
                .contains(&"mcp_servers.kite.required=true".to_string()),
            "no gate, no run"
        );
        assert!(spec
            .args
            .iter()
            .any(|a| a.starts_with("mcp_servers.kite.env_vars=") && a.contains("KITE_RUN_TOKEN")));
    }

    #[test]
    fn an_unusable_mcp_file_or_name_adds_nothing() {
        assert_eq!(mcp_overrides(Path::new("/no/such/file")), (vec![], vec![]));
        let path = std::env::temp_dir().join(format!("codex-mcp-bad-{}.json", std::process::id()));
        std::fs::write(
            &path,
            json!({ "mcpServers": { "a.b=c": { "command": "x" } } }).to_string(),
        )
        .unwrap();
        let out = mcp_overrides(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            out,
            (vec![], vec![]),
            "a name can't reach into another config key"
        );
    }

    #[test]
    fn a_text_call_is_read_only_and_saves_nothing() {
        let spec = text_spec(
            &cli(),
            &TextOptions {
                system: "Say \"hi\"\nplease".into(),
                ..Default::default()
            },
        );
        assert_eq!(after(&spec.args, "--sandbox"), "read-only");
        assert!(spec.args.contains(&"--ephemeral".to_string()));
        assert!(spec.args.contains(&"--ignore-user-config".to_string()));
        assert!(
            spec.args
                .contains(&r#"developer_instructions="Say \"hi\"\nplease""#.to_string()),
            "quotes and newlines stay valid TOML"
        );
    }

    #[test]
    fn the_prompt_carries_memories_and_attachments() {
        let input = UserInput {
            text: "Fix it".into(),
            attachments: vec!["/a.txt".into()],
        };
        let line = input_line(&input, &["Use tabs".to_string()]);
        assert!(line.starts_with("Things I've asked"));
        assert!(line.contains("- Use tabs") && line.contains("Fix it") && line.contains("/a.txt"));
    }
}
