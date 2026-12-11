//! # org-cli: the `kite` command line
//!
//! The `cli-operations/*` and `access/cli-auth` feature areas (`cli/src/index.ts`,
//! `cli/src/commands/client/*`), written for Kite. The CLI holds no business
//! logic: each command becomes one Board method (`org_core::cli::methods`)
//! answered by `org_engine::board_api`, either
//!
//! - over the running app's private socket (`org-api`, mode 0600) with a CLI
//!   token from `kite login` (device flow: the CLI makes the token and sends
//!   only its hash; the Board approves the code in Settings → CLI access), or
//! - in-process against a **throwaway instance** (`--instance DIR`, made with
//!   `kite instance new DIR`): a scratch company database for trying
//!   commands, with no agent runtime. Dev-only; it refuses Kite's data folder.
//!
//! - as an **MCP server for an outside assistant** (`kite assistant serve`,
//!   feature `assistant-connections/*`): Claude Desktop, Cursor and the like
//!   start it from their MCP config; it offers only the tools its token's
//!   scope allows, for its one company (`org_core::cli::assistant_tools`),
//!   and Kite checks every call again. Connect one in Settings → Assistant
//!   connections, or with `kite assistant login --org ID --scope read|write`.
//!
//! - as a **tool gateway's MCP server** (`kite gateway serve`, feature
//!   `gateways-profiles/*`): only the gateway's profile of app actions.
//!
//! Profiles (socket, company) live in `~/.config/kite/cli.json` (mode 0600,
//! or `$KITE_CLI_CONFIG`). The Board token from `kite login` is kept in the
//! macOS Keychain, not the file: agents run as the same OS user and could
//! read any file it can, while a Keychain item is released silently only to
//! the program that saved it (`KITE_CLI_KEYCHAIN=0` keeps it in the file,
//! for tests and other systems). Assistant and gateway tokens stay in the
//! file: they are launched headless by other apps, where a Keychain prompt
//! would hang, and are limited to one company or one gateway. Output is
//! short text lines, or the raw JSON with `--json`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use org_engine::ports::{ChatRequest, Executor};
use org_engine::{Engine, EngineConfig, NoSink};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Kite's bundle id, for the default app data folder.
const BUNDLE_ID: &str = "com.divyamverma.kite";

/// One saved connection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    /// The app's socket; `None` = the default for this Mac.
    pub socket: Option<String>,
    /// A token kept in this file (assistant and gateway profiles, or any
    /// profile when the Keychain is off). `None` when it's in the Keychain.
    pub token: Option<String>,
    /// The token is in the Keychain under this profile (see [`keychain`]).
    pub token_in_keychain: bool,
    /// The company commands act on by default.
    pub org: Option<String>,
}

/// The CLI's config file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub current: Option<String>,
    pub profiles: BTreeMap<String, Profile>,
}

/// Parsed command line: words, `--flag value` pairs, and switches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    pub words: Vec<String>,
    pub flags: BTreeMap<String, String>,
    pub json: bool,
}

/// Split argv (without the program name) into words, flags and `--json`.
pub fn parse_args(argv: &[String]) -> Args {
    let mut a = Args::default();
    let mut i = 0;
    while i < argv.len() {
        let w = &argv[i];
        if w == "--json" {
            a.json = true;
        } else if let Some(name) = w.strip_prefix("--") {
            if let Some((k, v)) = name.split_once('=') {
                a.flags.insert(k.into(), v.into());
            } else if i + 1 < argv.len() && !argv[i + 1].starts_with("--") {
                a.flags.insert(name.into(), argv[i + 1].clone());
                i += 1;
            } else {
                a.flags.insert(name.into(), "true".into());
            }
        } else {
            a.words.push(w.clone());
        }
        i += 1;
    }
    a
}

/// One call to make: a Board method and its params. `needs_org` adds `orgId`.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub method: &'static str,
    pub params: Value,
    pub needs_org: bool,
}

fn call(method: &'static str, params: Value, needs_org: bool) -> Result<Call, String> {
    Ok(Call {
        method,
        params,
        needs_org,
    })
}

/// Dollars from the command line to micro-dollars, without floats.
fn dollars(s: &str) -> Result<i64, String> {
    let (whole, frac) = s.trim().split_once('.').unwrap_or((s.trim(), ""));
    let whole: i64 = whole
        .parse()
        .map_err(|_| "A dollar amount looks like 40 or 12.50".to_string())?;
    let frac: String = frac.chars().take(2).collect();
    let frac = format!("{frac:0<2}");
    let cents: i64 = frac
        .parse()
        .map_err(|_| "A dollar amount looks like 40 or 12.50".to_string())?;
    if whole < 0 || cents < 0 {
        return Err("A dollar amount can't be negative".into());
    }
    Ok(whole * 1_000_000 + cents * 10_000)
}

fn word(a: &Args, i: usize, what: &str) -> Result<String, String> {
    a.words
        .get(i)
        .cloned()
        .ok_or_else(|| format!("Missing {what}. See kite help."))
}

/// Turn a domain command into its Board call (pure; `kite help` lists them).
pub fn plan(a: &Args) -> Result<Call, String> {
    let w: Vec<&str> = a.words.iter().map(String::as_str).collect();
    let f = |k: &str| a.flags.get(k).cloned();
    let limit = f("limit").and_then(|l| l.parse::<u32>().ok());
    match w.as_slice() {
        ["methods"] => call("cli.methods", json!({}), false),
        ["org", "list"] | ["orgs"] => call("org.list", json!({}), false),
        ["task", "list"] | ["tasks"] => {
            let statuses: Vec<String> = f("status")
                .map(|s| s.split(',').map(str::to_string).collect())
                .unwrap_or_default();
            call(
                "task.list",
                json!({ "statuses": statuses, "search": f("search"), "assigneeAgentId": f("assignee"), "projectId": f("project"), "sprintId": f("sprint"), "limit": limit.unwrap_or(50) }),
                true,
            )
        }
        ["task", "get", ..] => call(
            "task.get",
            json!({ "task": word(a, 2, "a task (e.g. KIT-12)")? }),
            false,
        ),
        ["task", "create", ..] => call(
            "task.create",
            json!({ "title": word(a, 2, "a title")?, "description": f("description"), "assignee": f("assignee"), "projectId": f("project"), "priority": f("priority") }),
            true,
        ),
        ["task", "comment", ..] => call(
            "task.comment",
            json!({ "task": word(a, 2, "a task")?, "body": word(a, 3, "the comment text")? }),
            false,
        ),
        ["task", "comments", ..] => call(
            "task.comments",
            json!({ "task": word(a, 2, "a task")? }),
            false,
        ),
        ["task", "status", ..] => call(
            "task.status",
            json!({ "task": word(a, 2, "a task")?, "status": word(a, 3, "a status (todo, in_progress, in_review, blocked, done, cancelled)")?, "version": f("version").and_then(|v| v.parse::<i64>().ok()) }),
            false,
        ),
        ["agent", "list"] | ["agents"] => call("agent.list", json!({}), true),
        ["agent", "pause", ..] => call(
            "agent.pause",
            json!({ "agentId": word(a, 2, "an agent id")?, "reason": f("reason") }),
            false,
        ),
        ["agent", "resume", ..] => call(
            "agent.resume",
            json!({ "agentId": word(a, 2, "an agent id")? }),
            false,
        ),
        ["project", "list"] | ["projects"] => call("project.list", json!({}), true),
        ["goal", "list"] | ["goals"] => call("goal.list", json!({}), true),
        ["sprint", "list"] | ["sprints"] => call("sprint.list", json!({}), true),
        ["sprint", "get", ..] => call(
            "sprint.get",
            json!({ "sprint": word(a, 2, "a sprint id or name")? }),
            true,
        ),
        ["sprint", "create", ..] => call(
            "sprint.create",
            json!({
                "name": word(a, 2, "a sprint name")?,
                "goal": f("goal"),
                "goalId": f("goal-id"),
                "startsOn": f("start").ok_or("Say when it starts with --start YYYY-MM-DD")?,
                "endsOn": f("end").ok_or("Say when it ends with --end YYYY-MM-DD")?,
                "spendCap": f("cap").map(|v| dollars(&v)).transpose()?,
            }),
            true,
        ),
        ["sprint", "update", ..] => call(
            "sprint.update",
            json!({
                "sprint": word(a, 2, "a sprint id or name")?,
                "name": f("name"),
                "goal": f("goal"),
                "startsOn": f("start"),
                "endsOn": f("end"),
                "spendCap": f("cap").map(|v| dollars(&v)).transpose()?,
            }),
            true,
        ),
        ["sprint", "start", ..] => call(
            "sprint.start",
            json!({ "sprint": word(a, 2, "a sprint id or name")? }),
            true,
        ),
        ["sprint", "complete", ..] => call(
            "sprint.complete",
            json!({ "sprint": word(a, 2, "a sprint id or name")?, "carryTo": f("carry-to") }),
            true,
        ),
        ["sprint", "cancel", ..] => call(
            "sprint.cancel",
            json!({ "sprint": word(a, 2, "a sprint id or name")? }),
            true,
        ),
        ["sprint", "add", ..] => call(
            "sprint.add",
            json!({ "sprint": word(a, 2, "a sprint id or name")?, "tasks": word(a, 3, "task ids or identifiers, comma-separated")? }),
            true,
        ),
        ["sprint", "remove", ..] => call(
            "sprint.remove",
            json!({ "tasks": word(a, 2, "task ids or identifiers, comma-separated")? }),
            true,
        ),
        ["sprint", "plan", ..] => call(
            "sprint.plan",
            json!({ "sprint": word(a, 2, "a sprint id or name")? }),
            true,
        ),
        ["approval", "list"] | ["approvals"] => call(
            "approval.list",
            json!({ "all": a.flags.contains_key("all") }),
            true,
        ),
        ["approval", "approve", ..] => call(
            "approval.decide",
            json!({ "approvalId": word(a, 2, "an approval id")?, "decision": "approve", "note": f("note") }),
            false,
        ),
        ["approval", "reject", ..] => call(
            "approval.decide",
            json!({ "approvalId": word(a, 2, "an approval id")?, "decision": "reject", "note": f("note") }),
            false,
        ),
        ["routine", "list"] | ["routines"] => call("routine.list", json!({}), true),
        ["routine", "run", ..] => call(
            "routine.run",
            json!({ "routineId": word(a, 2, "a routine id")? }),
            false,
        ),
        ["cost"] | ["costs"] => call("cost.summary", json!({}), true),
        ["activity"] => call(
            "activity.list",
            json!({ "limit": limit.unwrap_or(30), "actionPrefix": f("action") }),
            true,
        ),
        ["document", "list", ..] => call(
            "document.list",
            json!({ "task": word(a, 2, "a task")? }),
            false,
        ),
        ["document", "get", ..] => call(
            "document.get",
            json!({ "documentId": word(a, 2, "a document id")? }),
            false,
        ),
        ["diagram", "list", ..] => call(
            "diagram.list",
            json!({ "task": word(a, 2, "a task")? }),
            false,
        ),
        ["diagram", "get", ..] => call(
            "diagram.get",
            json!({ "documentId": word(a, 2, "a document id")? }),
            false,
        ),
        ["attachment", "list", ..] => call(
            "attachment.list",
            json!({ "task": word(a, 2, "a task")? }),
            false,
        ),
        ["skill", "list"] | ["skills"] => call("skill.list", json!({}), true),
        ["run", "list"] | ["runs"] => call(
            "run.list",
            json!({ "taskId": f("task"), "limit": limit.unwrap_or(20) }),
            true,
        ),
        ["run", "get", ..] => call(
            "run.get",
            json!({ "runId": word(a, 2, "a run id")? }),
            false,
        ),
        ["run", "start"] => call("run.start", json!({}), false),
        ["run", "stop", ..] => call("run.stop", json!({ "task": word(a, 2, "a task")? }), false),
        ["feedback", "report"] => call(
            "feedback.report",
            json!({ "filter": { "vote": f("vote") } }),
            true,
        ),
        ["feedback", "trace", ..] => call(
            "feedback.trace",
            json!({ "voteId": word(a, 2, "a vote id")? }),
            false,
        ),
        ["feedback", "export"] => {
            let out = f("out").ok_or("Say where with --out DIR")?;
            call(
                "feedback.export",
                json!({ "filter": { "vote": f("vote") }, "outDir": out, "stamp": chrono::Local::now().format("%Y%m%d-%H%M%S").to_string() }),
                true,
            )
        }
        [] => Err(HELP.into()),
        _ => Err(format!(
            "Unknown command: {}. See kite help.",
            a.words.join(" ")
        )),
    }
}

/// `kite help`.
pub const HELP: &str = "kite — the Kite command line

Sign in and context
  kite login [--profile NAME]           sign in (approve the code in Kite → Settings → CLI access)
  kite logout                           forget this profile's token
  kite context list | show | use NAME   profiles
  kite org list | use ID_OR_NAME        companies, and which one commands act on

Work
  kite task list [--status todo,blocked] [--assignee AGENT_ID] [--search TEXT] [--sprint ID] [--limit N]
  kite task get KIT-12 | comments KIT-12
  kite task create \"Title\" [--assignee NAME] [--description TEXT] [--priority high]
  kite task comment KIT-12 \"text\" | status KIT-12 done
  kite agent list | pause ID [--reason TEXT] | resume ID
  kite project list | goal list | routine list | routine run ID
  kite sprint list | get NAME | start NAME | complete NAME [--carry-to NAME] | cancel NAME
  kite sprint create NAME --start YYYY-MM-DD --end YYYY-MM-DD [--goal TEXT] [--cap USD]
  kite sprint update NAME [--name TEXT] [--goal TEXT] [--start DATE] [--end DATE] [--cap USD]
  kite sprint add NAME KIT-1,KIT-2 | remove KIT-1,KIT-2 | plan NAME
  kite approval list [--all] | approve ID [--note TEXT] | reject ID [--note TEXT]
  kite cost | activity [--limit N] [--action task.]

Outputs and runs
  kite document list KIT-12 | document get ID | diagram list KIT-12 | diagram get ID
  kite attachment list KIT-12 | skill list
  kite run list [--task TASK_ID] | run get ID | run start | run stop KIT-12
  kite feedback report [--vote down] | trace VOTE_ID | export --out DIR

Other
  kite methods                          every Board method and whether it writes
  kite assistant login --org ID [--scope read|write] [--client NAME] [--profile P]
                                        connect an outside assistant (approve in the app)
  kite assistant serve [--profile P]    the MCP server an assistant runs (Claude Desktop, Cursor…)
  kite gateway serve --profile P        the MCP server a tool-gateway client runs
  kite worktree make REPO NAME          a git checkout in Kite's state folder, branch kite/NAME
  kite worktree list REPO               the Kite worktrees for REPO
  kite worktree cleanup REPO NAME       remove that checkout and its kite/NAME branch
  kite instance new DIR                 a throwaway company database (dev only)
  --instance DIR                        run against that throwaway database
  --json                                print the raw JSON
  --org ID                              act on this company
";

fn columns(method: &str) -> &'static [&'static str] {
    match method {
        "org.list" => &["id", "taskPrefix", "name"],
        "task.list" => &["identifier", "status", "priority", "title"],
        "task.comments" => &["createdAt", "author", "body"],
        "agent.list" => &["id", "name", "role", "status"],
        "project.list" => &["id", "status", "name"],
        "goal.list" => &["id", "level", "status", "title"],
        "sprint.list" => &["name", "status", "startsOn", "endsOn", "total", "done", "open", "daysLeft", "spend"],
        "approval.list" => &["id", "kind", "status", "title"],
        "routine.list" => &["id", "status", "title"],
        "document.list" => &["id", "key", "format", "title"],
        "diagram.list" => &["id", "key", "revision", "nodes", "edges", "title"],
        "attachment.list" => &["id", "contentType", "name"],
        "skill.list" => &["name", "source", "description"],
        "run.list" => &["id", "status", "taskId", "cost"],
        "cli.methods" => &["name", "write", "summary"],
        _ => &[],
    }
}

fn cell(v: &Value) -> String {
    match v {
        Value::Null => "-".into(),
        Value::String(s) => s.replace('\n', " "),
        Value::Object(o) if o.contains_key("type") => format!(
            "{}{}",
            o["type"].as_str().unwrap_or(""),
            o.get("id")
                .and_then(|i| i.as_str())
                .map(|i| format!(":{i}"))
                .unwrap_or_default()
        ),
        other => other.to_string(),
    }
}

/// Text for a method's result: a table for known lists, `key: value` lines otherwise.
pub fn render(method: &str, v: &Value) -> String {
    let rows = v
        .as_array()
        .or_else(|| v.get("rows").and_then(Value::as_array))
        .or_else(|| v.get("entries").and_then(Value::as_array));
    let cols = columns(method);
    if let (Some(rows), false) = (rows, cols.is_empty()) {
        if rows.is_empty() {
            return "Nothing here.".into();
        }
        return rows
            .iter()
            .map(|r| {
                cols.iter()
                    .map(|c| cell(r.get(*c).unwrap_or(&Value::Null)))
                    .collect::<Vec<_>>()
                    .join("  ")
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    match v {
        Value::Object(o) => o
            .iter()
            .filter(|(_, x)| !x.is_object() && !x.is_array())
            .map(|(k, x)| format!("{k}: {}", cell(x)))
            .collect::<Vec<_>>()
            .join("\n"),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// Board tokens in the macOS Keychain, one item per config file and profile.
pub mod keychain {
    use std::path::Path;

    const SERVICE: &str = "com.divyamverma.kite.cli";

    /// Whether Board tokens go to the Keychain (macOS, unless `KITE_CLI_KEYCHAIN=0`).
    pub fn enabled() -> bool {
        cfg!(target_os = "macos") && std::env::var("KITE_CLI_KEYCHAIN").map_or(true, |v| v != "0")
    }

    fn entry(cfg_path: &Path, profile: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, &format!("{profile}@{}", cfg_path.display())).map_err(|e| e.to_string())
    }

    /// Save a profile's token.
    pub fn save(cfg_path: &Path, profile: &str, token: &str) -> Result<(), String> {
        entry(cfg_path, profile)?
            .set_password(token)
            .map_err(|e| format!("Couldn't save the token in the Keychain: {e}"))
    }

    /// A profile's token, if one is saved.
    pub fn load(cfg_path: &Path, profile: &str) -> Option<String> {
        entry(cfg_path, profile).ok()?.get_password().ok()
    }

    /// Forget a profile's token (nothing saved is fine).
    pub fn forget(cfg_path: &Path, profile: &str) {
        if let Ok(e) = entry(cfg_path, profile) {
            let _ = e.delete_credential();
        }
    }
}

/// A profile's token, from the Keychain or the file.
pub fn profile_token(cfg_path: &Path, name: &str, profile: &Profile) -> Option<String> {
    if profile.token_in_keychain {
        keychain::load(cfg_path, name)
    } else {
        profile.token.clone()
    }
}

/// Where the config lives.
pub fn config_path() -> PathBuf {
    if let Ok(p) = std::env::var("KITE_CLI_CONFIG") {
        return PathBuf::from(p);
    }
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
        .join(".config/kite/cli.json")
}

/// Read the config file (empty when missing or unreadable).
pub fn load_config(path: &Path) -> Config {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Write the config file, readable only by this user.
pub fn save_config(path: &Path, c: &Config) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, serde_json::to_string_pretty(c).unwrap_or_default())
        .map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// The app's data folder on this Mac.
fn app_data_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()));
    home.join("Library/Application Support").join(BUNDLE_ID)
}

/// The app's default socket on this Mac.
pub fn default_socket() -> PathBuf {
    org_api::socket_path(&app_data_dir())
}

/// Send one request line over the socket and read the answer.
fn socket_call(path: &Path, token: &str, method: &str, params: Value) -> Result<Value, String> {
    let mut s = std::os::unix::net::UnixStream::connect(path).map_err(|_| {
        format!(
            "Kite isn't running (no socket at {}). Open the app and try again.",
            path.display()
        )
    })?;
    let mut line = json!({ "token": token, "method": method, "params": params }).to_string();
    line.push('\n');
    s.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(&s)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
    let v: Value =
        serde_json::from_str(&reply).map_err(|e| format!("Bad answer from Kite: {e}"))?;
    if v["ok"].as_bool() == Some(true) {
        Ok(v["result"].clone())
    } else {
        Err(v["error"]["message"]
            .as_str()
            .unwrap_or("Kite refused that")
            .to_string())
    }
}

/// No agent runtime: a throwaway instance never runs agents.
struct NoRuntime;

#[async_trait]
impl Executor for NoRuntime {
    async fn open_chat(&self, _req: &ChatRequest) -> Result<String, String> {
        Err("A throwaway instance has no agent runtime".into())
    }
    async fn send(&self, _chat_id: &str, _prompt: &str) -> Result<(), String> {
        Err("A throwaway instance has no agent runtime".into())
    }
    async fn stop(&self, _chat_id: &str) {}
}

fn refuse_real_data(dir: &Path) -> Result<(), String> {
    let real = default_socket()
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    if real.is_some_and(|r| dir.starts_with(r.canonicalize().unwrap_or(r))) {
        return Err("A throwaway instance can't live in Kite's data folder".into());
    }
    Ok(())
}

/// Create a throwaway company database in an empty or new `dir`.
pub fn instance_new(dir: &Path) -> Result<String, String> {
    if dir.exists()
        && std::fs::read_dir(dir)
            .map(|mut d| d.next().is_some())
            .unwrap_or(true)
    {
        return Err(format!("{} isn't empty", dir.display()));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    refuse_real_data(dir)?;
    let store = org_store::OrgStore::open(&dir.join("org.sqlite3")).map_err(|e| e.to_string())?;
    let org = store
        .create_org(
            &org_core::Actor::Board("board".into()),
            org_store::orgs::NewOrg {
                name: "Scratch".into(),
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "Made a throwaway instance in {} with company {} ({}). Use --instance {} with any command.",
        dir.display(),
        org.name,
        org.id,
        dir.display()
    ))
}

/// A safe worktree name: no path separators, no `..`, not empty.
fn check_worktree_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.contains("..")
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    {
        return Err("A worktree name uses letters, digits, `-`, `_` or `.` only".into());
    }
    Ok(())
}

/// The git root of `repo`, or a clear error.
fn git_root(repo: &Path) -> Result<PathBuf, String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    if !out.status.success() {
        return Err(format!("{} isn't a git repository", repo.display()));
    }
    let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if root.is_empty() {
        return Err(format!("{} isn't a git repository", repo.display()));
    }
    Ok(PathBuf::from(root))
}

/// Where Kite keeps a repository's worktrees (its state folder, outside the checkout).
fn worktrees_dir(org_dir: &Path, root: &Path) -> PathBuf {
    let repos = org_engine::repo_state::repos_root(org_dir);
    org_engine::repo_state::state_dir(&repos, root).join("worktrees")
}

/// `kite worktree make REPO NAME`: a checkout in Kite's state folder (outside the
/// repo) on branch `kite/<name>`, for trying a change without touching the main
/// checkout.
pub fn worktree_make(repo: &Path, name: &str) -> Result<String, String> {
    worktree_make_in(&app_data_dir().join("org"), repo, name)
}

fn worktree_make_in(org_dir: &Path, repo: &Path, name: &str) -> Result<String, String> {
    check_worktree_name(name)?;
    let root = git_root(repo)?;
    let dir = worktrees_dir(org_dir, &root).join(name);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    std::fs::create_dir_all(dir.parent().unwrap_or(&root)).map_err(|e| e.to_string())?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["worktree", "add"])
        .arg(&dir)
        .args(["-b", &format!("kite/{name}")])
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git worktree add failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(format!(
        "Made worktree {} on branch kite/{name}",
        dir.display()
    ))
}

/// `kite worktree list REPO`: the Kite worktrees for a repo.
pub fn worktree_list(repo: &Path) -> Result<String, String> {
    worktree_list_in(&app_data_dir().join("org"), repo)
}

fn worktree_list_in(org_dir: &Path, repo: &Path) -> Result<String, String> {
    let root = git_root(repo)?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git worktree list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    // git reports resolved paths (/var → /private/var on macOS).
    let marker = std::fs::canonicalize(worktrees_dir(org_dir, &root))
        .unwrap_or_else(|_| worktrees_dir(org_dir, &root));
    let mut rows = Vec::new();
    let mut path = String::new();
    let mut branch = String::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = p.to_string();
            branch.clear();
        } else if let Some(b) = line.strip_prefix("branch ") {
            branch = b.trim_start_matches("refs/heads/").to_string();
        } else if line.is_empty() {
            if Path::new(&path).starts_with(&marker) {
                rows.push(format!(
                    "{path}  {}",
                    if branch.is_empty() {
                        "(detached)"
                    } else {
                        &branch
                    }
                ));
            }
            path.clear();
            branch.clear();
        }
    }
    if !path.is_empty() && Path::new(&path).starts_with(&marker) {
        rows.push(format!(
            "{path}  {}",
            if branch.is_empty() {
                "(detached)"
            } else {
                &branch
            }
        ));
    }
    Ok(if rows.is_empty() {
        "No Kite worktrees.".into()
    } else {
        rows.join("\n")
    })
}

/// `kite worktree cleanup REPO NAME`: remove the checkout and its `kite/<name>` branch.
pub fn worktree_cleanup(repo: &Path, name: &str) -> Result<String, String> {
    worktree_cleanup_in(&app_data_dir().join("org"), repo, name)
}

fn worktree_cleanup_in(org_dir: &Path, repo: &Path, name: &str) -> Result<String, String> {
    check_worktree_name(name)?;
    let root = git_root(repo)?;
    let dir = worktrees_dir(org_dir, &root).join(name);
    if !dir.exists() {
        return Err(format!("No worktree named {name}"));
    }
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["worktree", "remove", "--force"])
        .arg(&dir)
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git worktree remove failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    // The branch is Kite's own; a failure here is not a cleanup failure.
    let _ = std::process::Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["branch", "-D", &format!("kite/{name}")])
        .output();
    Ok(format!("Removed worktree {name}"))
}

fn instance_engine(dir: &Path) -> Result<Arc<Engine>, String> {
    refuse_real_data(dir)?;
    let path = dir.join("org.sqlite3");
    if !path.is_file() {
        return Err(format!(
            "No throwaway instance in {} (make one with kite instance new DIR)",
            dir.display()
        ));
    }
    let store = Arc::new(org_store::OrgStore::open(&path).map_err(|e| e.to_string())?);
    let ws = Arc::new(org_engine::git::GitWorkspaces {
        scratch_root: dir.join("workspaces"),
    });
    Ok(Engine::new(
        store,
        Arc::new(NoRuntime),
        ws,
        Arc::new(NoSink),
        EngineConfig {
            assets_dir: Some(dir.join("assets")),
            skills_dir: Some(dir.join("skills")),
            ..Default::default()
        },
    ))
}

/// How commands reach Kite.
enum Backend {
    Socket { path: PathBuf, token: String },
    Instance(Arc<Engine>, tokio::runtime::Runtime),
}

impl Backend {
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        match self {
            Backend::Socket { path, token } => socket_call(path, token, method, params),
            Backend::Instance(engine, rt) => {
                if method.starts_with("cli.") && method != "cli.methods" {
                    return Err("A throwaway instance needs no sign-in".into());
                }
                if method == "cli.methods" {
                    return serde_json::to_value(org_core::cli::methods())
                        .map_err(|e| e.to_string());
                }
                rt.block_on(engine.board_method(method, params))
                    .map_err(|e| e.to_string())
            }
        }
    }
}

fn host_name() -> String {
    std::process::Command::new("scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this Mac".into())
}

fn login(
    path: &Path,
    cfg_path: &Path,
    cfg: &mut Config,
    profile: &str,
    ask: Value,
) -> Result<String, String> {
    let mut bytes = [0u8; 32];
    bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    let token = org_core::cli::token_from(&bytes);
    let mut params = json!({ "clientName": format!("kite on {}", host_name()), "tokenHash": org_engine::board_api::hash_token(&token) });
    if let (Value::Object(p), Value::Object(extra)) = (&mut params, ask) {
        p.extend(extra);
    }
    let org = params
        .get("orgId")
        .and_then(Value::as_str)
        .map(str::to_string);
    // A Board login's token goes to the Keychain; assistants keep theirs in the file.
    let board_login = params.get("kind").and_then(Value::as_str).is_none_or(|k| k == "cli");
    let start = socket_call(path, "", "cli.login", params)?;
    let code = start["userCode"].as_str().unwrap_or("?");
    let device = start["deviceCode"].as_str().unwrap_or("").to_string();
    eprintln!("In Kite, open Settings → CLI access and approve this code:\n\n    {code}\n\nWaiting (up to 10 minutes)…");
    for _ in 0..300 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        match socket_call(path, "", "cli.poll", json!({ "deviceCode": device }))?.as_str() {
            Some("approved") => {
                let p = cfg.profiles.entry(profile.to_string()).or_default();
                if board_login && keychain::enabled() {
                    keychain::save(cfg_path, profile, &token)?;
                    p.token = None;
                    p.token_in_keychain = true;
                } else {
                    p.token = Some(token);
                    p.token_in_keychain = false;
                }
                if org.is_some() {
                    p.org = org;
                }
                cfg.current.get_or_insert_with(|| profile.to_string());
                save_config(cfg_path, cfg)?;
                return Ok(format!(
                    "Signed in (profile {profile}). Revoke any time in Settings → CLI access."
                ));
            }
            Some("denied") => return Err("The login was denied in Kite".into()),
            Some("expired") => return Err("The code expired. Run kite login again.".into()),
            _ => {}
        }
    }
    Err("Timed out waiting for approval".into())
}

/// Run the CLI with argv (without the program name). Returns the exit code.
pub fn run(argv: Vec<String>) -> i32 {
    match run_inner(&parse_args(&argv)) {
        Ok(text) => {
            if !text.is_empty() {
                println!("{text}");
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn run_inner(a: &Args) -> Result<String, String> {
    let cfg_path = config_path();
    let mut cfg = load_config(&cfg_path);
    let profile_name = a
        .flags
        .get("profile")
        .cloned()
        .or_else(|| cfg.current.clone())
        .unwrap_or_else(|| "default".into());
    let profile = cfg.profiles.get(&profile_name).cloned().unwrap_or_default();
    let token = profile_token(&cfg_path, &profile_name, &profile);
    let socket = a
        .flags
        .get("socket")
        .cloned()
        .or(profile.socket.clone())
        .map(PathBuf::from)
        .unwrap_or_else(default_socket);
    let w: Vec<&str> = a.words.iter().map(String::as_str).collect();

    match w.as_slice() {
        ["help"] | [] => return Ok(HELP.into()),
        ["instance", "new", dir] => return instance_new(Path::new(dir)),
        ["worktree", "make", repo, name] => return worktree_make(Path::new(repo), name),
        ["worktree", "list", repo] => return worktree_list(Path::new(repo)),
        ["worktree", "cleanup", repo, name] => return worktree_cleanup(Path::new(repo), name),
        ["login"] => return login(&socket, &cfg_path, &mut cfg, &profile_name, json!({})),
        ["assistant", "login"] => {
            let org = a
                .flags
                .get("org")
                .ok_or("Say which company with --org ID")?;
            let scope = a.flags.get("scope").map(String::as_str).unwrap_or("read");
            let client = a
                .flags
                .get("client")
                .cloned()
                .unwrap_or_else(|| "an assistant".into());
            let profile = a
                .flags
                .get("profile")
                .cloned()
                .unwrap_or_else(|| "assistant".into());
            return login(
                &socket,
                &cfg_path,
                &mut cfg,
                &profile,
                json!({ "clientName": client, "kind": "assistant", "orgId": org, "scope": scope }),
            );
        }
        ["gateway", "serve"] => {
            gateway::serve(&socket, token.as_deref().unwrap_or(""));
            return Ok(String::new());
        }
        ["assistant", "serve"] => {
            assistant::serve(&socket, token.as_deref().unwrap_or(""));
            return Ok(String::new());
        }
        ["logout"] => {
            if let Some(p) = cfg.profiles.get_mut(&profile_name) {
                if p.token_in_keychain {
                    keychain::forget(&cfg_path, &profile_name);
                }
                p.token = None;
                p.token_in_keychain = false;
            }
            save_config(&cfg_path, &cfg)?;
            return Ok(format!("Signed out of profile {profile_name} here. Revoke the token in Settings → CLI access to end it everywhere."));
        }
        ["context", "list"] => {
            return Ok(cfg
                .profiles
                .keys()
                .map(|k| {
                    format!(
                        "{}{k}",
                        if Some(k) == cfg.current.as_ref() {
                            "* "
                        } else {
                            "  "
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        ["context", "show"] => {
            return Ok(format!(
                "profile: {profile_name}\nsocket: {}\nsigned in: {}\ncompany: {}",
                socket.display(),
                token.is_some(),
                profile.org.as_deref().unwrap_or("-")
            ))
        }
        ["context", "use", name] => {
            cfg.profiles.entry(name.to_string()).or_default();
            cfg.current = Some(name.to_string());
            save_config(&cfg_path, &cfg)?;
            return Ok(format!("Using profile {name}"));
        }
        _ => {}
    }

    // A Board token saved in the file by an older version moves to the Keychain.
    if let (Some(t), false, true, None) = (&token, profile.token_in_keychain, keychain::enabled(), a.flags.get("instance")) {
        let kind = socket_call(&socket, t, "cli.whoami", json!({})).ok().and_then(|w| w["kind"].as_str().map(str::to_string));
        if kind.as_deref() == Some("cli") && keychain::save(&cfg_path, &profile_name, t).is_ok() {
            if let Some(p) = cfg.profiles.get_mut(&profile_name) {
                p.token = None;
                p.token_in_keychain = true;
            }
            save_config(&cfg_path, &cfg)?;
        }
    }

    let backend = match a.flags.get("instance") {
        Some(dir) => Backend::Instance(
            instance_engine(Path::new(dir))?,
            tokio::runtime::Runtime::new().map_err(|e| e.to_string())?,
        ),
        None => Backend::Socket {
            path: socket,
            token: token.clone().unwrap_or_default(),
        },
    };

    if let ["org", "use", which] = w.as_slice() {
        let orgs = backend.call("org.list", json!({}))?;
        let hit = orgs
            .as_array()
            .into_iter()
            .flatten()
            .find(|o| {
                o["id"] == *which
                    || o["name"]
                        .as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(which))
            })
            .ok_or("No company by that id or name")?;
        cfg.profiles.entry(profile_name.clone()).or_default().org =
            hit["id"].as_str().map(str::to_string);
        save_config(&cfg_path, &cfg)?;
        return Ok(format!(
            "Commands now act on {}",
            hit["name"].as_str().unwrap_or("")
        ));
    }

    let mut c = plan(a)?;
    if c.needs_org {
        let org = match a.flags.get("org").cloned().or(profile.org.clone()) {
            Some(o) => o,
            None => {
                let orgs = backend.call("org.list", json!({}))?;
                match orgs.as_array().map(Vec::as_slice) {
                    Some([only]) => only["id"].as_str().unwrap_or("").to_string(),
                    _ => return Err("Pick a company: kite org use ID_OR_NAME (or --org ID)".into()),
                }
            }
        };
        if let Value::Object(m) = &mut c.params {
            m.insert("orgId".into(), json!(org));
        }
    }
    let result = backend.call(c.method, c.params)?;
    Ok(if a.json {
        serde_json::to_string_pretty(&result).unwrap_or_default()
    } else {
        render(c.method, &result)
    })
}

/// The MCP server an outside assistant starts (`kite assistant serve`).
pub mod assistant {
    use std::io::{BufRead, Write};
    use std::path::Path;

    use org_core::cli::{assistant_method, assistant_tools, Scope};
    use serde_json::{json, Value};

    const PROTOCOL: &str = "2025-06-18";

    /// Answer one JSON-RPC message (`None` for notifications). `call` reaches Kite.
    pub fn respond(
        msg: &Value,
        call: &dyn Fn(&str, Value) -> Result<Value, String>,
    ) -> Option<Value> {
        let id = msg.get("id")?.clone();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        // Asked each time, so a revoked or narrowed token takes effect at once.
        let whoami = || call("cli.whoami", json!({}));
        let scope_of = |w: &Value| {
            if w["scope"] == "write" {
                Scope::Write
            } else {
                Scope::Read
            }
        };
        let result: Result<Value, (i64, String)> = match method {
            "initialize" => {
                let who = whoami().ok();
                let company = who.as_ref().and_then(|w| w["orgName"].as_str().map(str::to_string)).unwrap_or_else(|| "your company".into());
                Ok(json!({
                    "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL),
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "kite", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": format!("Kite runs {company} with AI agents. These tools read and, if allowed, change its tasks, agents, approvals and routines. Kite must be open on this Mac."),
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => whoami().map_err(|e| (-32603, e)).map(|w| {
                let tools: Vec<Value> = assistant_tools(scope_of(&w)).into_iter().map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.input_schema })).collect();
                json!({ "tools": tools })
            }),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let outcome = whoami().and_then(|w| assistant_method(name, scope_of(&w)).map_err(|e| e.to_string())).and_then(|m| call(m, args));
                Ok(match outcome {
                    Ok(v) => json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }], "isError": false }),
                    Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
                })
            }
            other => Err((-32601, format!("Method not found: {other}"))),
        };
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, message)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            }
        })
    }

    /// Serve MCP on stdin/stdout until stdin closes, forwarding to Kite's socket with `token`.
    pub fn serve(socket: &Path, token: &str) {
        let call = |m: &str, p: Value| super::socket_call(socket, token, m, p);
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout().lock();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(msg) => respond(&msg, &call),
                Err(_) => Some(
                    json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }),
                ),
            };
            if let Some(r) = reply {
                if writeln!(stdout, "{r}")
                    .and_then(|_| stdout.flush())
                    .is_err()
                {
                    break;
                }
            }
        }
    }
}

/// The MCP server a tool-gateway client starts (`kite gateway serve`): its
/// gateway's tools only, listed and called through Kite (`gateway.tools`,
/// `gateway.call`), which checks the gateway is on and the token live.
pub mod gateway {
    use std::io::{BufRead, Write};
    use std::path::Path;

    use serde_json::{json, Value};

    /// Answer one JSON-RPC message (`None` for notifications). `call` reaches Kite.
    pub fn respond(
        msg: &Value,
        call: &dyn Fn(&str, Value) -> Result<Value, String>,
    ) -> Option<Value> {
        let id = msg.get("id")?.clone();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result: Result<Value, (i64, String)> = match method {
            "initialize" => Ok(json!({
                "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "kite-gateway", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "App actions a Kite company has chosen to share. Kite must be open on this Mac.",
            })),
            "ping" => Ok(json!({})),
            "tools/list" => call("gateway.tools", json!({}))
                .map(|t| json!({ "tools": t }))
                .map_err(|e| (-32603, e)),
            "tools/call" => {
                let tool = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                Ok(
                    match call("gateway.call", json!({ "tool": tool, "arguments": args })) {
                        Ok(v) => {
                            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }], "isError": false })
                        }
                        Err(e) => {
                            json!({ "content": [{ "type": "text", "text": e }], "isError": true })
                        }
                    },
                )
            }
            other => Err((-32601, format!("Method not found: {other}"))),
        };
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, message)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            }
        })
    }

    /// Serve MCP on stdin/stdout until stdin closes.
    pub fn serve(socket: &Path, token: &str) {
        let call = |m: &str, p: Value| super::socket_call(socket, token, m, p);
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout().lock();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(msg) => respond(&msg, &call),
                Err(_) => Some(
                    json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }),
                ),
            };
            if let Some(r) = reply {
                if writeln!(stdout, "{r}")
                    .and_then(|_| stdout.flush())
                    .is_err()
                {
                    break;
                }
            }
        }
    }
}

/// Save a gateway client's token in `profile` and return the MCP config to paste
/// (runs `kite gateway serve`; no token inside).
pub fn save_gateway_profile(
    profile: &str,
    token: &str,
    org_id: &str,
    exe: &Path,
) -> Result<Value, String> {
    let path = config_path();
    let mut cfg = load_config(&path);
    let p = cfg.profiles.entry(profile.to_string()).or_default();
    p.token = Some(token.to_string());
    p.token_in_keychain = false;
    p.org = Some(org_id.to_string());
    save_config(&path, &cfg)?;
    Ok(
        json!({ "mcpServers": { "kite-gateway": { "command": exe.display().to_string(), "args": ["--kite", "gateway", "serve", "--profile", profile] } } }),
    )
}

/// Save an assistant connection's token in profile `profile` (the app calls this
/// after the Board connects one) and return the MCP config snippet to paste.
/// `exe` is the program the assistant starts (Kite itself, with `--kite`).
pub fn save_assistant_profile(
    profile: &str,
    token: &str,
    org_id: &str,
    exe: &Path,
) -> Result<Value, String> {
    let path = config_path();
    let mut cfg = load_config(&path);
    let p = cfg.profiles.entry(profile.to_string()).or_default();
    p.token = Some(token.to_string());
    p.token_in_keychain = false;
    p.org = Some(org_id.to_string());
    save_config(&path, &cfg)?;
    Ok(
        json!({ "mcpServers": { "kite": { "command": exe.display().to_string(), "args": ["--kite", "assistant", "serve", "--profile", profile] } } }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Args {
        parse_args(&s.split_whitespace().map(str::to_string).collect::<Vec<_>>())
    }

    #[test]
    fn arguments_split_into_words_flags_and_json() {
        let a = args("task list --status todo,blocked --json --limit=5 --all");
        assert_eq!(a.words, ["task", "list"]);
        assert_eq!(
            (
                a.flags["status"].as_str(),
                a.flags["limit"].as_str(),
                a.flags["all"].as_str(),
                a.json
            ),
            ("todo,blocked", "5", "true", true)
        );
    }

    #[test]
    fn worktrees_are_made_listed_and_removed() {
        let dir = std::env::temp_dir().join(format!("kite-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let org = dir.join("org-data");
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@kite.local"]);
        git(&["config", "user.name", "Kite Test"]);
        std::fs::write(dir.join("README"), "test\n").unwrap();
        git(&["add", "README"]);
        git(&["commit", "-qm", "init"]);

        worktree_make_in(&org, &dir, "feature").unwrap();
        let list = worktree_list_in(&org, &dir).unwrap();
        assert!(
            list.contains("feature") && list.contains("kite/feature"),
            "{list}"
        );
        worktree_cleanup_in(&org, &dir, "feature").unwrap();
        assert_eq!(worktree_list_in(&org, &dir).unwrap(), "No Kite worktrees.");
        assert!(worktree_make_in(&org, &dir, "../escape").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commands_plan_to_registered_methods() {
        let c = plan(&args("task list --status todo,blocked --limit 5")).unwrap();
        assert_eq!((c.method, c.needs_org), ("task.list", true));
        assert_eq!(c.params["statuses"], json!(["todo", "blocked"]));
        let c = plan(&args(
            "sprint create Sprint1 --start 2026-12-01 --end 2026-12-14 --cap 12.50",
        ))
        .unwrap();
        assert_eq!(
            (c.method, c.params["startsOn"].as_str(), c.params["spendCap"].as_i64()),
            ("sprint.create", Some("2026-12-01"), Some(12_500_000))
        );
        let c = plan(&args("sprint add Sprint1 KIT-1,KIT-2")).unwrap();
        assert_eq!(
            (c.method, c.params["sprint"].as_str(), c.params["tasks"].as_str()),
            ("sprint.add", Some("Sprint1"), Some("KIT-1,KIT-2"))
        );
        assert_eq!(dollars("40").unwrap(), 40_000_000);
        assert!(dollars("nope").is_err());
        assert_eq!(
            plan(&args("approval reject A1 --note no")).unwrap().params["decision"],
            "reject"
        );
        let dl = plan(&args("diagram list K-1")).unwrap();
        assert_eq!((dl.method, dl.needs_org), ("diagram.list", false));
        assert_eq!(dl.params["task"], "K-1");
        let dg = plan(&args("diagram get D1")).unwrap();
        assert_eq!((dg.method, dg.needs_org), ("diagram.get", false));
        assert_eq!(dg.params["documentId"], "D1");
        assert!(plan(&args("diagram get")).unwrap_err().contains("Missing"));
        assert!(plan(&args("task get")).unwrap_err().contains("Missing"));
        assert!(plan(&args("frobnicate"))
            .unwrap_err()
            .contains("Unknown command"));
        // Every planned method is one the engine registers.
        for cmd in [
            "org list",
            "task list",
            "task get K-1",
            "task create T",
            "task comment K-1 hi",
            "task comments K-1",
            "task status K-1 done",
            "agent list",
            "agent pause A",
            "agent resume A",
            "project list",
            "goal list",
            "approval list",
            "approval approve X",
            "routine list",
            "routine run R",
            "cost",
            "activity",
            "document list K-1",
            "document get D",
            "diagram list K-1",
            "diagram get D",
            "attachment list K-1",
            "skill list",
            "run list",
            "run get R",
            "run start",
            "run stop K-1",
            "feedback report",
            "feedback trace V",
            "methods",
        ] {
            let m = plan(&args(cmd)).unwrap().method;
            assert!(
                m == "cli.methods" || org_core::cli::method(m).is_ok(),
                "{cmd} → {m}"
            );
        }
    }

    #[test]
    fn the_assistant_server_offers_only_its_scope() {
        use serde_json::json;
        let calls = std::cell::RefCell::new(Vec::new());
        let kite = |m: &str, p: Value| -> Result<Value, String> {
            calls.borrow_mut().push((m.to_string(), p));
            match m {
                "cli.whoami" => Ok(json!({ "scope": "read", "orgName": "Acme" })),
                "task.list" => Ok(json!([{ "title": "Ship" }])),
                _ => Err("refused".into()),
            }
        };
        let init = assistant::respond(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            &kite,
        )
        .unwrap();
        assert!(init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Acme"));
        let list = assistant::respond(
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            &kite,
        )
        .unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"task_list") && !names.contains(&"task_create"));
        let ok = assistant::respond(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "task_list", "arguments": {} } }), &kite).unwrap();
        assert_eq!(ok["result"]["isError"], false);
        let refused = assistant::respond(&json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "task_create", "arguments": { "title": "x" } } }), &kite).unwrap();
        assert_eq!(refused["result"]["isError"], true);
        assert!(
            !calls.borrow().iter().any(|(m, _)| m == "task.create"),
            "never forwarded"
        );
        assert!(assistant::respond(
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            &kite
        )
        .is_none());
    }

    #[test]
    fn the_gateway_server_forwards_listing_and_calls() {
        let kite = |m: &str, p: Value| -> Result<Value, String> {
            match m {
                "gateway.tools" => Ok(json!([{ "name": "slack_send_message" }])),
                "gateway.call" if p["tool"] == "slack_send_message" => Ok(json!({ "ok": true })),
                _ => Err("isn't in this gateway's profile".into()),
            }
        };
        let list = gateway::respond(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &kite,
        )
        .unwrap();
        assert_eq!(list["result"]["tools"][0]["name"], "slack_send_message");
        let bad = gateway::respond(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "rm_rf" } }), &kite).unwrap();
        assert_eq!(bad["result"]["isError"], true);
    }

    #[test]
    fn results_render_as_lines() {
        let tasks = json!([{ "identifier": "KIT-1", "status": "todo", "priority": "high", "title": "Ship\nit" }]);
        assert_eq!(render("task.list", &tasks), "KIT-1  todo  high  Ship it");
        assert_eq!(render("task.list", &json!([])), "Nothing here.");
        assert_eq!(
            render("task.get", &json!({ "identifier": "KIT-1", "nested": {} })),
            "identifier: KIT-1"
        );
        assert_eq!(
            render(
                "diagram.list",
                &json!([{ "id": "D1", "key": "architecture", "revision": 2, "nodes": 3, "edges": 1, "title": "Checkout" }])
            ),
            "D1  architecture  2  3  1  Checkout"
        );
        assert_eq!(
            render("diagram.get", &json!({ "key": "architecture", "revision": 1, "nodes": 2, "edges": 1, "outline": "Web app → Orders API (calls)", "editedByBoard": false })),
            "edges: 1\neditedByBoard: false\nkey: architecture\nnodes: 2\noutline: Web app → Orders API (calls)\nrevision: 1"
        );
    }
}
