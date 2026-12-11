//! # agent-supervisor
//!
//! The single door every child process of the agent workspace goes through
//! (PRD §10 process rules, PLAN 1.e): agent CLIs (`claude`, `codex`, …)
//! from Phase 2, the terminal pane's shell, dev servers agents start.
//!
//! Why one door: agent CLIs spawn their own children (shells, `npm run
//! dev`, MCP servers). Kill only the CLI and those grandchildren leak,
//! holding ports and memory until reboot. So:
//!
//! - **Every child gets its own process group** (`setpgid(0, 0)` via
//!   `process_group(0)`), so `killpg` reaches the whole tree it creates.
//! - **Kill = SIGTERM to the group, a short grace, then SIGKILL** to
//!   whatever is left. When a group leader exits on its own, the rest of
//!   its group is terminated too — a finished session leaves nothing
//!   behind.
//! - **Exit reasons are recorded** ([`ExitReason`]): clean exit with a code,
//!   killed by a signal, or stopped by us — so the UI can tell "the agent
//!   crashed" from "you pressed stop".
//! - **Recent output is kept** in a bounded ring buffer per child (for an
//!   error toast or a "show logs"), and every line is *also* streamed to an
//!   optional channel so the Phase 2 adapter can parse `stream-json`.
//! - **Orphans are cleaned on the next launch.** Live children are written
//!   to a pidfile; if the app is force-quit or crashes, [`Supervisor::new`]
//!   reads it back and kills any recorded group whose leader is still
//!   running *the same program* (a guard against PID reuse — a recycled
//!   PID running something else is left alone).
//!
//! Not here yet, by design: restart policies (decided per provider in
//! Phase 2) and the memory sampler for the memory chip (Phase 4.e).
//!
//! Unix-only (`killpg`, process groups); Kite's agent workspace targets
//! macOS per the PRD.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, watch};

/// How long a group gets between SIGTERM and SIGKILL. Long enough for a
/// CLI to flush its session file, short enough that Stop feels instant.
pub const KILL_GRACE: Duration = Duration::from_millis(1500);

/// Per-child cap on retained output, in bytes. Oldest lines drop first.
pub const RING_BUFFER_BYTES: usize = 64 * 1024;

/// What to run.
#[derive(Debug, Clone, Default)]
pub struct SpawnSpec {
    /// Human label for logs and the pidfile ("claude · Fix login").
    pub label: String,
    pub program: String,
    pub args: Vec<String>,
    /// Working directory (the project folder). `None` inherits the app's.
    pub cwd: Option<PathBuf>,
    /// Extra environment, layered over the app's own (e.g.
    /// `CLAUDE_CONFIG_DIR` per account in Phase 4).
    pub env: Vec<(String, String)>,
    /// Keep stdin open so the caller can write to it (stream-json input).
    /// When false, stdin is `/dev/null` so a child never blocks on a prompt.
    pub pipe_stdin: bool,
    /// Also deliver every output line on [`ChildHandle::take_lines`].
    pub stream_lines: bool,
}

/// Which pipe a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
}

/// One line of child output, newline stripped, lossily UTF-8 decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLine {
    pub stream: Stream,
    pub text: String,
}

/// Why a child stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExitReason {
    /// The process exited on its own with this status code.
    Exited { code: i32 },
    /// The process was killed by a signal we didn't send (crash, OOM, …).
    Signaled { signal: i32 },
    /// We stopped it ([`ChildHandle::kill`] or [`Supervisor::kill_all`]).
    Stopped,
}

/// Owner of all child processes. Clone-cheap; clones share state.
#[derive(Clone)]
pub struct Supervisor {
    inner: Arc<Inner>,
}

struct Inner {
    next_id: AtomicU64,
    children: Mutex<HashMap<u64, Entry>>,
    pidfile: Option<PathBuf>,
}

/// Bookkeeping for one live child.
struct Entry {
    pid: u32,
    label: String,
    program: String,
    started_at: u64,
    stopped_by_us: Arc<AtomicBool>,
}

/// Pidfile row — just enough to find and verify an orphan next launch.
#[derive(Debug, Serialize, Deserialize)]
struct PidRecord {
    pid: u32,
    label: String,
    program: String,
    started_at: u64,
}

/// A running (or finished) child.
pub struct ChildHandle {
    pub id: u64,
    pub pid: u32,
    supervisor: Supervisor,
    exit: watch::Receiver<Option<ExitReason>>,
    output: Arc<Mutex<RingBuffer>>,
    stdin: Option<ChildStdin>,
    lines: Option<mpsc::UnboundedReceiver<OutputLine>>,
}

/// Memory used by Kite's own process plus every supervised process group
/// (agent CLIs, shells, and whatever they started) — the memory chip (4.e).
/// The webview's separate WebKit processes aren't included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUsage {
    pub app_mb: u64,
    pub agents_mb: u64,
    /// Processes counted in `agents_mb`.
    pub agent_processes: u64,
}

/// Summary of a live child, for diagnostics / a future tasks chip.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildInfo {
    pub id: u64,
    pub pid: u32,
    pub label: String,
    pub started_at: u64,
}

impl Supervisor {
    /// Create the supervisor. With a `pidfile`, first kill any orphans a
    /// previous crashed run left behind and report how many were found.
    pub fn new(pidfile: Option<PathBuf>) -> (Self, usize) {
        let orphans = pidfile.as_deref().map(cleanup_orphans).unwrap_or(0);
        let sup = Supervisor {
            inner: Arc::new(Inner {
                next_id: AtomicU64::new(1),
                children: Mutex::new(HashMap::new()),
                pidfile,
            }),
        };
        sup.write_pidfile();
        (sup, orphans)
    }

    /// Start a child in its own process group. Must be called inside a
    /// Tokio runtime (its output readers and waiter are Tokio tasks).
    pub fn spawn(&self, spec: SpawnSpec) -> Result<ChildHandle, String> {
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(if spec.pipe_stdin {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // New group whose id == the child's pid; killpg reaches every
            // descendant that doesn't deliberately setsid away.
            .process_group(0)
            // Safety net if the handle is dropped without wait/kill; the
            // group cleanup in the waiter still runs.
            .kill_on_drop(false);
        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Couldn't start {}: {e}", spec.program))?;
        let pid = child
            .id()
            .ok_or("Child exited before it could be tracked")?;
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let stopped_by_us = Arc::new(AtomicBool::new(false));

        self.inner.children.lock().unwrap().insert(
            id,
            Entry {
                pid,
                label: spec.label.clone(),
                program: spec.program.clone(),
                started_at: unix_now(),
                stopped_by_us: stopped_by_us.clone(),
            },
        );
        self.write_pidfile();

        // Output: both pipes feed the ring buffer and, optionally, a channel.
        let output = Arc::new(Mutex::new(RingBuffer::new(RING_BUFFER_BYTES)));
        let (line_tx, line_rx) = if spec.stream_lines {
            let (tx, rx) = mpsc::unbounded_channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let readers = [
            child
                .stdout
                .take()
                .map(|s| pump(s, Stream::Stdout, output.clone(), line_tx.clone())),
            child
                .stderr
                .take()
                .map(|s| pump(s, Stream::Stderr, output.clone(), line_tx)),
        ];
        let stdin = child.stdin.take();

        // Waiter: record the exit reason, sweep the rest of the group, and
        // forget the child — whether it exited alone or was killed.
        let (exit_tx, exit_rx) = watch::channel(None);
        let sup = self.clone();
        tokio::spawn(async move {
            let status = child.wait().await;
            // Leader gone: anything still in its group is now a leak. Sweep
            // it *before* draining — a backgrounded grandchild inherits the
            // stdout pipe and would otherwise hold it open (and this task)
            // until it exited on its own.
            signal_group(pid, libc::SIGKILL);
            // Let the readers drain what was written before exit so the
            // ring buffer and line stream are complete when observed.
            for r in readers.into_iter().flatten() {
                let _ = r.await;
            }
            let reason = if stopped_by_us.load(Ordering::SeqCst) {
                ExitReason::Stopped
            } else {
                match status {
                    Ok(s) => exit_reason(s),
                    Err(_) => ExitReason::Signaled {
                        signal: libc::SIGKILL,
                    },
                }
            };
            sup.inner.children.lock().unwrap().remove(&id);
            sup.write_pidfile();
            let _ = exit_tx.send(Some(reason));
        });

        Ok(ChildHandle {
            id,
            pid,
            supervisor: self.clone(),
            exit: exit_rx,
            output,
            stdin,
            lines: line_rx,
        })
    }

    /// Track a process group someone else started (a PTY shell from
    /// `agent-terminal`: PTY libraries spawn with `setsid`, so the child's
    /// pid is its group id). It then gets the same guarantees as a spawned
    /// child — listed, killed by [`kill`](Self::kill) / [`kill_all_blocking`](Self::kill_all_blocking),
    /// and recorded in the pidfile for orphan cleanup. The caller watches
    /// for its exit and calls [`untrack`](Self::untrack).
    pub fn track(&self, pid: u32, label: &str, program: &str) -> u64 {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        self.inner.children.lock().unwrap().insert(
            id,
            Entry {
                pid,
                label: label.to_string(),
                program: program.to_string(),
                started_at: unix_now(),
                stopped_by_us: Arc::new(AtomicBool::new(false)),
            },
        );
        self.write_pidfile();
        id
    }

    /// Forget a tracked process (it exited). Also sweeps anything left in
    /// its group, same as for spawned children.
    pub fn untrack(&self, id: u64) {
        let removed = self.inner.children.lock().unwrap().remove(&id);
        if let Some(e) = removed {
            signal_group(e.pid, libc::SIGKILL);
            self.write_pidfile();
        }
    }

    /// Resident memory of this process and of every supervised group, from
    /// one `ps` snapshot. Blocking (~10 ms); call off the UI thread.
    pub fn resource_usage(&self) -> ResourceUsage {
        let groups: Vec<u32> = self
            .inner
            .children
            .lock()
            .unwrap()
            .values()
            .map(|e| e.pid)
            .collect();
        let me = std::process::id();
        let Ok(out) = std::process::Command::new("ps")
            .args(["-A", "-o", "pid=,pgid=,rss="])
            .output()
        else {
            return ResourceUsage::default();
        };
        let mut usage = ResourceUsage::default();
        let (mut app_kb, mut agents_kb) = (0u64, 0u64);
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut cols = line
                .split_whitespace()
                .map(|c| c.parse::<u64>().unwrap_or(0));
            let (pid, pgid, rss) = (
                cols.next().unwrap_or(0),
                cols.next().unwrap_or(0),
                cols.next().unwrap_or(0),
            );
            if pid == me as u64 {
                app_kb += rss;
            } else if groups.contains(&(pgid as u32)) {
                agents_kb += rss;
                usage.agent_processes += 1;
            }
        }
        usage.app_mb = app_kb / 1024;
        usage.agents_mb = agents_kb / 1024;
        usage
    }

    /// Live children, oldest first.
    pub fn list(&self) -> Vec<ChildInfo> {
        let mut v: Vec<ChildInfo> = self
            .inner
            .children
            .lock()
            .unwrap()
            .iter()
            .map(|(id, e)| ChildInfo {
                id: *id,
                pid: e.pid,
                label: e.label.clone(),
                started_at: e.started_at,
            })
            .collect();
        v.sort_by_key(|c| c.id);
        v
    }

    /// Stop one child's whole tree by supervisor id. No-op if already gone.
    pub async fn kill(&self, id: u64) {
        let target = self
            .inner
            .children
            .lock()
            .unwrap()
            .get(&id)
            .map(|e| (e.pid, e.stopped_by_us.clone()));
        if let Some((pid, flag)) = target {
            flag.store(true, Ordering::SeqCst);
            terminate_group(pid).await;
        }
    }

    /// Stop every child's tree, synchronously. For app shutdown, where no
    /// async runtime can be relied on: SIGTERM all groups, wait up to
    /// [`KILL_GRACE`] for them to go, SIGKILL the rest, clear the pidfile.
    pub fn kill_all_blocking(&self) {
        let pids: Vec<u32> = {
            let children = self.inner.children.lock().unwrap();
            for e in children.values() {
                e.stopped_by_us.store(true, Ordering::SeqCst);
            }
            children.values().map(|e| e.pid).collect()
        };
        for &pid in &pids {
            signal_group(pid, libc::SIGTERM);
        }
        let deadline = std::time::Instant::now() + KILL_GRACE;
        while std::time::Instant::now() < deadline && pids.iter().any(|&p| group_alive(p)) {
            std::thread::sleep(Duration::from_millis(50));
        }
        for &pid in &pids {
            signal_group(pid, libc::SIGKILL);
        }
        self.inner.children.lock().unwrap().clear();
        self.write_pidfile();
    }

    /// Rewrite the pidfile from the live set. Best effort: failing to
    /// write it only weakens next-launch orphan cleanup, so it never
    /// fails a spawn.
    fn write_pidfile(&self) {
        let Some(path) = &self.inner.pidfile else {
            return;
        };
        let records: Vec<PidRecord> = self
            .inner
            .children
            .lock()
            .unwrap()
            .values()
            .map(|e| PidRecord {
                pid: e.pid,
                label: e.label.clone(),
                program: e.program.clone(),
                started_at: e.started_at,
            })
            .collect();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec(&records) {
            let _ = std::fs::write(path, json);
        }
    }
}

impl ChildHandle {
    /// Wait for the child to stop and return why.
    pub async fn wait(&mut self) -> ExitReason {
        loop {
            if let Some(reason) = *self.exit.borrow() {
                return reason;
            }
            if self.exit.changed().await.is_err() {
                // Waiter task gone without reporting — treat as killed.
                return ExitReason::Signaled {
                    signal: libc::SIGKILL,
                };
            }
        }
    }

    /// The exit reason if the child has already stopped.
    pub fn try_exit(&self) -> Option<ExitReason> {
        *self.exit.borrow()
    }

    /// Stop the child and its whole process tree (SIGTERM, grace, SIGKILL).
    pub async fn kill(&self) {
        self.supervisor.kill(self.id).await;
    }

    /// Recent output (both streams interleaved in arrival order).
    pub fn recent_output(&self) -> String {
        self.output.lock().unwrap().joined()
    }

    /// Writable stdin, if `pipe_stdin` was set. Taken once.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    /// Live line stream, if `stream_lines` was set. Taken once. Ends when
    /// the child's pipes close.
    pub fn take_lines(&mut self) -> Option<mpsc::UnboundedReceiver<OutputLine>> {
        self.lines.take()
    }
}

/// Read a pipe line by line into the ring buffer (and channel). Lossy
/// UTF-8 so a stray binary byte can't kill the reader.
fn pump<R: AsyncRead + Unpin + Send + 'static>(
    pipe: R,
    stream: Stream,
    output: Arc<Mutex<RingBuffer>>,
    lines: Option<mpsc::UnboundedSender<OutputLine>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut reader = BufReader::new(pipe);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    while matches!(buf.last(), Some(b'\n' | b'\r')) {
                        buf.pop();
                    }
                    let text = String::from_utf8_lossy(&buf).into_owned();
                    output.lock().unwrap().push(text.clone());
                    if let Some(tx) = &lines {
                        let _ = tx.send(OutputLine { stream, text });
                    }
                }
            }
        }
    })
}

/// SIGTERM the group, give it [`KILL_GRACE`], then SIGKILL.
async fn terminate_group(pgid: u32) {
    signal_group(pgid, libc::SIGTERM);
    let deadline = tokio::time::Instant::now() + KILL_GRACE;
    while tokio::time::Instant::now() < deadline && group_alive(pgid) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    signal_group(pgid, libc::SIGKILL);
}

/// `killpg`, ignoring "no such process" (already gone is success).
fn signal_group(pgid: u32, signal: i32) {
    // SAFETY: killpg has no memory-safety preconditions; a stale pgid just
    // returns ESRCH, which we ignore.
    unsafe {
        libc::killpg(pgid as libc::pid_t, signal);
    }
}

/// Does any process remain in this group? (signal 0 = existence check.)
fn group_alive(pgid: u32) -> bool {
    // SAFETY: as above; signal 0 delivers nothing.
    unsafe { libc::killpg(pgid as libc::pid_t, 0) == 0 }
}

fn exit_reason(status: std::process::ExitStatus) -> ExitReason {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => ExitReason::Exited { code },
        (None, Some(signal)) => ExitReason::Signaled { signal },
        (None, None) => ExitReason::Exited { code: -1 },
    }
}

/// Kill groups recorded by a previous run whose leader is still alive and
/// still running the recorded program. Returns how many were killed.
fn cleanup_orphans(pidfile: &Path) -> usize {
    let Ok(bytes) = std::fs::read(pidfile) else {
        return 0;
    };
    let records: Vec<PidRecord> = serde_json::from_slice(&bytes).unwrap_or_default();
    let mut killed = 0;
    for r in records {
        if running_program(r.pid).is_some_and(|comm| same_program(&comm, &r.program)) {
            signal_group(r.pid, libc::SIGKILL);
            killed += 1;
        }
    }
    let _ = std::fs::remove_file(pidfile);
    killed
}

/// The command name of a live pid, via `ps` (no extra crate for one call
/// made once per launch). `None` if the pid isn't running.
fn running_program(pid: u32) -> Option<String> {
    let out = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let comm = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !comm.is_empty()).then_some(comm)
}

/// Compare by basename: `ps` may report a full path or just the name.
fn same_program(comm: &str, program: &str) -> bool {
    let base = |s: &str| {
        Path::new(s)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    base(comm) == base(program)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Bounded line buffer: keeps the newest lines within `cap` bytes.
struct RingBuffer {
    lines: VecDeque<String>,
    bytes: usize,
    cap: usize,
}

impl RingBuffer {
    fn new(cap: usize) -> Self {
        RingBuffer {
            lines: VecDeque::new(),
            bytes: 0,
            cap,
        }
    }

    fn push(&mut self, line: String) {
        self.bytes += line.len() + 1;
        self.lines.push_back(line);
        while self.bytes > self.cap {
            match self.lines.pop_front() {
                Some(old) => self.bytes -= old.len() + 1,
                None => break,
            }
        }
    }

    fn joined(&self) -> String {
        self.lines
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> SpawnSpec {
        SpawnSpec {
            label: "test".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            ..Default::default()
        }
    }

    fn pid_alive(pid: u32) -> bool {
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }

    #[tokio::test]
    async fn records_exit_code_and_output() {
        let (sup, _) = Supervisor::new(None);
        let mut child = sup.spawn(sh("echo out; echo err 1>&2; exit 3")).unwrap();
        assert_eq!(child.wait().await, ExitReason::Exited { code: 3 });
        let out = child.recent_output();
        assert!(out.contains("out") && out.contains("err"), "{out}");
        assert!(sup.list().is_empty(), "finished children are forgotten");
    }

    #[tokio::test]
    async fn streams_lines_and_accepts_stdin() {
        use tokio::io::AsyncWriteExt;
        let (sup, _) = Supervisor::new(None);
        let mut spec = sh("read line; echo got:$line");
        spec.pipe_stdin = true;
        spec.stream_lines = true;
        let mut child = sup.spawn(spec).unwrap();
        let mut lines = child.take_lines().unwrap();
        let mut stdin = child.take_stdin().unwrap();
        stdin.write_all(b"hello\n").await.unwrap();
        drop(stdin);
        let line = lines.recv().await.unwrap();
        assert_eq!(
            line,
            OutputLine {
                stream: Stream::Stdout,
                text: "got:hello".into()
            }
        );
        assert_eq!(child.wait().await, ExitReason::Exited { code: 0 });
    }

    #[tokio::test]
    async fn kill_takes_down_grandchildren_and_reports_stopped() {
        let (sup, _) = Supervisor::new(None);
        // The shell backgrounds a long sleep (a grandchild) and prints its pid.
        let mut spec = sh("sleep 30 & echo $!; wait");
        spec.stream_lines = true;
        let mut child = sup.spawn(spec).unwrap();
        let grandchild: u32 = child
            .take_lines()
            .unwrap()
            .recv()
            .await
            .unwrap()
            .text
            .parse()
            .unwrap();
        assert!(pid_alive(grandchild));

        child.kill().await;
        assert_eq!(child.wait().await, ExitReason::Stopped);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!pid_alive(grandchild), "grandchild must die with the tree");
    }

    #[tokio::test]
    async fn leader_exit_sweeps_leftover_group_members() {
        let (sup, _) = Supervisor::new(None);
        // Leader exits immediately, leaving a backgrounded sleep in its group.
        let mut spec = sh("sleep 30 & echo $!");
        spec.stream_lines = true;
        let mut child = sup.spawn(spec).unwrap();
        let grandchild: u32 = child
            .take_lines()
            .unwrap()
            .recv()
            .await
            .unwrap()
            .text
            .parse()
            .unwrap();
        assert_eq!(child.wait().await, ExitReason::Exited { code: 0 });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!pid_alive(grandchild), "no leftovers after a session ends");
    }

    #[tokio::test]
    async fn crash_by_foreign_signal_is_not_reported_as_stopped() {
        let (sup, _) = Supervisor::new(None);
        let mut child = sup.spawn(sh("kill -9 $$")).unwrap();
        assert_eq!(
            child.wait().await,
            ExitReason::Signaled {
                signal: libc::SIGKILL
            }
        );
    }

    #[tokio::test]
    async fn kill_all_blocking_stops_everything_and_clears_pidfile() {
        let dir = std::env::temp_dir().join(format!("agent-sup-{}", unique_suffix()));
        let pidfile = dir.join("children.json");
        let (sup, _) = Supervisor::new(Some(pidfile.clone()));
        let a = sup.spawn(sh("sleep 30")).unwrap();
        let b = sup.spawn(sh("sleep 30")).unwrap();
        assert_eq!(sup.list().len(), 2);
        let recorded: Vec<PidRecord> =
            serde_json::from_slice(&std::fs::read(&pidfile).unwrap()).unwrap();
        assert_eq!(recorded.len(), 2);

        let s = sup.clone();
        tokio::task::spawn_blocking(move || s.kill_all_blocking())
            .await
            .unwrap();
        assert!(!pid_alive(a.pid) && !pid_alive(b.pid));
        let recorded: Vec<PidRecord> =
            serde_json::from_slice(&std::fs::read(&pidfile).unwrap()).unwrap();
        assert!(recorded.is_empty());
    }

    #[tokio::test]
    async fn next_launch_kills_orphans_but_spares_reused_pids() {
        let dir = std::env::temp_dir().join(format!("agent-sup-{}", unique_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let pidfile = dir.join("children.json");

        // A "leftover" process from a crashed run: its own group, like ours.
        let mut orphan = std::process::Command::new("/bin/sleep");
        std::os::unix::process::CommandExt::process_group(&mut orphan, 0);
        let mut orphan = orphan.arg("30").spawn().unwrap();
        // A live process whose pid the file claims was something else.
        let mut bystander = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();

        let records = vec![
            PidRecord {
                pid: orphan.id(),
                label: "old".into(),
                program: "/bin/sleep".into(),
                started_at: 0,
            },
            PidRecord {
                pid: bystander.id(),
                label: "reused".into(),
                program: "claude".into(),
                started_at: 0,
            },
        ];
        std::fs::write(&pidfile, serde_json::to_vec(&records).unwrap()).unwrap();

        let (_sup, killed) = Supervisor::new(Some(pidfile));
        assert_eq!(killed, 1);
        assert!(orphan.wait().unwrap().signal().is_some(), "orphan killed");
        assert!(
            pid_alive(bystander.id()),
            "a pid now running another program is left alone"
        );
        bystander.kill().unwrap();
        let _ = bystander.wait();
    }

    #[tokio::test]
    async fn tracked_groups_are_killed_and_recorded() {
        let dir = std::env::temp_dir().join(format!("agent-sup-{}", unique_suffix()));
        let pidfile = dir.join("children.json");
        let (sup, _) = Supervisor::new(Some(pidfile.clone()));
        // Started outside the supervisor, in its own group (like a PTY).
        let mut cmd = std::process::Command::new("/bin/sleep");
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut external = cmd.arg("30").spawn().unwrap();

        let id = sup.track(external.id(), "shell", "/bin/sleep");
        assert_eq!(sup.list().len(), 1);
        let recorded: Vec<PidRecord> =
            serde_json::from_slice(&std::fs::read(&pidfile).unwrap()).unwrap();
        assert_eq!(recorded[0].pid, external.id());

        sup.kill(id).await;
        assert!(external.wait().unwrap().signal().is_some());
        sup.untrack(id);
        assert!(sup.list().is_empty());
    }

    #[tokio::test]
    async fn resource_usage_counts_supervised_groups() {
        let (sup, _) = Supervisor::new(None);
        assert!(
            sup.resource_usage().app_mb > 0,
            "this process has some memory"
        );
        assert_eq!(sup.resource_usage().agent_processes, 0);
        let child = sup.spawn(sh("sleep 30 & sleep 30")).unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            sup.resource_usage().agent_processes >= 2,
            "shell + its children in the group"
        );
        child.kill().await;
    }

    #[test]
    fn ring_buffer_keeps_newest_within_cap() {
        let mut rb = RingBuffer::new(10);
        for l in ["aaaa", "bbbb", "cccc"] {
            rb.push(l.into());
        }
        assert_eq!(rb.joined(), "bbbb\ncccc");
    }

    /// Unique temp-dir suffix. Not a timestamp: macOS clocks are
    /// microsecond-grained, so parallel tests could share a pidfile.
    fn unique_suffix() -> String {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    use std::os::unix::process::ExitStatusExt;
}
