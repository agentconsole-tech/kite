//! Execution environments (`execution-environments/configuration`,
//! `capabilities`, `probe`, `assignment`; `server/src/services/environments*`).
//! Pure: what an environment is, the checks on its fields, what each kind can
//! do, which environment a run resolves to, and how a probe's output reads.
//!
//! Kite runs agents on this Mac (`local`, the default) or on an `ssh` target
//! (saved, probed for reachability, OS, git, the agent CLI and Python 3, and
//! assigned). A remote run ([`RemotePlan`](crate::environments::RemotePlan)):
//! the task's worktree is copied to `<remote_dir>/<company>/<task>` with rsync
//! (no `.git`), a private `.kite/` folder there holds the run's MCP config,
//! the tool bridge ([`BRIDGE_PY`](crate::environments::BRIDGE_PY)) and its
//! secrets (`env`, 0600, never on a command line), Kite's socket is forwarded
//! with `ssh -R`, the CLI runs there, and afterwards the changes are copied
//! back into the local worktree (which stays the source of truth) and
//! `.kite/` is removed. The remote's own agent CLI login is used.

use serde::{Deserialize, Serialize};

use crate::{OrgError, Result};

/// Where runs happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvKind {
    Local,
    Ssh,
    /// A prepared OCI image. Probed here; agent runs inside it are not built yet.
    Sandbox,
}

impl EnvKind {
    /// As stored.
    pub fn as_str(self) -> &'static str {
        match self {
            EnvKind::Local => "local",
            EnvKind::Ssh => "ssh",
            EnvKind::Sandbox => "sandbox",
        }
    }

    /// From storage.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "local" => Some(EnvKind::Local),
            "ssh" => Some(EnvKind::Ssh),
            "sandbox" => Some(EnvKind::Sandbox),
            _ => None,
        }
    }
}

/// An environment's connection details (`ssh` only; `local` has none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SshTarget {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// Folder on the target where work would happen.
    pub remote_dir: Option<String>,
    /// Sandbox only: the OCI image, ideally pinned with `@sha256:`.
    #[serde(default)]
    pub image: Option<String>,
}

/// Refuse a target that could be read as an ssh option or has no host.
pub fn check_target(t: &SshTarget) -> Result<SshTarget> {
    let ok_word = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-_:[]".contains(c))
    };
    let host = t.host.trim().to_string();
    if !ok_word(&host) {
        return Err(OrgError::invalid(
            "Give a host name or address (letters, digits, dots, dashes)",
        ));
    }
    let user = t
        .user
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string);
    if user.as_deref().is_some_and(|u| !ok_word(u)) {
        return Err(OrgError::invalid("That user name isn't valid"));
    }
    if t.port == Some(0) {
        return Err(OrgError::invalid("A port is 1 to 65535"));
    }
    let remote_dir = t
        .remote_dir
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string);
    if remote_dir
        .as_deref()
        .is_some_and(|d| !d.starts_with('/') && !d.starts_with('~'))
    {
        return Err(OrgError::invalid(
            "The remote folder must be absolute (/srv/work or ~/work)",
        ));
    }
    Ok(SshTarget {
        host,
        user,
        port: t.port,
        remote_dir,
        image: t.image.clone(),
    })
}

/// A sandbox image reference. Mutable tags are allowed but a digest is
/// recorded when present; whitespace, shell metacharacters and leading `-`
/// are refused.
pub fn check_image(image: &str) -> Result<String> {
    let image = image.trim();
    let ok = !image.is_empty()
        && !image.starts_with('-')
        && image
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "./:_@-".contains(c))
        && image.matches('@').count() <= 1;
    if !ok {
        return Err(OrgError::invalid(
            "An image is a reference like ghcr.io/org/image@sha256:…",
        ));
    }
    Ok(image.to_string())
}

/// Validate a target for its kind: SSH needs a host; sandbox needs an image.
pub fn check_environment_target(kind: EnvKind, t: &SshTarget) -> Result<SshTarget> {
    match kind {
        EnvKind::Sandbox => {
            let image = check_image(t.image.as_deref().unwrap_or_default())?;
            Ok(SshTarget {
                image: Some(image),
                ..Default::default()
            })
        }
        _ => check_target(t),
    }
}

/// The arguments for `ssh` that run `remote_command` on the target, without a
/// prompt (BatchMode) and with a short connect timeout.
pub fn ssh_args(t: &SshTarget, remote_command: &str) -> Vec<String> {
    let mut a = vec![
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=8".into(),
    ];
    if let Some(p) = t.port {
        a.push("-p".into());
        a.push(p.to_string());
    }
    a.push(match &t.user {
        Some(u) => format!("{u}@{}", t.host),
        None => t.host.clone(),
    });
    a.push(remote_command.into());
    a
}

/// What the probe runs (on the target, or here for `local`).
pub const PROBE_SCRIPT: &str = "echo os=$(uname -s); echo arch=$(uname -m); echo git=$(git --version 2>/dev/null); echo claude=$(claude --version 2>/dev/null); echo codex=$(codex --version 2>/dev/null); echo opencode=$(opencode --version 2>/dev/null); echo python=$(python3 --version 2>/dev/null); echo rsync=$(rsync --version 2>/dev/null | head -n1)";

/// How often a remote run's watchdog checks that its SSH session is still there.
pub const WATCHDOG_SECS: u32 = 5;

/// Where remote runs go when the target names no folder.
pub const DEFAULT_REMOTE_DIR: &str = "~/kite-runs";

/// POSIX single quoting.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Everything a remote run needs, planned from the target and the task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePlan {
    /// `user@host` (or `host`).
    pub destination: String,
    /// `ssh` options before the destination (batch mode, timeout, port).
    pub ssh_options: Vec<String>,
    /// The work folder as rsync names it (`kite-runs/org/K-1` under the home folder, or absolute).
    pub rsync_dir: String,
    /// The work folder as a shell reads it (`"$HOME"/'kite-runs/org/K-1'` or `'/srv/org/K-1'`).
    pub shell_dir: String,
    /// The forwarded socket on the remote.
    pub remote_socket: String,
}

/// Plan a remote run of `task_identifier` in `org_id` for `run_id` on `t`.
pub fn remote_plan(t: &SshTarget, org_id: &str, task_identifier: &str, run_id: &str) -> RemotePlan {
    let base = t
        .remote_dir
        .clone()
        .unwrap_or_else(|| DEFAULT_REMOTE_DIR.into());
    let safe = |s: &str| {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c))
            .collect::<String>()
    };
    let tail = format!("{}/{}", safe(org_id), safe(task_identifier));
    let (rsync_dir, shell_dir) = match base
        .strip_prefix("~/")
        .or_else(|| (base == "~").then_some(""))
    {
        Some(rest) => {
            let rel = format!(
                "{}{tail}",
                if rest.is_empty() {
                    String::new()
                } else {
                    format!("{}/", rest.trim_end_matches('/'))
                }
            );
            (rel.clone(), format!("\"$HOME\"/{}", shell_quote(&rel)))
        }
        None => {
            let abs = format!("{}/{tail}", base.trim_end_matches('/'));
            (abs.clone(), shell_quote(&abs))
        }
    };
    let mut ssh_options = vec![
        "-T".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ConnectTimeout=8".into(),
    ];
    if let Some(p) = t.port {
        ssh_options.push("-p".into());
        ssh_options.push(p.to_string());
    }
    RemotePlan {
        destination: match &t.user {
            Some(u) => format!("{u}@{}", t.host),
            None => t.host.clone(),
        },
        ssh_options,
        rsync_dir,
        shell_dir,
        remote_socket: format!(
            "/tmp/kite-{}.sock",
            safe(run_id).chars().take(16).collect::<String>()
        ),
    }
}

impl RemotePlan {
    /// The shell text that starts the agent CLI in the work folder with the
    /// run's secrets. `program` is the selected provider's binary (`claude`,
    /// `codex`, `opencode`), never a hard-coded one: a Codex agent on SSH must
    /// start Codex, not Claude.
    ///
    /// A run has no terminal (`ssh -T`), so nothing hangs up the agent when
    /// Kite quits or loses the connection. So the CLI's pid goes into
    /// `.kite/pid`, and a small watchdog stops its process group within
    /// [`WATCHDOG_SECS`] once the SSH session (the shell's parent) is gone.
    /// `$$` is the shell, which `exec` turns into the CLI; under sshd it leads
    /// its own process group, so the group kill reaches the tools it started.
    /// Only the watchdog is backgrounded (the `{ … & }` group): a bare `&`
    /// would background the whole `cd … &&` chain and start the CLI without
    /// its folder or secrets (caught by `tests/remote_watchdog.rs`).
    pub fn cli_command(&self, program: &str) -> String {
        format!(
            "cd {dir} && set -a && . ./.kite/env && set +a && echo $$ > .kite/pid && S=$PPID && \
             {{ ( while ps -p \"$S\" >/dev/null 2>&1 && ps -p $$ >/dev/null 2>&1; do sleep {secs}; done; \
             kill -TERM -- -$$ 2>/dev/null || kill -TERM $$ 2>/dev/null ) </dev/null >/dev/null 2>&1 & }} && exec {program}",
            dir = self.shell_dir,
            secs = WATCHDOG_SECS,
        )
    }

    /// Shell text run before a new run copies into the work folder: if an
    /// earlier run's agent is still alive there (Kite closed mid-run and the
    /// watchdog hasn't fired yet), stop it first, so two agents never share
    /// the folder. A recorded pid is only stopped while it still runs
    /// `program` (pids get reused).
    pub fn stop_stale(&self, program: &str) -> String {
        format!(
            "if [ -f {dir}/.kite/pid ]; then P=$(cat {dir}/.kite/pid); \
             if ps -o args= -p \"$P\" 2>/dev/null | grep -q -- {prog}; then kill -TERM -- -\"$P\" 2>/dev/null || kill -TERM \"$P\" 2>/dev/null; sleep 2; fi; \
             rm -f {dir}/.kite/pid; fi",
            dir = self.shell_dir,
            prog = shell_quote(program),
        )
    }

    /// The MCP config the remote CLI reads: Kite's tools through the bridge and the forwarded socket.
    pub fn mcp_config(&self, run_token: &str) -> serde_json::Value {
        serde_json::json!({ "mcpServers": { "kite": {
            "command": "python3",
            "args": [".kite/kite_mcp.py"],
            "env": { "KITE_API_SOCKET": self.remote_socket, "KITE_RUN_TOKEN": run_token },
        } } })
    }

    /// The `env` file's text: one `NAME='value'` line per variable, sourced with `set -a`.
    pub fn env_file(vars: &[(String, String)]) -> String {
        vars.iter()
            .filter(|(k, _)| {
                !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
            .map(|(k, v)| format!("{k}={}\n", shell_quote(v)))
            .collect()
    }
}

/// Kite's tool bridge for remote runs: the same MCP-over-stdio server as
/// `kite-mcp`, in Python 3 (standard library only), forwarding each call to
/// Kite's socket with the run's token. Fails closed: a permission prompt that
/// can't reach Kite is denied.
pub const BRIDGE_PY: &str = r#"import json, os, socket, sys

def call(method, params):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(3600)
    s.connect(os.environ["KITE_API_SOCKET"])
    s.sendall((json.dumps({"token": os.environ.get("KITE_RUN_TOKEN", ""), "method": method, "params": params}) + "\n").encode())
    buf = b""
    while not buf.endswith(b"\n"):
        chunk = s.recv(65536)
        if not chunk:
            break
        buf += chunk
    s.close()
    r = json.loads(buf.decode() or "{}")
    if r.get("ok"):
        return r.get("result")
    raise RuntimeError((r.get("error") or {}).get("message") or "Kite refused the call")

def text(t, err=False):
    return {"content": [{"type": "text", "text": t}], "isError": err}

def respond(m):
    if "id" not in m:
        return None
    method, params = m.get("method", ""), m.get("params") or {}
    try:
        if method == "initialize":
            r = {"protocolVersion": params.get("protocolVersion", "2025-06-18"), "capabilities": {"tools": {"listChanged": False}}, "serverInfo": {"name": "kite", "version": "remote"}}
        elif method == "ping":
            r = {}
        elif method == "tools/list":
            r = {"tools": call("tools/list", None)}
        elif method == "tools/call":
            name = params.get("name", "")
            try:
                out = call(name, params.get("arguments") or {})
                r = text(json.dumps(out) if name == "permission" else json.dumps(out, indent=2))
            except Exception as e:
                r = text(json.dumps({"behavior": "deny", "message": str(e)})) if name == "permission" else text(str(e), True)
        else:
            return {"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32601, "message": "Method not found: " + method}}
    except Exception as e:
        return {"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32603, "message": str(e)}}
    return {"jsonrpc": "2.0", "id": m["id"], "result": r}

for line in sys.stdin:
    if not line.strip():
        continue
    try:
        reply = respond(json.loads(line))
    except ValueError:
        reply = {"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": "Parse error"}}
    if reply is not None:
        sys.stdout.write(json.dumps(reply) + "\n")
        sys.stdout.flush()
"#;

/// What an environment can do in this build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Agents can run here now.
    pub runs_agents: bool,
    pub git_worktrees: bool,
    /// Kite's tools (tasks, questions, documents) reach the agent.
    pub kite_tools: bool,
    /// Company secrets can be delivered.
    pub secrets: bool,
    /// In words, for the settings page.
    pub notes: Vec<String>,
}

/// Each kind's capabilities.
pub fn capabilities(kind: EnvKind) -> Capabilities {
    match kind {
        EnvKind::Local => Capabilities { runs_agents: true, git_worktrees: true, kite_tools: true, secrets: true, notes: vec!["Runs on this Mac with your agent CLI".into()] },
        EnvKind::Sandbox => Capabilities {
            runs_agents: false,
            git_worktrees: false,
            kite_tools: false,
            secrets: false,
            notes: vec![
                "A custom OCI image is configured and probed; running agents inside it isn't built yet".into(),
                "Pin the image with @sha256 to record an immutable identity".into(),
            ],
        },
        EnvKind::Ssh => Capabilities {
            runs_agents: true,
            git_worktrees: false,
            kite_tools: true,
            secrets: true,
            notes: vec![
                "Runs with the target's own agent CLI and sign-in; needs ssh keys (no password prompts), rsync and Python 3 there".into(),
                "The worktree is copied there for each run and the changes copied back; commits stay on this Mac".into(),
                "Kite's tools reach it through a forwarded socket; library skills stay on this Mac".into(),
            ],
        },
    }
}

/// What a probe found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub reachable: bool,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub git: Option<String>,
    /// The first agent CLI found (`claude`, `codex` or `opencode`).
    pub agent_cli: Option<String>,
    /// Sandbox only: the image's repo digest, when Docker reports one.
    #[serde(default)]
    pub image_digest: Option<String>,
    /// What's missing or failed, in words.
    pub problems: Vec<String>,
}

/// Read the probe script's output (or the failure message when it didn't connect).
pub fn parse_probe(ok: bool, stdout: &str, stderr: &str) -> ProbeResult {
    if !ok && !stdout.contains("os=") {
        let why = stderr
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("No answer")
            .trim()
            .to_string();
        return ProbeResult {
            reachable: false,
            problems: vec![format!("Couldn't connect: {why}")],
            ..Default::default()
        };
    }
    let field = |k: &str| {
        stdout
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let agent_cli = ["claude", "codex", "opencode"]
        .into_iter()
        .filter_map(field)
        .next();
    let mut r = ProbeResult {
        reachable: true,
        os: field("os"),
        arch: field("arch"),
        git: field("git"),
        agent_cli,
        image_digest: None,
        problems: vec![],
    };
    if r.git.is_none() {
        r.problems.push("git isn't installed".into());
    }
    // Remote runs need these two; a local probe doesn't print them.
    if stdout.contains("python=") && field("python").is_none() {
        r.problems
            .push("Python 3 isn't installed (Kite's tools bridge needs it)".into());
    }
    if stdout.contains("rsync=") && field("rsync").is_none() {
        r.problems
            .push("rsync isn't installed (the worktree is copied with it)".into());
    }
    if r.agent_cli.is_none() {
        r.problems.push(
            "No agent CLI is installed (Claude Code, Codex or OpenCode), or none is on the PATH"
                .into(),
        );
    }
    r
}

/// Which environment a run uses: the agent's, else its task's project's, else local.
pub fn resolve<'a>(agent: Option<&'a str>, project: Option<&'a str>) -> Option<&'a str> {
    agent.or(project)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_refuse_option_like_values() {
        assert!(check_target(&SshTarget {
            host: "-oProxyCommand=x".into(),
            ..Default::default()
        })
        .is_err());
        assert!(check_target(&SshTarget {
            host: "build.local".into(),
            user: Some("-x".into()),
            ..Default::default()
        })
        .is_err());
        assert!(check_target(&SshTarget {
            host: "a b".into(),
            ..Default::default()
        })
        .is_err());
        assert!(check_target(&SshTarget {
            host: "h".into(),
            remote_dir: Some("work".into()),
            ..Default::default()
        })
        .is_err());
        let t = check_target(&SshTarget {
            host: " build.local ".into(),
            user: Some(" ada ".into()),
            port: Some(2222),
            remote_dir: Some("~/work".into()),
            image: None,
        })
        .unwrap();
        assert_eq!(
            ssh_args(&t, "true"),
            [
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=8",
                "-p",
                "2222",
                "ada@build.local",
                "true"
            ]
        );
    }

    #[test]
    fn sandbox_images_are_checked_and_do_not_run_agents_yet() {
        assert!(check_image("ghcr.io/acme/agent@sha256:abc123").is_ok());
        assert!(check_image("ubuntu:24.04").is_ok());
        assert!(check_image("-rm").is_err());
        assert!(check_image("a b").is_err());
        let t = check_environment_target(
            EnvKind::Sandbox,
            &SshTarget {
                image: Some(" ghcr.io/acme/agent@sha256:abc ".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(t.image.as_deref(), Some("ghcr.io/acme/agent@sha256:abc"));
        assert!(!capabilities(EnvKind::Sandbox).runs_agents);
        assert!(capabilities(EnvKind::Sandbox)
            .notes
            .iter()
            .any(|n| n.contains("isn't built yet")));
    }

    #[test]
    fn probes_read_what_was_found_and_missing() {
        let r = parse_probe(
            true,
            "os=Linux\narch=x86_64\ngit=git version 2.43\nclaude=\ncodex=\nopencode=\n",
            "",
        );
        assert!(r.reachable && r.os.as_deref() == Some("Linux"));
        assert_eq!(r.problems, ["No agent CLI is installed (Claude Code, Codex or OpenCode), or none is on the PATH"]);
        let found = parse_probe(
            true,
            "os=Linux\narch=x86_64\ngit=git version 2.43\nclaude=\ncodex=0.9.0\nopencode=\n",
            "",
        );
        assert_eq!(
            found.agent_cli.as_deref(),
            Some("0.9.0"),
            "Codex counts when Claude is absent"
        );
        let down = parse_probe(
            false,
            "",
            "ssh: connect to host x port 22: Connection refused\n",
        );
        assert!(!down.reachable && down.problems[0].contains("Connection refused"));
    }

    #[test]
    fn both_kinds_run_agents_and_the_agent_wins() {
        assert!(capabilities(EnvKind::Local).runs_agents && capabilities(EnvKind::Ssh).runs_agents);
        assert_eq!(resolve(Some("a"), Some("p")), Some("a"));
        assert_eq!(resolve(None, Some("p")), Some("p"));
        assert_eq!(resolve(None, None), None);
    }

    #[test]
    fn remote_runs_are_planned_safely() {
        let t = SshTarget {
            host: "box".into(),
            user: Some("ada".into()),
            port: Some(2222),
            remote_dir: None,
            image: None,
        };
        let p = remote_plan(&t, "org-1", "K-12", "run-abc");
        assert_eq!(
            (p.destination.as_str(), p.rsync_dir.as_str()),
            ("ada@box", "kite-runs/org-1/K-12")
        );
        assert_eq!(p.shell_dir, "\"$HOME\"/'kite-runs/org-1/K-12'");
        assert!(p.ssh_options.windows(2).any(|w| w == ["-p", "2222"]));
        let claude = p.cli_command("claude");
        assert!(claude.starts_with("cd \"$HOME\"/'kite-runs/org-1/K-12' && set -a && . ./.kite/env && set +a && echo $$ > .kite/pid"), "{claude}");
        assert!(claude.ends_with("& } && exec claude"), "{claude}");
        assert!(p.cli_command("codex").ends_with("& } && exec codex"));
        let stale = p.stop_stale("claude");
        assert!(stale.contains("grep -q -- 'claude'") && stale.contains("rm -f"), "{stale}");
        let abs = remote_plan(
            &SshTarget {
                host: "box".into(),
                remote_dir: Some("/srv/work/".into()),
                ..Default::default()
            },
            "o",
            "K-1",
            "r",
        );
        assert_eq!(
            (abs.rsync_dir.as_str(), abs.shell_dir.as_str()),
            ("/srv/work/o/K-1", "'/srv/work/o/K-1'")
        );
        assert_eq!(
            remote_plan(&t, "o/../x", "K 1;rm", "r").rsync_dir,
            "kite-runs/o..x/K1rm",
            "no path or shell tricks from names"
        );
        assert_eq!(
            RemotePlan::env_file(&[
                ("API_KEY".into(), "it's $secret".into()),
                ("bad name".into(), "x".into())
            ]),
            "API_KEY='it'\\''s $secret'\n"
        );
        assert_eq!(
            p.mcp_config("tok")["mcpServers"]["kite"]["env"]["KITE_API_SOCKET"],
            p.remote_socket
        );
        let probe = parse_probe(
            true,
            "os=Linux\ngit=git 2\nclaude=2.1\npython=\nrsync=rsync 3.2\n",
            "",
        );
        assert_eq!(
            probe.problems,
            ["Python 3 isn't installed (Kite's tools bridge needs it)"]
        );
    }
}
