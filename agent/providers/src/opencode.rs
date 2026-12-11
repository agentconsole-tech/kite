//! OpenCode CLI adapter.
//!
//! Verified live against OpenCode 2.2.6 (`opencode --version`). One turn is
//! one process, with the prompt on stdin:
//!
//! ```text
//! opencode run --standalone --format json --thinking --agent <agent>
//!              [--model <provider/model[#variant]>] [--session <id>]
//! ```
//!
//! - **`run --format json`** prints one JSON object per line: `step_start`,
//!   `reasoning`, `text`, `tool_use`, `step_finish`, `error`. Text and
//!   reasoning arrive whole (there are no token deltas in JSON mode), so they
//!   become complete blocks/events, not deltas.
//! - **One process per turn**, like Claude Code. `--session <id>` resumes a
//!   session natively; the id comes back on every line, so the runtime
//!   stores it from the first `step_start`.
//! - **`--standalone`** starts a private server for this process. That is what
//!   makes `OPENCODE_CONFIG_CONTENT` (the inline config below) apply: the
//!   user's shared background server reads its own environment at startup and
//!   would ignore a per-turn config. Standalone still uses the same sign-in.
//! - **Project config is off** (`OPENCODE_DISABLE_PROJECT_CONFIG=1`): a cloned
//!   repo's `opencode.json` could otherwise redefine the `plan` agent and
//!   widen a read-only turn. Global OpenCode config still applies.
//! - **Permissions are config, not flags.** `TurnOptions.permission_mode`
//!   selects one of three agents:
//!   - *Accept edits* → the built-in `build` agent (tools allowed).
//!   - *Ask first* → `kite-edit`, a generated primary agent that can read,
//!     change files and use Kite's MCP tools, but not run shell commands,
//!     use Code Mode (`execute`) or spawn subagents. OpenCode can't ask the
//!     policy gate mid-run, so "ask" becomes "edit yes, commands no".
//!   - *Plan* → the built-in `plan` agent, with the same shell/Code Mode/
//!     subagent denials. OpenCode's plan agent writes plans under
//!     `~/.opencode/plan`; [`plans_dir`] points the fold at that folder.
//!   - Kite's `Skill(name)` rules become OpenCode `skill` deny rules.
//!   - *Ask first* edits only inside the working folder, and every
//!     `TurnOptions.deny_paths` glob is denied for every action. From OpenCode
//!     2.2.6's own permission code: rules are globs (`*` crosses `/`, whole
//!     string), the last match wins, no match is `ask`; a file inside the
//!     session folder is named by its relative path and one outside by its
//!     absolute path (plus an `external_directory` check on `<dir>/*`), so
//!     `edit` denied on `/*` refuses exactly the outside edits. Deny rules are
//!     checked before approvals saved with "always", so they can't be undone.
//! - **MCP**: Kite writes the same `{"mcpServers": …}` file it gives Claude.
//!   Each local server is copied into `mcp.servers` with `codemode: false`,
//!   so its tools stay direct tools (a read-only turn denies `execute`, which
//!   would otherwise hide every Code Mode MCP tool). The run token lives in
//!   `OPENCODE_CONFIG_CONTENT` in the environment, never in argv. OpenCode has
//!   no "required server" flag, so a server that fails to start leaves the
//!   agent without Kite's tools rather than refusing the run.
//! - **No permission-prompt tool.** Kite's policy gate can't answer an
//!   `ask` inside a non-interactive OpenCode run. Modes are enforced by the
//!   generated permissions; an action that needs a prompt is denied by
//!   OpenCode. Org runs therefore get the same limitation as Codex.
//! - **Text calls** use a generated `kite-text` agent with the caller's
//!   system prompt and every tool denied, plus `--archived` so scripted
//!   runs stay out of the session list.
//!
//! ## Usage
//! OpenCode reports tokens and cost per model step (`step_finish`), not per
//! turn. [`OpencodeProvider`] adds the steps up and reports the total on the
//! final `Result`; the free [`parse_line`] is stateless and reports only the
//! step on that line.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use agent_core::{
    AgentEvent, AuthStatus, BlockKind, ModelOption, PermissionMode, ProviderOptions, Usage,
    UserInput,
};
use agent_supervisor::SpawnSpec;
use serde_json::{json, Map, Value};

use crate::claude::{render_prompt, MAX_TOOL_OUTPUT_CHARS};
use crate::{env, CliEnv, ProviderStatus, TextOptions, TurnOptions};

/// Provider id stored on chats and accounts.
pub const ID: &str = "opencode";

/// Generated edit agent for "Ask first": can change files, but not run commands.
pub const EDIT_AGENT: &str = "kite-edit";

/// Generated agent for one-shot text calls.
pub const TEXT_AGENT: &str = "kite-text";

const PLAN_AGENT: &str = "plan";
const BUILD_AGENT: &str = "build";

/// Find `opencode` and read its version. Blocking; call off the UI thread.
pub fn detect() -> (ProviderStatus, Option<CliEnv>) {
    let path_env = env::effective_path();
    let Some(binary) = env::find_binary("opencode", &path_env) else {
        return (
            ProviderStatus {
                id: ID.into(),
                installed: false,
                path: None,
                version: None,
                hint: Some("Install OpenCode first: npm install -g @opencode/cli".into()),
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
    let env = status.installed.then(|| CliEnv { binary, path_env });
    (status, env)
}

/// OpenCode's permissions are an ordered list where the last match wins.
/// This is the config passed inline through `OPENCODE_CONFIG_CONTENT`.
fn turn_config(
    mode: PermissionMode,
    mcp_config: Option<&Path>,
    disallowed_tools: &[String],
    deny_paths: &[String],
) -> Value {
    let mut cfg = Map::new();
    let mut permissions: Vec<Value> = Vec::new();

    // Kite's policy gate cannot answer OpenCode's `ask` in a run, so every
    // read-only mode denies the actions that would otherwise need a person.
    if mode != PermissionMode::AcceptEdits {
        permissions.extend([
            json!({ "action": "shell", "resource": "*", "effect": "deny" }),
            json!({ "action": "execute", "resource": "*", "effect": "deny" }),
            json!({ "action": "subagent", "resource": "*", "effect": "deny" }),
        ]);
    }
    // Plan keeps its one write exception (the plan file); see `plans_dir`.
    if mode == PermissionMode::Plan {
        permissions.push(json!({ "action": "edit", "resource": "*", "effect": "deny" }));
    }
    // Kite's per-agent skill rules (`Skill(deploy)`) map onto OpenCode skills.
    for rule in disallowed_tools {
        if let Some(name) = rule
            .strip_prefix("Skill(")
            .and_then(|r| r.strip_suffix(')'))
        {
            permissions.push(json!({ "action": "skill", "resource": name, "effect": "deny" }));
        }
    }
    // "Ask first" changes files only in its own folder. OpenCode names a file
    // inside the session folder by its relative path and one outside by its
    // absolute path, so denying edits to `/*` refuses exactly the outside ones.
    if mode == PermissionMode::Default {
        permissions.push(json!({ "action": "edit", "resource": "/*", "effect": "deny" }));
    }
    // Protected places last, for every action that names a path (read, edit,
    // grep, glob, external_directory…). OpenCode checks deny rules before any
    // approval saved with "always", so nothing can reopen them.
    for glob in deny_paths {
        permissions.push(json!({ "action": "*", "resource": glob, "effect": "deny" }));
    }
    if !permissions.is_empty() {
        cfg.insert("permissions".into(), Value::Array(permissions));
    }

    if mode == PermissionMode::Default {
        let mut agents = Map::new();
        agents.insert(
            EDIT_AGENT.into(),
            json!({
                "description": "Kite's edit agent: reads and changes files in the workspace; commands are denied.",
                "mode": "primary"
            }),
        );
        cfg.insert("agents".into(), Value::Object(agents));
    }

    if let Some(servers) = mcp_servers(mcp_config) {
        cfg.insert("mcp".into(), json!({ "servers": servers }));
    }
    Value::Object(cfg)
}

/// The servers from a Kite MCP config file, in OpenCode's shape. A file that
/// can't be read gives nothing: the agent then has no Kite tools rather than
/// unjudged ones.
fn mcp_servers(path: Option<&Path>) -> Option<Value> {
    let file: Value = serde_json::from_str(&std::fs::read_to_string(path?).ok()?).ok()?;
    let mut out = Map::new();
    for (name, server) in file["mcpServers"].as_object()? {
        // Keep names safe for OpenCode's `<server>_<tool>` tool naming.
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            continue;
        }
        let command = match (&server["command"], &server["args"]) {
            (Value::String(command), _) => {
                let mut cmd = vec![json!(command)];
                if let Some(args) = server["args"].as_array() {
                    cmd.extend(args.iter().cloned());
                }
                cmd
            }
            (Value::Array(cmd), _) => cmd.clone(),
            _ => continue,
        };
        let mut entry = Map::new();
        entry.insert("type".into(), json!("local"));
        entry.insert("command".into(), Value::Array(command));
        // Direct tools: a read-only turn denies `execute`, which Code Mode
        // would otherwise use to reach every MCP tool.
        entry.insert("codemode".into(), json!(false));
        if let Some(vars) = server["env"].as_object() {
            let environment: Map<String, Value> = vars
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), json!(v))))
                .collect();
            if !environment.is_empty() {
                entry.insert("environment".into(), Value::Object(environment));
            }
        }
        out.insert(name.clone(), Value::Object(entry));
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// `model` plus the requested effort as an OpenCode variant (`#high`). The
/// variant is part of the model reference, so an effort without a model is
/// ignored rather than guessed.
fn model_with_variant(model: &str, effort: Option<&str>) -> String {
    match effort.filter(|e| !e.is_empty()) {
        Some(effort) if !model.contains('#') => format!("{model}#{effort}"),
        _ => model.to_string(),
    }
}

/// The process for one turn. The caller writes the prompt to stdin and closes
/// it. `extra_dirs` and `permission_prompt_tool` have no OpenCode equivalent:
/// external reads are allowed by default (so attachments need no flag), and
/// a non-interactive run has nobody to ask.
pub fn turn_spec(env: &CliEnv, opts: &TurnOptions) -> SpawnSpec {
    let agent = match opts.permission_mode {
        PermissionMode::AcceptEdits => BUILD_AGENT,
        PermissionMode::Plan => PLAN_AGENT,
        PermissionMode::Default => EDIT_AGENT,
    };
    let mut args: Vec<String> = [
        "run",
        "--standalone",
        "--format",
        "json",
        "--thinking",
        "--agent",
        agent,
    ]
    .map(String::from)
    .to_vec();
    if let Some(model) = &opts.model {
        args.extend([
            "--model".into(),
            model_with_variant(model, opts.effort.as_deref()),
        ]);
    }
    if let Some(id) = &opts.resume {
        args.extend(["--session".into(), id.clone()]);
    }
    let mut vars = account_env(env, opts.config_dir.as_deref());
    vars.push((
        "OPENCODE_CONFIG_CONTENT".into(),
        turn_config(
            opts.permission_mode,
            opts.mcp_config.as_deref(),
            &opts.disallowed_tools,
            &opts.deny_paths,
        )
        .to_string(),
    ));
    vars.push(("OPENCODE_DISABLE_AUTOUPDATE".into(), "1".into()));
    vars.push(("OPENCODE_DISABLE_PROJECT_CONFIG".into(), "1".into()));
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

/// The process for a one-shot text call: a generated agent whose system
/// prompt replaces OpenCode's own and whose permissions deny every tool.
/// `--archived` keeps scripted sessions out of the user's session list.
pub fn text_spec(env: &CliEnv, opts: &TextOptions) -> SpawnSpec {
    let mut agents = Map::new();
    agents.insert(
        TEXT_AGENT.into(),
        json!({
            "description": "Kite's one-shot text call; no tools, no project work.",
            "mode": "primary",
            "system": opts.system.clone(),
            "permissions": [{ "action": "*", "resource": "*", "effect": "deny" }]
        }),
    );
    let config = json!({ "snapshots": false, "agents": Value::Object(agents) });
    let mut args: Vec<String> = [
        "run",
        "--standalone",
        "--format",
        "json",
        "--agent",
        TEXT_AGENT,
        "--archived",
    ]
    .map(String::from)
    .to_vec();
    if let Some(model) = &opts.model {
        args.extend([
            "--model".into(),
            model_with_variant(model, opts.effort.as_deref()),
        ]);
    }
    let mut vars = account_env(env, opts.config_dir.as_deref());
    vars.push(("OPENCODE_CONFIG_CONTENT".into(), config.to_string()));
    vars.push(("OPENCODE_DISABLE_AUTOUPDATE".into(), "1".into()));
    vars.push(("OPENCODE_DISABLE_PROJECT_CONFIG".into(), "1".into()));
    // A text call isn't an agent session: don't pull in Claude Code's
    // CLAUDE.md/skills through OpenCode's compatibility layer.
    vars.push(("OPENCODE_DISABLE_CLAUDE_CODE".into(), "1".into()));
    vars.push(("OPENCODE_DISABLE_CLAUDE_CODE_SKILLS".into(), "1".into()));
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

/// How long a successful `opencode models` list is reused. The catalog is per
/// machine and changes when integrations/models change; a short TTL keeps the
/// picker fresh without running the CLI on every render.
const MODELS_TTL: Duration = Duration::from_secs(10 * 60);
/// Failed discovery is retried sooner (the CLI may still be starting).
const MODELS_RETRY: Duration = Duration::from_secs(30);

#[derive(Default)]
struct ModelsCache {
    at: Option<Instant>,
    options: Option<ProviderOptions>,
}

static MODELS: OnceLock<Mutex<ModelsCache>> = OnceLock::new();

/// Models and effort levels for the composer pickers. OpenCode's catalog is
/// dynamic (`opencode models`, `provider/model` ids), so it is read from the
/// CLI and cached; a missing CLI or a failed call leaves the picker on the
/// CLI's default. Blocking: callers should run this off the UI thread.
pub fn options() -> ProviderOptions {
    let cache = MODELS.get_or_init(|| Mutex::new(ModelsCache::default()));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(at), Some(opts)) = (guard.at, &guard.options) {
            let ttl = if opts.models.is_empty() {
                MODELS_RETRY
            } else {
                MODELS_TTL
            };
            if at.elapsed() < ttl {
                return opts.clone();
            }
        }
    }
    let opts = discover_options();
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.at = Some(Instant::now());
    guard.options = Some(opts.clone());
    opts
}

fn discover_options() -> ProviderOptions {
    let mut provider = ProviderOptions {
        provider: ID.into(),
        models: Vec::new(),
        efforts: Vec::new(),
    };
    let path = env::effective_path();
    let Some(binary) = env::find_binary("opencode", &path) else {
        return provider;
    };
    let Ok(out) = std::process::Command::new(&binary)
        .arg("models")
        .env("PATH", &path)
        .output()
    else {
        return provider;
    };
    if !out.status.success() {
        return provider;
    }
    provider.models = parse_models(&String::from_utf8_lossy(&out.stdout));
    provider
}

/// The model an OpenCode agent with no model of its own runs on, best first:
/// DeepSeek V4.1 Flash on the OpenCode Go plan, then the free and paid Zen
/// variants. OpenCode's own default comes from the CLI's config and can be a
/// model the account can't pay for ("Insufficient account funds").
pub const DEFAULT_MODELS: &[&str] = &[
    "opencode-go/deepseek-v4.1-flash",
    "opencode/deepseek-v4.1-flash-free",
    "opencode/deepseek-v4.1-flash",
];

/// The first of [`DEFAULT_MODELS`] this machine's catalog offers, else any
/// DeepSeek Flash model it lists; `None` when there's none (or no catalog),
/// so the CLI's own default is used as before.
pub fn default_model(models: &[ModelOption]) -> Option<String> {
    DEFAULT_MODELS
        .iter()
        .find(|id| models.iter().any(|m| m.id == **id))
        .map(|id| id.to_string())
        .or_else(|| {
            models
                .iter()
                .find(|m| m.id.contains("deepseek") && m.id.contains("flash"))
                .map(|m| m.id.clone())
        })
}

/// `opencode models` is one `provider/model` id per line.
pub fn parse_models(output: &str) -> Vec<ModelOption> {
    output
        .lines()
        .map(str::trim)
        .filter_map(|id| {
            let (provider, model) = id.split_once('/')?;
            (!provider.is_empty() && !model.is_empty()).then(|| ModelOption {
                id: id.to_string(),
                label: format!("{model} · {provider}"),
                note: None,
            })
        })
        .collect()
}

/// Where OpenCode's plan agent writes plans. This is a fixed folder under the
/// user's home, not the account config dir (verified on 2.2.6).
pub fn plans_dir(_config_dir: Option<&Path>) -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".opencode").join("plan"))
}

/// OpenCode's read tool may read outside the project by default, so an
/// attachment only needs its path in the prompt.
pub fn attachment_dirs(_cwd: &Path, _attachments: &[String]) -> Vec<PathBuf> {
    Vec::new()
}

/// Environment for running OpenCode as an account: the user's `PATH`, plus a
/// private config/data/cache/state set for extra accounts. OpenCode keeps
/// credentials in its data directory, so pointing only the config dir at an
/// account would share the login.
pub fn account_env(env: &CliEnv, config_dir: Option<&Path>) -> Vec<(String, String)> {
    let mut vars = vec![("PATH".to_string(), env.path_env.clone())];
    if let Some(dir) = config_dir {
        vars.push(("OPENCODE_CONFIG_DIR".into(), dir.display().to_string()));
        for (key, sub) in [
            ("XDG_DATA_HOME", "data"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CACHE_HOME", "cache"),
        ] {
            vars.push((key.into(), dir.join(sub).display().to_string()));
        }
    }
    vars
}

/// `opencode auth login`, interactive (it asks which integration and opens a
/// browser), so the app runs it in a terminal sheet. `--standalone` keeps an
/// extra account's private data dir from colliding with the shared service.
pub fn login_args() -> Vec<String> {
    ["auth", "login", "--standalone"].map(String::from).to_vec()
}

/// Whether an account has any stored integration credential. OpenCode's
/// `auth list` doesn't expose an email or plan, so those stay `None`.
/// Blocking; call off the UI thread.
pub fn auth_status(env: &CliEnv, config_dir: Option<&Path>) -> Result<AuthStatus, String> {
    let out = std::process::Command::new(&env.binary)
        .args(["auth", "list", "--standalone", "--format", "json"])
        .envs(account_env(env, config_dir))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run opencode: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(AuthStatus {
        logged_in: parse_auth_list(&String::from_utf8_lossy(&out.stdout))?,
        email: None,
        plan: None,
    })
}

/// `auth list --format json` → is any integration connected?
pub fn parse_auth_list(json: &str) -> Result<bool, String> {
    let v: Value = serde_json::from_str(json.trim())
        .map_err(|e| format!("Unexpected auth list output: {e}"))?;
    let list = v.as_array().ok_or("Unexpected auth list output")?;
    Ok(list
        .iter()
        .any(|i| i["connections"].as_array().is_some_and(|c| !c.is_empty())))
}

/// Sign out of a private account. Deleting the account's folder afterwards
/// also removes its data, so a failed interactive logout is not fatal.
pub fn logout(env: &CliEnv, config_dir: &Path) -> Result<(), String> {
    let out = std::process::Command::new(&env.binary)
        .args(["auth", "logout", "--standalone"])
        .envs(account_env(env, Some(config_dir)))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run opencode: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// What goes on stdin: plain text, since `opencode run` reads the prompt from
/// stdin when no message argument is given. Memories come first, in the same
/// words as Claude Code's; attachments are absolute paths for its read tool.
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

// ─── One turn's totals ──────────────────────────────────────────────────────

/// Token/cost totals across the model steps of one turn. `finished` starts
/// `true` so the first `step_start` of a turn resets it; `step_start` is also
/// emitted before every tool step, so only that first one marks a new turn.
#[derive(Debug, Default)]
struct Totals {
    input: u64,
    output: u64,
    reasoning: u64,
    cache_read: u64,
    cache_write: u64,
    cost: f64,
    saw_steps: bool,
    started_ms: Option<u64>,
    finished: bool,
    /// The last `step_finish` asked for tools, so the next `step_start` is
    /// another step of this turn, not a new one.
    awaiting_step: bool,
    denied: Vec<String>,
}

impl Totals {
    fn new() -> Self {
        Totals {
            finished: true,
            ..Default::default()
        }
    }

    fn usage(&self) -> Option<Usage> {
        self.saw_steps.then(|| Usage {
            input_tokens: self.input,
            // OpenCode reports reasoning separately; it is model output too.
            output_tokens: self.output + self.reasoning,
            cache_read_tokens: self.cache_read,
            cache_write_tokens: self.cache_write,
        })
    }
}

/// The OpenCode adapter as an [`crate::AgentProvider`]. It keeps each
/// session's totals so a `Result` carries every step's usage, not just the
/// last one, and two sessions parsed at once can't mix their numbers.
pub struct OpencodeProvider {
    totals: Mutex<HashMap<String, Totals>>,
}

impl Default for OpencodeProvider {
    fn default() -> Self {
        Self {
            totals: Mutex::new(HashMap::new()),
        }
    }
}

impl crate::AgentProvider for OpencodeProvider {
    fn id(&self) -> &'static str {
        ID
    }
    fn name(&self) -> &'static str {
        "OpenCode"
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
        let mut totals = self.totals.lock().unwrap_or_else(|e| e.into_inner());
        parse_with(line, &mut totals)
    }
    fn plans_dir(&self, config_dir: Option<&Path>) -> Option<PathBuf> {
        plans_dir(config_dir)
    }
    fn attachment_dirs(&self, cwd: &Path, attachments: &[String]) -> Vec<PathBuf> {
        attachment_dirs(cwd, attachments)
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

// ─── Parsing ────────────────────────────────────────────────────────────────

/// Translate one stdout line into events. Non-JSON and unknown lines yield
/// nothing. This is stateless: a `Result` carries only the step on that line.
/// [`OpencodeProvider`] is the stateful path that adds a whole turn up.
pub fn parse_line(line: &str) -> Vec<AgentEvent> {
    let mut totals = HashMap::new();
    parse_with(line, &mut totals)
}

fn session_of(v: &Value) -> &str {
    v["sessionID"].as_str().unwrap_or("")
}

fn parse_with(line: &str, totals: &mut HashMap<String, Totals>) -> Vec<AgentEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    match v["type"].as_str() {
        Some("step_start") => step_start(&v, totals),
        Some("step_finish") => step_finish(&v, totals),
        Some("text") => text_event(&v),
        Some("reasoning") => reasoning_event(&v),
        Some("tool_use") => tool_events(&v, totals),
        Some("error") => error_event(&v, totals),
        _ => Vec::new(),
    }
}

/// A new turn's first step announces the session. Later steps in the same
/// turn emit nothing (and keep accumulating usage).
fn step_start(v: &Value, totals: &mut HashMap<String, Totals>) -> Vec<AgentEvent> {
    let Some(session_id) = v["sessionID"].as_str() else {
        return Vec::new();
    };
    // Sessions that ended keep no entry; an interrupted one may, so drop
    // finished leftovers before a long-lived provider grows.
    if totals.len() > 64 {
        totals.retain(|_, t| !t.finished);
    }
    let entry = totals
        .entry(session_id.to_string())
        .or_insert_with(Totals::new);
    if !entry.finished && entry.awaiting_step {
        // A later model step in the same turn (step_start follows every
        // `tool-calls` finish). Don't announce the session or reset usage.
        entry.awaiting_step = false;
        return Vec::new();
    }
    *entry = Totals {
        started_ms: v["timestamp"].as_u64(),
        ..Totals::default()
    };
    vec![AgentEvent::Session {
        session_id: session_id.into(),
        model: None,
        commands: Vec::new(),
    }]
}

fn step_finish(v: &Value, totals: &mut HashMap<String, Totals>) -> Vec<AgentEvent> {
    let session_id = session_of(v).to_string();
    let part = &v["part"];
    let tokens = &part["tokens"];
    let entry = totals.entry(session_id.clone()).or_insert_with(Totals::new);
    entry.input += tokens["input"].as_u64().unwrap_or(0);
    entry.output += tokens["output"].as_u64().unwrap_or(0);
    entry.reasoning += tokens["reasoning"].as_u64().unwrap_or(0);
    entry.cache_read += tokens["cache"]["read"].as_u64().unwrap_or(0);
    entry.cache_write += tokens["cache"]["write"].as_u64().unwrap_or(0);
    entry.cost += part["cost"].as_f64().unwrap_or(0.0);
    entry.saw_steps = true;

    let reason = part["reason"].as_str().unwrap_or("");
    if reason == "tool-calls" {
        entry.awaiting_step = true;
        return Vec::new();
    }
    entry.finished = true;
    // A user's Stop kills the process; reporting a result here would turn an
    // interrupted turn into a completed one.
    if reason == "aborted" {
        totals.remove(&session_id);
        return Vec::new();
    }
    let is_error = !matches!(reason, "stop" | "");
    let text = is_error.then(|| format!("OpenCode stopped before finishing ({reason})"));
    let result = result(entry, is_error, text, v);
    totals.remove(&session_id);
    vec![result]
}

/// Tool items are emitted as `tool_use` with a `state`; some arrive only when
/// finished, so a finished one also opens its block (opening twice is a no-op
/// in the fold).
fn tool_events(v: &Value, totals: &mut HashMap<String, Totals>) -> Vec<AgentEvent> {
    let part = &v["part"];
    let Some(id) = part["id"].as_str() else {
        return Vec::new();
    };
    let Some((name, input)) = tool_of(part) else {
        return Vec::new();
    };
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
            name: name.clone(),
            input,
        },
    ];
    let state = &part["state"];
    let status = state["status"].as_str().unwrap_or("");
    if !matches!(status, "completed" | "error") {
        return events;
    }
    let meta = &state["metadata"]["metadata"];
    let is_error = status == "error"
        || meta["error"].as_bool() == Some(true)
        || meta["exit"].as_i64().is_some_and(|code| code != 0);
    let raw = if status == "error" {
        state["error"].as_str().unwrap_or("")
    } else {
        state["output"].as_str().unwrap_or("")
    };
    if is_error && looks_denied(raw) {
        let entry = totals
            .entry(session_of(v).to_string())
            .or_insert_with(Totals::new);
        if !entry.denied.contains(&name) {
            entry.denied.push(name.clone());
        }
    }
    events.push(AgentEvent::ToolResult {
        id: id.into(),
        output: clip(raw),
        is_error,
    });
    events
}

fn text_event(v: &Value) -> Vec<AgentEvent> {
    let part = &v["part"];
    let Some(text) = part["text"].as_str().filter(|t| !t.is_empty()) else {
        return Vec::new();
    };
    let id = part["id"].as_str().unwrap_or("").to_string();
    vec![AgentEvent::AssistantText {
        message_id: id,
        text: text.into(),
    }]
}

/// Reasoning arrives as whole text (JSON mode has no deltas); Kite shows only
/// a size estimate, so the text becomes an estimated token count.
fn reasoning_event(v: &Value) -> Vec<AgentEvent> {
    let part = &v["part"];
    let Some(text) = part["text"].as_str().filter(|t| !t.is_empty()) else {
        return Vec::new();
    };
    let key = part["id"].as_str().unwrap_or("reasoning").to_string();
    let est_tokens = (text.chars().count() / 4).max(1) as u64;
    vec![
        AgentEvent::BlockStart {
            key: key.clone(),
            kind: BlockKind::Thinking,
        },
        AgentEvent::ThinkingDelta { key, est_tokens },
    ]
}

fn error_event(v: &Value, totals: &mut HashMap<String, Totals>) -> Vec<AgentEvent> {
    let session_id = session_of(v).to_string();
    let entry = totals.entry(session_id.clone()).or_insert_with(Totals::new);
    entry.finished = true;
    let text = v["error"]["message"]
        .as_str()
        .unwrap_or("OpenCode reported an error")
        .to_string();
    let result = result(entry, true, Some(text), v);
    totals.remove(&session_id);
    vec![result]
}

fn result(totals: &Totals, is_error: bool, text: Option<String>, v: &Value) -> AgentEvent {
    let duration_ms = totals
        .started_ms
        .zip(v["timestamp"].as_u64())
        .map(|(start, end)| end.saturating_sub(start));
    AgentEvent::Result {
        is_error,
        text,
        duration_ms,
        usage: totals.usage(),
        cost_usd: totals.saw_steps.then_some(totals.cost),
        model: None,
        context_window: None,
        denied_tools: totals.denied.clone(),
        session_id: v["sessionID"].as_str().map(String::from),
    }
}

/// An OpenCode tool as Kite's tool name and input. Built-ins use Claude
/// Code's names where they mean the same thing, so tool cards read the same;
/// anything else is an MCP tool (`<server>_<tool>` → `mcp__<server>__<tool>`).
fn tool_of(part: &Value) -> Option<(String, Value)> {
    let raw = part["tool"].as_str()?;
    let input = &part["state"]["input"];
    let s = |k: &str| input.get(k).and_then(Value::as_str);
    let (name, input) = match raw {
        "bash" | "shell" => ("Bash", json!({ "command": s("command").unwrap_or("") })),
        "read" => ("Read", json!({ "file_path": s("path").unwrap_or("") })),
        "write" => (
            "Write",
            json!({ "file_path": s("path").unwrap_or(""), "content": s("content").unwrap_or("") }),
        ),
        "edit" => (
            "Edit",
            json!({
                "file_path": s("file_path").or_else(|| s("path")).unwrap_or(""),
                "old_string": s("old_string").unwrap_or(""),
                "new_string": s("new_string").unwrap_or("")
            }),
        ),
        "patch" => ("Edit", input.clone()),
        "glob" => (
            "Glob",
            json!({ "pattern": s("pattern").unwrap_or(""), "path": s("path") }),
        ),
        "grep" => (
            "Grep",
            json!({ "pattern": s("pattern").unwrap_or(""), "path": s("path") }),
        ),
        "list" => ("Glob", json!({ "pattern": "*", "path": s("path") })),
        "webfetch" => ("WebFetch", json!({ "url": s("url").unwrap_or("") })),
        "websearch" => ("WebSearch", json!({ "query": s("query").unwrap_or("") })),
        "task" | "subagent" => (
            "Task",
            json!({ "description": s("description").unwrap_or(""), "prompt": s("prompt").unwrap_or(""), "agent": s("agent") }),
        ),
        "todowrite" | "todo" => ("TodoWrite", input.clone()),
        "question" => ("Question", input.clone()),
        "skill" => ("Skill", json!({ "name": s("id").unwrap_or("") })),
        "list_mcp_resources" => ("ListMcpResources", input.clone()),
        "read_mcp_resource" => ("ReadMcpResource", input.clone()),
        "experimental_image_generate" => ("ImageGenerate", input.clone()),
        "browser" => ("Browser", input.clone()),
        other => match other.split_once('_') {
            Some((server, tool)) => return Some((format!("mcp__{server}__{tool}"), input.clone())),
            None => (other, input.clone()),
        },
    };
    Some((name.to_string(), input))
}

/// A permission denial is how OpenCode reports a tool hidden by the generated
/// permissions (the tool is removed, so its error says "No tool named …").
fn looks_denied(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    message.contains("No tool named")
        || message.contains("Cannot use")
        || lower.contains("permission")
        || lower.contains("denied")
        || lower.contains("not allowed")
}

/// Cut to [`MAX_TOOL_OUTPUT_CHARS`] on a char boundary, marking the cut.
fn clip(s: &str) -> String {
    match s.char_indices().nth(MAX_TOOL_OUTPUT_CHARS) {
        Some((i, _)) => format!("{}\n… (truncated)", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentProvider;

    fn fixture(name: &str) -> Vec<AgentEvent> {
        let path = format!(
            "{}/tests/fixtures/opencode-2.2.6-{name}.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .flat_map(parse_line)
            .collect()
    }

    fn provider_fixture(name: &str) -> Vec<AgentEvent> {
        let path = format!(
            "{}/tests/fixtures/opencode-2.2.6-{name}.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        let p = OpencodeProvider::default();
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .flat_map(|line| p.parse_line(line))
            .collect()
    }

    fn cli() -> CliEnv {
        CliEnv {
            binary: "/bin/opencode".into(),
            path_env: "/bin".into(),
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> &'a str {
        &args[args.iter().position(|a| a == flag).unwrap() + 1]
    }

    fn env_of<'a>(spec: &'a SpawnSpec, key: &str) -> &'a str {
        &spec.env.iter().find(|(k, _)| k == key).unwrap().1
    }

    fn config_of(spec: &SpawnSpec) -> Value {
        serde_json::from_str(env_of(spec, "OPENCODE_CONFIG_CONTENT")).unwrap()
    }

    #[test]
    fn a_text_turn_streams_a_message_and_finishes_with_usage() {
        let ev = fixture("text");
        assert!(
            matches!(&ev[0], AgentEvent::Session { session_id, .. } if session_id.starts_with("ses_"))
        );
        assert!(ev
            .iter()
            .any(|e| matches!(e, AgentEvent::ThinkingDelta { est_tokens, .. } if *est_tokens > 0)));
        assert!(ev.iter().any(
            |e| matches!(e, AgentEvent::AssistantText { text, .. } if text == "hello from kite")
        ));
        match ev.last().unwrap() {
            AgentEvent::Result {
                is_error,
                usage: Some(u),
                ..
            } => {
                assert!(!is_error);
                assert_eq!((u.input_tokens, u.cache_read_tokens), (26, 7232));
                assert_eq!(u.output_tokens, 28, "output includes reasoning");
            }
            other => panic!("expected Result last, got {other:?}"),
        }
    }

    #[test]
    fn a_tool_turn_maps_names_inputs_and_output_and_adds_up_steps() {
        let ev = provider_fixture("tool");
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
            if *i == id && input["file_path"] == "a.txt")));
        assert!(ev.iter().any(
            |e| matches!(e, AgentEvent::ToolResult { id: i, output, is_error: false }
            if *i == id && output.contains("alpha"))
        ));
        match ev.last().unwrap() {
            AgentEvent::Result {
                usage: Some(u),
                is_error: false,
                ..
            } => {
                assert_eq!(u.input_tokens, 130, "both model steps count");
                assert_eq!(u.cache_read_tokens, 14464);
                assert_eq!(u.output_tokens, 73);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_plan_turn_writes_the_plan_and_records_denied_shell_use() {
        let p = OpencodeProvider::default();
        let path = format!(
            "{}/tests/fixtures/opencode-2.2.6-plan.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut events = Vec::new();
        for line in std::fs::read_to_string(path).unwrap().lines() {
            events.extend(p.parse_line(line));
        }
        // The fixture's plan path is under the plans folder `plans_dir` names.
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::ToolInput { name, input, .. }
            if name == "Write" && input["file_path"] == "/Users/dev/.opencode/plan/add-readme.md"))
        );
        match events.last().unwrap() {
            AgentEvent::Result {
                is_error: false,
                denied_tools,
                ..
            } => {
                assert_eq!(
                    denied_tools,
                    &vec!["Bash".to_string()],
                    "denied tools are listed once"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_failed_model_is_an_error_result() {
        let ev = fixture("error");
        match ev.last().unwrap() {
            AgentEvent::Result {
                is_error: true,
                text: Some(text),
                usage: None,
                ..
            } => {
                assert!(text.contains("Model unavailable"), "{text}");
            }
            other => panic!("{other:?}"),
        }
        assert!(parse_line("not json").is_empty());
        assert!(parse_line(r#"{"type":"from.the.future"}"#).is_empty());
    }

    #[test]
    fn each_permission_mode_picks_the_right_agent_and_permissions() {
        let edit = turn_spec(&cli(), &TurnOptions::default());
        assert_eq!(after(&edit.args, "--agent"), EDIT_AGENT);
        let cfg = config_of(&edit);
        assert!(
            cfg["agents"][EDIT_AGENT]["permissions"].is_null(),
            "Ask first can change files (commands are still denied)"
        );
        for action in ["shell", "execute", "subagent"] {
            assert!(
                cfg["permissions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["action"] == action && r["effect"] == "deny"),
                "{action}"
            );
        }

        let plan = turn_spec(
            &cli(),
            &TurnOptions {
                permission_mode: PermissionMode::Plan,
                ..Default::default()
            },
        );
        assert_eq!(after(&plan.args, "--agent"), PLAN_AGENT);
        let cfg = config_of(&plan);
        assert!(cfg["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["action"] == "edit" && r["effect"] == "deny"));

        let edits = turn_spec(
            &cli(),
            &TurnOptions {
                permission_mode: PermissionMode::AcceptEdits,
                ..Default::default()
            },
        );
        assert_eq!(after(&edits.args, "--agent"), BUILD_AGENT);
        assert!(config_of(&edits)["permissions"].is_null());
    }

    #[test]
    fn a_turn_passes_its_options_and_reads_the_prompt_from_stdin() {
        let spec = turn_spec(
            &cli(),
            &TurnOptions {
                cwd: "/repo".into(),
                resume: Some("ses_1".into()),
                model: Some("opencode-go/beam-free".into()),
                effort: Some("high".into()),
                permission_mode: PermissionMode::AcceptEdits,
                config_dir: Some("/accounts/one".into()),
                label: "t".into(),
                ..Default::default()
            },
        );
        assert_eq!(
            &spec.args[..5],
            ["run", "--standalone", "--format", "json", "--thinking"]
        );
        assert_eq!(after(&spec.args, "--model"), "opencode-go/beam-free#high");
        let n = spec.args.len();
        assert_eq!(&spec.args[n - 2..], ["--session", "ses_1"]);
        assert!(spec.pipe_stdin && spec.stream_lines);
        assert_eq!(spec.cwd.as_deref(), Some(Path::new("/repo")));
        assert!(spec.env.contains(&(
            "OPENCODE_CONFIG_DIR".to_string(),
            "/accounts/one".to_string()
        )));
        assert!(spec.env.contains(&(
            "XDG_DATA_HOME".to_string(),
            "/accounts/one/data".to_string()
        )));
        assert_eq!(
            env_of(&spec, "OPENCODE_DISABLE_PROJECT_CONFIG"),
            "1",
            "a repo config can't widen the turn"
        );
        assert!(
            !spec.args.iter().any(|a| a.contains("hello")),
            "the prompt never goes in argv"
        );
    }

    #[test]
    fn mcp_servers_become_direct_tools_and_keep_secrets_out_of_argv() {
        let path = std::env::temp_dir().join(format!("opencode-mcp-{}.json", std::process::id()));
        std::fs::write(
            &path,
            json!({ "mcpServers": { "kite": {
                "type": "stdio",
                "command": "/app/kite",
                "args": ["--kite-mcp"],
                "env": { "KITE_API_SOCKET": "/s.sock", "KITE_RUN_TOKEN": "secret-token" }
            } } })
            .to_string(),
        )
        .unwrap();
        let spec = turn_spec(
            &cli(),
            &TurnOptions {
                mcp_config: Some(path.clone()),
                ..Default::default()
            },
        );
        std::fs::remove_file(&path).unwrap();

        assert!(!spec.args.iter().any(|a| a.contains("secret-token")));
        let cfg = config_of(&spec);
        let server = &cfg["mcp"]["servers"]["kite"];
        assert_eq!(server["type"], "local");
        assert_eq!(server["command"], json!(["/app/kite", "--kite-mcp"]));
        assert_eq!(server["codemode"], false, "direct tools, not Code Mode");
        assert_eq!(server["environment"]["KITE_RUN_TOKEN"], "secret-token");
    }

    #[test]
    fn ask_first_edits_stay_inside_and_protected_paths_are_denied() {
        let env = CliEnv { binary: "/bin/opencode".into(), path_env: "/bin".into() };
        let spec = turn_spec(
            &env,
            &TurnOptions {
                cwd: "/work/K-1".into(),
                permission_mode: PermissionMode::Default,
                deny_paths: vec!["/Users/me/.ssh/*".into(), "/data/kite/*.sqlite3".into()],
                ..Default::default()
            },
        );
        let cfg = config_of(&spec);
        let rules = cfg["permissions"].as_array().unwrap();
        // OpenCode's matcher (zB): the whole string, `*` → `.*`, last match wins.
        let matches = |s: &str, pat: &str| {
            let re = format!("^{}$", regex_lite_escape(pat));
            simple_match(&re, s)
        };
        let effect = |action: &str, resource: &str| {
            rules
                .iter()
                .rev()
                .find(|r| matches(action, r["action"].as_str().unwrap()) && matches(resource, r["resource"].as_str().unwrap()))
                .map(|r| r["effect"].as_str().unwrap().to_string())
        };
        assert_eq!(effect("edit", "src/main.rs"), None, "inside: OpenCode's own default");
        assert_eq!(effect("edit", "/Users/me/notes.txt").as_deref(), Some("deny"), "outside the folder");
        assert_eq!(effect("read", "/Users/me/.ssh/id_ed25519").as_deref(), Some("deny"));
        assert_eq!(effect("external_directory", "/Users/me/.ssh/*").as_deref(), Some("deny"));
        assert_eq!(effect("read", "/data/kite/org/org.sqlite3").as_deref(), Some("deny"));
        assert_eq!(effect("read", "src/main.rs"), None);
        // Accept edits (a person's own chat) isn't confined, but still can't reach protected paths.
        let build = turn_spec(&env, &TurnOptions { cwd: "/w".into(), permission_mode: PermissionMode::AcceptEdits, deny_paths: vec!["/Users/me/.ssh/*".into()], ..Default::default() });
        let rules = config_of(&build)["permissions"].as_array().unwrap().clone();
        assert!(rules.iter().all(|r| r["action"] != "edit"));
        assert!(rules.iter().any(|r| r["resource"] == "/Users/me/.ssh/*" && r["effect"] == "deny"));
    }

    /// Escape a glob into a regex the way OpenCode's matcher does.
    fn regex_lite_escape(pat: &str) -> String {
        let mut out = String::new();
        for c in pat.chars() {
            match c {
                '*' => out.push_str(".*"),
                '?' => out.push('.'),
                '.' | '+' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '[' | ']' | '\\' => {
                    out.push('\\');
                    out.push(c);
                }
                c => out.push(c),
            }
        }
        out
    }

    /// A tiny matcher for the anchored `.`/`.*` regexes above (no regex crate here).
    fn simple_match(re: &str, s: &str) -> bool {
        fn go(p: &[char], s: &[char]) -> bool {
            match p {
                [] => s.is_empty(),
                ['^', rest @ ..] => go(rest, s),
                ['$'] => s.is_empty(),
                ['.', '*', rest @ ..] => (0..=s.len()).any(|i| go(rest, &s[i..])),
                ['\\', c, rest @ ..] => s.first() == Some(c) && go(rest, &s[1..]),
                ['.', rest @ ..] => !s.is_empty() && go(rest, &s[1..]),
                [c, rest @ ..] => s.first() == Some(c) && go(rest, &s[1..]),
            }
        }
        let p: Vec<char> = re.chars().collect();
        let s: Vec<char> = s.chars().collect();
        go(&p, &s)
    }

    #[test]
    fn skill_rules_become_skill_permissions_and_bad_mcp_files_add_nothing() {
        let spec = turn_spec(
            &cli(),
            &TurnOptions {
                permission_mode: PermissionMode::AcceptEdits,
                disallowed_tools: vec!["Skill(deploy)".into(), "Bash(rm)".into()],
                mcp_config: Some("/no/such/file".into()),
                ..Default::default()
            },
        );
        let cfg = config_of(&spec);
        let rules = cfg["permissions"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(
            (rules[0]["action"].as_str(), rules[0]["resource"].as_str()),
            (Some("skill"), Some("deploy"))
        );
        assert!(cfg["mcp"].is_null(), "no gate, no Kite tools");
    }

    #[test]
    fn a_text_call_denies_every_tool_and_replaces_the_system_prompt() {
        let spec = text_spec(
            &cli(),
            &TextOptions {
                system: "Say \"hi\"\nplease".into(),
                model: Some("m".into()),
                ..Default::default()
            },
        );
        assert_eq!(after(&spec.args, "--agent"), TEXT_AGENT);
        assert!(spec.args.contains(&"--archived".to_string()));
        let cfg = config_of(&spec);
        assert_eq!(cfg["agents"][TEXT_AGENT]["system"], "Say \"hi\"\nplease");
        assert_eq!(cfg["agents"][TEXT_AGENT]["permissions"][0]["action"], "*");
        assert_eq!(cfg["snapshots"], false);
        assert_eq!(env_of(&spec, "OPENCODE_DISABLE_CLAUDE_CODE"), "1");
        assert!(spec.pipe_stdin && spec.stream_lines);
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

    #[test]
    fn parses_auth_list_json() {
        let v = r#"[{"id":"opencode","connections":[{"type":"credential","id":"c"}]}]"#;
        assert!(parse_auth_list(v).unwrap());
        assert!(!parse_auth_list("[]").unwrap());
        assert!(!parse_auth_list(r#"[{"id":"x","connections":[]}]"#).unwrap());
        assert!(parse_auth_list("not json").is_err());
    }

    #[test]
    fn the_plan_folder_is_opencodes_fixed_home_folder() {
        let dir = plans_dir(None).expect("home");
        assert!(dir.ends_with(".opencode/plan"));
        assert_eq!(
            dir,
            plans_dir(Some(Path::new("/account"))).unwrap(),
            "not account-relative"
        );
    }

    #[test]
    fn the_default_is_deepseek_flash_on_the_go_plan_first() {
        let go = parse_models("opencode/deepseek-v4.1-flash\nopencode-go/deepseek-v4.1-flash\n");
        assert_eq!(default_model(&go).as_deref(), Some("opencode-go/deepseek-v4.1-flash"));
        let zen = parse_models("opencode/deepseek-v4.1-flash\nopencode/deepseek-v4.1-flash-free\n");
        assert_eq!(default_model(&zen).as_deref(), Some("opencode/deepseek-v4.1-flash-free"));
        let other = parse_models("acme/deepseek-v5-flash\n");
        assert_eq!(default_model(&other).as_deref(), Some("acme/deepseek-v5-flash"));
        assert_eq!(default_model(&parse_models("opencode/iceman-free\n")), None);
    }

    #[test]
    fn model_catalog_lines_become_picker_options() {
        let models = parse_models("opencode-go/beam-free\n\nopencode-go/deepseek-v4.1-flash\nopencode/iceman-free\nnot-a-model\n");
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            [
                "opencode-go/beam-free",
                "opencode-go/deepseek-v4.1-flash",
                "opencode/iceman-free"
            ]
        );
        assert_eq!(models[1].label, "deepseek-v4.1-flash · opencode-go");
        assert!(parse_models("").is_empty());
    }

    #[test]
    fn only_an_effort_with_a_model_becomes_a_variant() {
        assert_eq!(model_with_variant("p/m", Some("high")), "p/m#high");
        assert_eq!(model_with_variant("p/m#low", Some("high")), "p/m#low");
        assert_eq!(model_with_variant("p/m", None), "p/m");
    }

    #[test]
    fn long_output_is_clipped() {
        let line = json!({ "type": "tool_use", "part": {
            "id": "i", "tool": "read", "state": { "status": "completed", "output": "é".repeat(MAX_TOOL_OUTPUT_CHARS + 5) }
        } })
        .to_string();
        let out = parse_line(&line)
            .into_iter()
            .find_map(|e| match e {
                AgentEvent::ToolResult { output, .. } => Some(output),
                _ => None,
            })
            .unwrap();
        assert!(
            out.starts_with(&"é".repeat(MAX_TOOL_OUTPUT_CHARS)) && out.ends_with("(truncated)")
        );
    }
}
