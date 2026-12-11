//! The engine's two ports (hexagonal):
//! [`Executor`] runs agent turns, [`Workspaces`] gives each task an isolated
//! folder. The app plugs in `RuntimeExecutor` (Kite's agent runtime) and
//! `GitWorkspaces`; tests plug in fakes and temporary git repos.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use org_core::secrets::{RunEnv, SecretValue};
use org_core::{Agent, Id, Task};
use serde::Serialize;

/// Everything needed to open (or reuse) the chat a run talks in.
#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub run_id: Id,
    pub agent: Agent,
    pub task: Task,
    pub workdir: PathBuf,
    /// Chat of the agent's previous run on this task, to continue it.
    pub resume_chat: Option<String>,
    /// Kite's tools for this run (`kite-mcp` + the policy gate), if enabled.
    pub tools: Option<RunTools>,
    /// The secrets bound to this run, as environment.
    pub env: RunEnv,
    /// The skills this run gets and the ones it's blocked from.
    pub skills: RunSkills,
    /// Run on another machine (an SSH environment): how to reach it. `None` = this Mac.
    pub remote: Option<RemoteRun>,
    /// Extra CLI settings JSON (Claude `--settings`): the company's OS sandbox
    /// (`org_core::sandbox::claude_settings`). `None` = the CLI's own.
    pub settings: Option<String>,
    /// Places the agent must never touch, as globs (`policy::Scope::deny_globs`):
    /// enforced as deny rules by CLIs that don't consult Kite's gate (OpenCode).
    pub deny_paths: Vec<String>,
}

/// How a run's CLI reaches another machine, built by the engine for SSH
/// environments: `program args… '<command> <the CLI's quoted args>'`, with
/// the CLI's local paths rewritten through `path_map`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteRun {
    pub program: String,
    pub args: Vec<String>,
    pub command: String,
    pub path_map: Vec<(String, String)>,
}

/// What an agent's skill rule means for one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunSkills {
    /// Folders holding its library skills (`--add-dir`).
    pub add_dirs: Vec<PathBuf>,
    /// Permission rules, like `Skill(deploy)`.
    pub disallowed_tools: Vec<String>,
}

/// What the CLI needs to load Kite's tools for one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTools {
    /// `--mcp-config` file (holds the run token; owner-only, deleted after the run).
    pub mcp_config: PathBuf,
    /// `--permission-prompt-tool`, e.g. `mcp__kite__permission`.
    pub permission_prompt_tool: String,
}

/// One line of an agent setup check (`runs-adapters/validation`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckStep {
    /// "Claude Code installed", "Signed in", "Model".
    pub label: String,
    pub ok: bool,
    /// What was found, or what to do about it.
    pub detail: String,
}

/// Can this agent run right now? Each step says what was checked.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCheck {
    /// Every step passed.
    pub ok: bool,
    pub steps: Vec<CheckStep>,
}

/// Runs agent turns. Two phases so the run records its chat before the turn
/// can finish (a fast failure must find its run).
#[async_trait]
pub trait Executor: Send + Sync + 'static {
    /// Open or reuse a chat for this run; returns its id.
    async fn open_chat(&self, req: &ChatRequest) -> Result<String, String>;
    /// Send the prompt. The result arrives later via `Engine::turn_finished`.
    async fn send(&self, chat_id: &str, prompt: &str) -> Result<(), String>;
    /// Stop the running turn (graceful signal, then force kill).
    async fn stop(&self, chat_id: &str);
    /// The run is over: drop per-run launch settings (its tools).
    async fn release(&self, _chat_id: &str) {}
    /// How the agent's runs are paid: `Subscription` when its account is on a
    /// plan (Claude Pro/Max), else `Api`.
    fn billing_of(&self, _agent: &Agent) -> org_core::budget::Billing {
        org_core::budget::Billing::Api
    }
    /// The cost a chat reported after the fact, for runs that ended unpriced.
    fn recover_cost(&self, _chat_id: &str) -> Option<f64> {
        None
    }
    /// The OS process id of the CLI running a chat's turn right now, if the
    /// executor knows it. A run token is only accepted from that process or
    /// its descendants (org-api checks). `None` = not checked.
    fn run_pid(&self, _chat_id: &str) -> Option<u32> {
        None
    }
    /// The tool a chat's last turn was still running when Kite closed (its
    /// outcome is uncertain), from the saved transcript. `None` = none, or the
    /// executor doesn't keep transcripts.
    fn interrupted_tool(&self, _chat_id: &str) -> Option<String> {
        None
    }
    /// The provider a chat is currently bound to. `None` when the executor
    /// doesn't own chats (tests) or the chat is unknown.
    fn chat_provider(&self, _chat_id: &str) -> Option<String> {
        None
    }
    /// Check the agent's CLI, sign-in and model before it runs. Executors
    /// that can't check report a single "not checked" step.
    async fn check_agent(&self, _agent: &Agent) -> AgentCheck {
        AgentCheck {
            ok: true,
            steps: vec![CheckStep {
                label: "Runtime".into(),
                ok: true,
                detail: "This executor doesn't check setups".into(),
            }],
        }
    }
    /// The skills an agent's account gives it.
    fn account_skills(&self, _agent: &Agent) -> Vec<agent_skills::Skill> {
        Vec::new()
    }
    /// Skills elsewhere on this machine, by where they were found (Skills → Discover).
    fn other_skill_sources(&self) -> Vec<(String, Vec<agent_skills::Skill>)> {
        Vec::new()
    }
    /// Names the CLI itself reported for this agent's account last time
    /// (plugins, built-ins), so a limited agent is blocked from those too.
    fn cli_reported_skills(&self, _agent: &Agent) -> Vec<String> {
        Vec::new()
    }
    /// Can a message go into a running turn? `Err` says why not (shown to the Board).
    fn steer_support(&self) -> Result<(), String> {
        Err("This agent's CLI can't take a message mid-turn".into())
    }
    /// Deliver `text` into the running turn of `chat_id` (`steering/steer`).
    async fn steer(&self, _chat_id: &str, _text: &str) -> Result<(), String> {
        Err("This agent's CLI can't take a message mid-turn".into())
    }
    /// What's known about an account for pool routing: signed in, latest usage.
    /// Default: signed in, usage unknown.
    fn account_usage(&self, account_id: &str) -> org_core::account_pools::MemberUsage {
        org_core::account_pools::MemberUsage {
            account_id: account_id.into(),
            signed_in: true,
            utilization: None,
            resets_at: None,
        }
    }
}

/// Where secret values live. The app plugs in the OS Keychain; tests a map.
/// Each value is one item under `(secret id, version)`. Calls may block (a
/// Keychain prompt), so the engine runs them off the async threads.
pub trait SecretVault: Send + Sync + std::fmt::Debug + 'static {
    /// Store a value, replacing any at that version.
    fn put(&self, secret_id: &str, version: i64, value: &SecretValue) -> Result<(), String>;
    /// Read a value; `Ok(None)` if there is none.
    fn get(&self, secret_id: &str, version: i64) -> Result<Option<SecretValue>, String>;
    /// Remove a value. Removing nothing is fine.
    fn delete(&self, secret_id: &str, version: i64) -> Result<(), String>;
}

/// Reaches Composio. Implemented over HTTP in `org-connect`; a fake in tests. The key is
/// passed per call and must never appear in an error.
#[async_trait]
pub trait AppGateway: Send + Sync + std::fmt::Debug + 'static {
    /// The names of the tools the connection serves. Fails if the key doesn't work.
    async fn list_tools(&self, key: &SecretValue) -> Result<Vec<String>, String>;
    /// Call one tool; returns the MCP tool result. `Err` means it never got an answer.
    async fn call_tool(
        &self,
        key: &SecretValue,
        tool: &str,
        arguments: serde_json::Value,
    ) -> Result<serde_json::Value, String>;
}

/// Reaches the Anthropic Managed Agents API. Implemented over HTTP in
/// `org-connect`; a fake in tests. The API key is passed per call and never
/// appears in an error.
#[async_trait]
pub trait ManagedProvider: Send + Sync + std::fmt::Debug + 'static {
    /// `GET path` (a path such as `/v1/agents`).
    async fn get(&self, key: &SecretValue, path: &str) -> Result<serde_json::Value, String>;
    /// `POST path` with a JSON body.
    async fn post(
        &self,
        key: &SecretValue,
        path: &str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, String>;
}

/// One request from a flow, filled in and signed.
#[derive(Clone)]
pub struct FlowRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub timeout_ms: u64,
}

/// The answer to a [`FlowRequest`].
#[derive(Debug, Clone)]
pub struct FlowResponse {
    pub status: u16,
    pub body: String,
}

/// A short command's result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandOutput {
    /// Exited with status 0.
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// This Mac's own messages (iMessage): read the Messages database, send
/// through the Messages app. The app implements it in `org-connect`; tests use a fake.
#[async_trait]
pub trait LocalMessages: Send + Sync + std::fmt::Debug + 'static {
    /// Messages of `target` after row `after` (`None`: only the newest one, to
    /// mark "now"), as `{"messages": [{rowid, guid, handle, chat, text,
    /// is_from_me, attachments: [path]}]}`, the shape `org_core::channels` reads.
    async fn fetch(
        &self,
        target: &str,
        after: Option<i64>,
        limit: u32,
    ) -> Result<serde_json::Value, String>;
    /// Send `text` to a conversation (a handle, or a group chat id).
    async fn send(&self, to: &str, text: &str) -> Result<(), String>;
    /// Send the file at `path` to a conversation.
    async fn send_file(&self, _to: &str, _path: &std::path::Path) -> Result<(), String> {
        Err("Sending files isn't available here".into())
    }
}

/// Downloads a file from an `https://` link, at most `max_bytes`
/// (channel attachments). `org-connect` implements it; tests use a fake.
#[async_trait]
pub trait Downloader: Send + Sync + std::fmt::Debug + 'static {
    /// The bytes at `url`; `Err` says why (status, too large, not https).
    async fn download(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String>;
}

/// Runs short, bounded commands (environment probes, vault CLIs). No shell:
/// a program and its arguments. `Err` = couldn't start or timed out.
#[async_trait]
pub trait CommandRunner: Send + Sync + std::fmt::Debug + 'static {
    /// Run `program args…`, killing it after `timeout`.
    async fn run(
        &self,
        program: &str,
        args: &[String],
        timeout: std::time::Duration,
    ) -> Result<CommandOutput, String>;
}

/// Starts long-running supervised processes for workspace services. The app's
/// is the agent Supervisor (process groups, tree kill, killed when Kite quits).
#[async_trait]
pub trait ServiceRunner: Send + Sync + std::fmt::Debug + 'static {
    /// Start `program args…` in `cwd`; returns a handle.
    async fn start(
        &self,
        label: &str,
        program: &str,
        args: &[String],
        cwd: &std::path::Path,
    ) -> Result<String, String>;
    /// Stop it (process tree).
    async fn stop(&self, handle: &str);
    /// Its newest output lines (bounded).
    fn output(&self, handle: &str) -> Vec<String>;
    /// `None` while running; `Some(how it ended)` once it has.
    fn exited(&self, handle: &str) -> Option<String>;
}

/// One plain text call of a model: no tools, no session, nothing kept
/// (decision and fast-response providers). Kite's comes from the
/// founder's agent CLI (`brain/llm`'s `AgentClient`, wired in the app); `Err`
/// is worded for a person.
#[async_trait]
pub trait QuickModel: Send + Sync + std::fmt::Debug + 'static {
    /// Answer `prompt` under `system`, with `model` or the CLI's default.
    async fn complete(
        &self,
        model: Option<&str>,
        system: &str,
        prompt: &str,
    ) -> Result<String, String>;
}

/// Sends flow requests. Must not follow redirects. Any status is an answer; `Err` means
/// no answer, worded for a person and holding no header values.
#[async_trait]
pub trait HttpSender: Send + Sync + std::fmt::Debug + 'static {
    /// Send one request.
    async fn send(&self, req: FlowRequest) -> Result<FlowResponse, String>;
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnEnd {
    Done,
    /// Stopped (pause, terminate, interrupt) or cut off by an app restart.
    Interrupted,
    Error,
}

/// How a turn ended, from the runtime's point of view.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnOutcome {
    pub chat_id: String,
    pub end: TurnEnd,
    pub provider: String,
    pub model: Option<String>,
    /// `None` when the CLI reported tokens without a price.
    pub cost_usd: Option<f64>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub error: Option<String>,
    /// The agent's final answer (its text blocks), used as the result note.
    pub final_text: Option<String>,
    /// A tool that was still running when the turn ended (its side effects
    /// are uncertain: `recovery/unknown-outcome`).
    pub unfinished_tool: Option<String>,
}

/// Where a task's workspace comes from.
#[derive(Debug, Clone)]
pub struct WorkspaceRequest<'a> {
    pub org_id: &'a str,
    pub task: &'a Task,
    pub agent: &'a Agent,
    /// The project's (or org's) repository, if any.
    pub repo: Option<&'a Path>,
}

/// Size of a task branch's change, for the result card.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffStat {
    pub files_changed: u32,
    pub insertions: u32,
    pub deletions: u32,
}

impl DiffStat {
    /// The branch changed nothing: no file differs from where it started.
    pub fn is_empty(&self) -> bool {
        self.files_changed == 0 && self.insertions == 0 && self.deletions == 0
    }
}

/// A finished merge of a task branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeOutcome {
    pub branch: String,
    /// Commit created on the target branch.
    pub commit: String,
}

/// An isolated folder per task. For a git repo it's a worktree on its own
/// branch, so agents never edit the founder's checkout (plan/v2 D7).
pub trait Workspaces: Send + Sync + 'static {
    /// Create (or reuse) the task's folder.
    fn prepare(&self, req: &WorkspaceRequest<'_>) -> Result<PathBuf, String>;
    /// Commit whatever the agent changed as one snapshot on the task branch.
    /// `None` when nothing changed or the folder isn't a git worktree.
    fn snapshot(
        &self,
        workdir: &Path,
        message: &str,
        author: &str,
    ) -> Result<Option<String>, String>;
    /// Changes on the task branch compared with where it started.
    fn diff_stat(&self, workdir: &Path) -> Option<DiffStat>;
    /// Merge the task branch into the repo's current branch and remove the
    /// worktree. A conflict aborts the merge and leaves everything as it was.
    fn merge(&self, repo: &Path, workdir: &Path, message: &str) -> Result<MergeOutcome, String>;
    /// Throw the task's changes away (worktree and branch).
    fn discard(&self, repo: Option<&Path>, workdir: &Path) -> Result<(), String>;
    /// Folder for a repository's Kite state (Map file, worktrees). `None` = this
    /// backend keeps no state, so a scan has nowhere to write its Map file.
    fn repo_state_dir(&self, repo: &Path) -> Option<PathBuf> {
        let _ = repo;
        None
    }
    /// Local folders this backend made for checkouts, for Settings → Workspaces.
    fn workspace_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }
}
