//! # org-api
//!
//! Kite's local control API (`plan/v2/08-org-port.md` §8.3): how
//! `kite-mcp`, running inside an agent's CLI, reaches the org engine.
//! A REST API would listen on a port; Kite uses a **Unix socket**
//! readable only by the user (mode 0600), so nothing listens on the network.
//!
//! Protocol: one JSON object per line each way.
//!
//! ```text
//! → {"token": "kr_…", "method": "task_comment", "params": {"body": "…"}}
//! ← {"ok": true, "result": {…}}
//! ← {"ok": false, "error": {"kind": "forbidden", "message": "…"}}
//! ```
//!
//! Every agent call needs a live run token (see `org_engine::tools`); the token,
//! not the socket, decides which agent, org and task a call acts for. Dotted
//! method names (`task.list`, `cli.login`) are the Board's API for the `kite`
//! CLI (`org_engine::board_api`), checked against a CLI token instead.
//! `tools/list` returns the tool catalog.
//!
//! **Board calls from inside Kite are refused.** Agents run as the same OS
//! user, so the socket's file mode doesn't keep them out. A dotted (Board)
//! call whose peer process descends from Kite itself (an agent's CLI, its
//! shell, a tool it started) is refused before the token is looked at: the
//! `kite` CLI and outside assistants are started by the user or another app,
//! never by Kite. A process that detaches itself from its parent escapes an
//! ancestry check, so this backs up the policy gate and the sandbox; it
//! doesn't replace them.
//!
//! **A run token works only inside its run.** When the executor knows the
//! process running a run's CLI, a tool call with that run's token must come
//! from that process or one of its descendants (its `kite-mcp`, or for an SSH
//! run the local `ssh` itself), so a token read by another agent is useless
//! to it. All logic lives in the engine:
//! this crate is transport only. [`webhooks`] is the one HTTP listener:
//! routine webhooks on 127.0.0.1.
//!
//! **Accepting backs off.** A failed `accept` (the process ran out of file
//! descriptors, the socket was replaced) is logged and retried after a short
//! 50–250 ms wait, never in a hot loop: one persistent error must not pin a
//! CPU core while the rest of Kite waits for the socket.

/// Webhook triggers for routines over HTTP on 127.0.0.1.
pub mod webhooks;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use org_core::OrgError;
use org_engine::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

/// macOS limits socket paths to 104 bytes. Prefer the app's data dir and
/// fall back to a short per-user path in /tmp when it's too long.
pub fn socket_path(app_data: &Path) -> PathBuf {
    let preferred = app_data.join("org").join("kite.sock");
    if preferred.as_os_str().len() < 100 {
        return preferred;
    }
    #[cfg(unix)]
    let uid = current_uid();
    #[cfg(not(unix))]
    let uid = 0;
    PathBuf::from(format!("/tmp/kite-{uid}.sock"))
}

#[cfg(unix)]
fn current_uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
        .map(|m| m.uid())
        .unwrap_or(0)
}

#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    token: String,
    method: String,
    #[serde(default)]
    params: Value,
}

fn error_json(e: &OrgError) -> Value {
    let kind = match e {
        OrgError::NotFound { .. } => "notFound",
        OrgError::Conflict { .. } => "conflict",
        OrgError::Invalid { .. } => "invalid",
        OrgError::Forbidden { .. } => "forbidden",
        OrgError::Storage { .. } => "storage",
    };
    json!({ "ok": false, "error": { "kind": kind, "message": e.to_string() } })
}

/// Answer one request line.
pub async fn handle_line(engine: &Engine, line: &str) -> Value {
    handle_line_from(engine, line, false, None).await
}

/// Answer one request line. `from_child` = the caller descends from Kite, so
/// Board (dotted) methods are refused. `peer` = the caller's process id: a run
/// token is accepted only from that run's CLI process or its descendants
/// (when the executor knows the run's process), so one agent can't use
/// another run's token.
pub async fn handle_line_from(engine: &Engine, line: &str, from_child: bool, peer: Option<i32>) -> Value {
    let req: Request = match serde_json::from_str(line) {
        Ok(r) => r,
        Err(e) => return error_json(&OrgError::invalid(format!("Bad request: {e}"))),
    };
    if from_child && req.method.contains('.') {
        return error_json(&OrgError::forbidden(
            "Board calls aren't accepted from processes Kite started (agents use their own tools)",
        ));
    }
    if req.method == "tools/list" {
        // The catalog is public; calling a tool still needs a live token.
        return json!({ "ok": true, "result": engine.tool_catalog() });
    }
    // Dotted names (`task.list`, `cli.login`) are the Board's API for the kite CLI, checked
    // against a CLI token; agent tools use underscores and a run token.
    if req.method.contains('.') {
        return match engine.board_call(&req.token, &req.method, req.params).await {
            Ok(result) => json!({ "ok": true, "result": result }),
            Err(e) => error_json(&e),
        };
    }
    if let (Some(peer), Some(owner)) = (peer, engine.run_process(&req.token)) {
        if !descends_from(peer, owner as i32) {
            return error_json(&OrgError::forbidden(
                "This run's token is being used from outside its run; only the agent it was issued to can use it",
            ));
        }
    }
    match engine.call_tool(&req.token, &req.method, req.params).await {
        Ok(result) => json!({ "ok": true, "result": result }),
        Err(e) => error_json(&e),
    }
}

/// How the socket treats its callers.
#[derive(Debug, Clone, Copy)]
pub struct ServeOptions {
    /// Refuse Board (dotted) calls from processes that descend from this one
    /// (see the crate doc). On in the app; tests that launch the `kite` binary
    /// as their own child turn it off.
    pub refuse_board_from_children: bool,
}

impl Default for ServeOptions {
    fn default() -> Self {
        ServeOptions { refuse_board_from_children: true }
    }
}

/// The parent of a process, if it can be read.
#[cfg(target_os = "macos")]
fn parent_pid(pid: i32) -> Option<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: `info` is a properly sized, writable proc_bsdinfo.
    let n = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut libc::c_void, size)
    };
    (n == size).then_some(info.pbi_ppid as i32)
}

/// The parent of a process, if it can be read.
#[cfg(target_os = "linux")]
fn parent_pid(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `pid (comm) state ppid …`; comm may hold spaces, so split after the last ')'.
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// The parent of a process, if it can be read.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn parent_pid(_pid: i32) -> Option<i32> {
    None
}

/// Does `pid` descend from this process? This process itself doesn't count.
pub fn descends_from_us(pid: i32) -> bool {
    let me = std::process::id() as i32;
    pid != me && descends_from(pid, me)
}

/// Is `pid` the process `ancestor` or one of its descendants?
pub fn descends_from(pid: i32, ancestor: i32) -> bool {
    let mut p = pid;
    for _ in 0..64 {
        if p == ancestor {
            return true;
        }
        if p <= 1 {
            return false;
        }
        match parent_pid(p) {
            Some(parent) => p = parent,
            None => return false,
        }
    }
    false
}

/// How long to wait after the `n`th consecutive failed `accept` (zero-based):
/// 50 ms, doubling to a 250 ms cap. The cap is short so a transient error
/// (a replaced socket, a momentary descriptor shortage) recovers quickly.
fn accept_backoff(failures: u32) -> std::time::Duration {
    let ms = 50u64.saturating_mul(1u64 << failures.min(3));
    std::time::Duration::from_millis(ms.min(250))
}

/// Bind the socket (replacing a stale one) and serve until the runtime stops,
/// with the default [`ServeOptions`]. Persistent accept errors are logged and
/// retried with [`accept_backoff`] instead of spinning.
pub async fn serve(
    engine: Arc<Engine>,
    path: PathBuf,
) -> std::io::Result<tokio::task::JoinHandle<()>> {
    serve_with(engine, path, ServeOptions::default()).await
}

/// [`serve`] with explicit options.
pub async fn serve_with(
    engine: Arc<Engine>,
    path: PathBuf,
    options: ServeOptions,
) -> std::io::Result<tokio::task::JoinHandle<()>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(tokio::spawn(async move {
        let mut failures = 0u32;
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(accepted) => {
                    failures = 0;
                    accepted
                }
                Err(e) => {
                    let wait = accept_backoff(failures);
                    failures = failures.saturating_add(1);
                    tracing::warn!(
                        target: "kite::api",
                        "org socket accept failed ({e}); retrying in {:?}",
                        wait
                    );
                    tokio::time::sleep(wait).await;
                    continue;
                }
            };
            let engine = engine.clone();
            // Who is calling, decided once per connection.
            let peer = stream.peer_cred().ok().and_then(|c| c.pid());
            let from_child = options.refuse_board_from_children && peer.is_some_and(descends_from_us);
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let mut reply = handle_line_from(&engine, &line, from_child, peer).await.to_string();
                    reply.push('\n');
                    if write.write_all(reply.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn accept_backoff_starts_short_and_stays_bounded() {
        assert_eq!(accept_backoff(0), Duration::from_millis(50));
        assert_eq!(accept_backoff(1), Duration::from_millis(100));
        assert_eq!(accept_backoff(2), Duration::from_millis(200));
        assert_eq!(accept_backoff(3), Duration::from_millis(250));
        // A long outage keeps the same cap instead of overflowing or spinning.
        assert_eq!(accept_backoff(32), Duration::from_millis(250));
        assert_eq!(accept_backoff(u32::MAX), Duration::from_millis(250));
    }

    #[test]
    fn accept_backoff_never_returns_zero() {
        // A zero wait would be a hot loop again.
        assert!(accept_backoff(0) >= Duration::from_millis(50));
    }
}
