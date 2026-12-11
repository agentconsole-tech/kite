//! # agent-terminal
//!
//! Real shells for the Agents page's terminal pane (PLAN 2.f / AG-16):
//! one pseudo-terminal per chat, running the user's login shell in the
//! chat's project folder, so they can run `npm test` while the agent works.
//!
//! - **PTY via `portable-pty`** (WezTerm's library). A PTY, not pipes: shells,
//!   prompts, colors, `vim`, `htop` and Ctrl-C all need a real terminal.
//! - **Supervised.** The PTY child is started with `setsid`, so its pid is
//!   its process-group id; it's registered with `agent-supervisor` via
//!   `track`, which kills it with Kite and cleans it up after a crash.
//! - **Blocking I/O on plain threads.** `portable-pty`'s reader/writer are
//!   `std::io`; one reader thread and one waiter thread per terminal is
//!   cheaper and simpler than bridging them into Tokio.
//! - **UTF-8 safe streaming.** Output is decoded with a carry-over buffer
//!   ([`Utf8Stream`]) so a multi-byte character split across two reads
//!   never turns into `�`.
//! - **Scrollback lives here** (last [`SCROLLBACK_BYTES`]), so the pane can
//!   be closed or another tab focused and the screen comes back on reopen.
//!   The UI is display-only.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use agent_supervisor::Supervisor;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;

/// Output kept per terminal for replay when the pane is re-opened.
pub const SCROLLBACK_BYTES: usize = 256 * 1024;

/// Read chunk size from the PTY.
const READ_CHUNK: usize = 8192;

/// Where terminal output goes (the app emits Tauri events).
pub trait TerminalSink: Send + Sync + 'static {
    /// New output for terminal `id` (decoded UTF-8, may contain ANSI escapes).
    fn output(&self, id: &str, data: &str);
    /// The shell exited (`code` when known).
    fn exited(&self, id: &str, code: Option<u32>);
}

/// What to run in the PTY.
#[derive(Debug, Clone)]
pub struct ShellSpec {
    pub program: String,
    pub args: Vec<String>,
    /// Extra environment on top of the app's (e.g. `CLAUDE_CONFIG_DIR` for
    /// an account's login sheet).
    pub env: Vec<(String, String)>,
}

impl ShellSpec {
    /// The user's login shell (`$SHELL -l`, zsh by default), so `PATH`
    /// and prompt match their own terminal.
    pub fn login() -> Self {
        ShellSpec {
            program: std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()),
            args: vec!["-l".into()],
            env: vec![],
        }
    }
}

/// Returned by [`TerminalManager::open`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenedTerminal {
    /// True if a new shell was started; false if it was already running.
    pub created: bool,
    /// Everything recent the shell printed, to redraw the screen.
    pub scrollback: String,
}

struct Term {
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    supervisor_id: u64,
    scrollback: Arc<Mutex<Scrollback>>,
}

/// All open terminals, keyed by the UI's id (the chat id).
pub struct TerminalManager {
    supervisor: Supervisor,
    sink: Arc<dyn TerminalSink>,
    terms: Arc<Mutex<HashMap<String, Term>>>,
}

impl TerminalManager {
    pub fn new(supervisor: Supervisor, sink: Arc<dyn TerminalSink>) -> Self {
        TerminalManager {
            supervisor,
            sink,
            terms: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Open terminal `id` in `cwd` (or reattach if it's already running:
    /// just resize and hand back the scrollback).
    pub fn open(
        &self,
        id: &str,
        cwd: &Path,
        shell: &ShellSpec,
        cols: u16,
        rows: u16,
    ) -> Result<OpenedTerminal, String> {
        let size = pty_size(cols, rows);
        // Hold the map from the check through the insert: two concurrent
        // opens for the same id (two Tauri commands) must not both spawn a
        // shell, or the second would overwrite and leak the first.
        let mut terms = self.terms.lock().unwrap();
        if let Some(term) = terms.get(id) {
            let _ = term.master.resize(size);
            return Ok(OpenedTerminal {
                created: false,
                scrollback: term.scrollback.lock().unwrap().text.clone(),
            });
        }

        let pair = native_pty_system()
            .openpty(size)
            .map_err(|e| format!("Couldn't open a terminal: {e}"))?;
        let mut cmd = CommandBuilder::new(&shell.program);
        cmd.args(&shell.args);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (k, v) in &shell.env {
            cmd.env(k, v);
        }
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("Couldn't start {}: {e}", shell.program))?;
        // The child holds its own copy of the slave side; ours must close
        // or the reader never sees EOF when the shell exits.
        drop(pair.slave);

        let pid = child.process_id().ok_or("The shell exited immediately")?;
        let supervisor_id = self
            .supervisor
            .track(pid, &format!("terminal · {id}"), &shell.program);
        let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let scrollback = Arc::new(Mutex::new(Scrollback::new(SCROLLBACK_BYTES)));

        terms.insert(
            id.to_string(),
            Term {
                writer,
                master: pair.master,
                supervisor_id,
                scrollback: scrollback.clone(),
            },
        );
        // Released before the reader/waiter threads start: they take it.
        drop(terms);

        // Reader: PTY bytes → UTF-8 → scrollback + sink.
        {
            let (id, sink) = (id.to_string(), self.sink.clone());
            std::thread::spawn(move || {
                let mut reader = reader;
                let mut buf = [0u8; READ_CHUNK];
                let mut utf8 = Utf8Stream::default();
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let text = utf8.decode(&buf[..n]);
                            if !text.is_empty() {
                                scrollback.lock().unwrap().push(&text);
                                sink.output(&id, &text);
                            }
                        }
                    }
                }
            });
        }

        // Waiter: report the exit and forget the terminal.
        {
            let (id, sink, terms, sup) = (
                id.to_string(),
                self.sink.clone(),
                self.terms.clone(),
                self.supervisor.clone(),
            );
            std::thread::spawn(move || {
                let code = child.wait().ok().map(|s| s.exit_code());
                {
                    let mut terms = terms.lock().unwrap();
                    // Only remove the entry if it's still *this* shell (not
                    // a newer one opened under the same id after a close).
                    if terms
                        .get(&id)
                        .is_some_and(|t| t.supervisor_id == supervisor_id)
                    {
                        terms.remove(&id);
                    }
                }
                sup.untrack(supervisor_id);
                sink.exited(&id, code);
            });
        }

        Ok(OpenedTerminal {
            created: true,
            scrollback: String::new(),
        })
    }

    /// Send keystrokes / pasted text to the shell.
    pub fn write(&self, id: &str, data: &str) -> Result<(), String> {
        let mut terms = self.terms.lock().unwrap();
        let term = terms.get_mut(id).ok_or("That terminal isn't running")?;
        term.writer
            .write_all(data.as_bytes())
            .and_then(|_| term.writer.flush())
            .map_err(|e| e.to_string())
    }

    /// The pane was resized (in character cells).
    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<(), String> {
        let terms = self.terms.lock().unwrap();
        let term = terms.get(id).ok_or("That terminal isn't running")?;
        term.master
            .resize(pty_size(cols, rows))
            .map_err(|e| e.to_string())
    }

    pub fn is_open(&self, id: &str) -> bool {
        self.terms.lock().unwrap().contains_key(id)
    }

    /// Kill the shell and everything it started. The waiter thread then
    /// reports `exited`. No-op if it isn't running.
    pub async fn close(&self, id: &str) {
        let target = self.terms.lock().unwrap().get(id).map(|t| t.supervisor_id);
        if let Some(sup_id) = target {
            self.supervisor.kill(sup_id).await;
        }
    }
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(2),
        cols: cols.max(10),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Incremental UTF-8 decoder: holds back an incomplete trailing sequence
/// until the next chunk completes it; truly invalid bytes become `�`.
#[derive(Default)]
struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    fn decode(&mut self, chunk: &[u8]) -> String {
        self.pending.extend_from_slice(chunk);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(s) => {
                    out.push_str(s);
                    self.pending.clear();
                    return out;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    out.push_str(std::str::from_utf8(&self.pending[..valid]).unwrap());
                    match e.error_len() {
                        // Incomplete sequence at the end: keep it for later.
                        None => {
                            self.pending.drain(..valid);
                            return out;
                        }
                        // Invalid bytes: replace and keep going.
                        Some(bad) => {
                            out.push('\u{FFFD}');
                            self.pending.drain(..valid + bad);
                        }
                    }
                }
            }
        }
    }
}

/// Newest output within a byte cap, trimmed at char boundaries.
struct Scrollback {
    text: String,
    cap: usize,
}

impl Scrollback {
    fn new(cap: usize) -> Self {
        Scrollback {
            text: String::new(),
            cap,
        }
    }

    fn push(&mut self, s: &str) {
        self.text.push_str(s);
        if self.text.len() > self.cap {
            let mut cut = self.text.len() - self.cap;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Collect {
        out: Mutex<String>,
        exits: Mutex<Vec<(String, Option<u32>)>>,
    }

    impl TerminalSink for Collect {
        fn output(&self, _id: &str, data: &str) {
            self.out.lock().unwrap().push_str(data);
        }
        fn exited(&self, id: &str, code: Option<u32>) {
            self.exits.lock().unwrap().push((id.into(), code));
        }
    }

    fn sh() -> ShellSpec {
        ShellSpec {
            program: "/bin/sh".into(),
            args: vec![],
            env: vec![("KITE_TEST".into(), "env-ok".into())],
        }
    }

    fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn utf8_split_across_reads_is_reassembled() {
        let mut d = Utf8Stream::default();
        let bytes = "héllo ✓".as_bytes();
        let (a, b) = bytes.split_at(2); // splits the 2-byte 'é'
        assert_eq!(d.decode(a), "h");
        assert_eq!(d.decode(b), "éllo ✓");
        assert_eq!(d.decode(&[0xff, b'x']), "\u{FFFD}x");
    }

    #[test]
    fn scrollback_keeps_the_tail_on_char_boundaries() {
        let mut s = Scrollback::new(5);
        s.push("abc");
        s.push("déf");
        assert!(s.text.len() <= 6 && s.text.ends_with("déf"), "{}", s.text);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn shell_runs_in_cwd_echoes_resizes_and_reattaches() {
        let dir = std::env::temp_dir().join(format!("agent-term-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sink = Arc::new(Collect::default());
        let (sup, _) = Supervisor::new(None);
        let tm = TerminalManager::new(sup.clone(), sink.clone());

        let opened = tm.open("chat-1", &dir, &sh(), 80, 24).unwrap();
        assert!(opened.created);
        assert_eq!(sup.list().len(), 1, "shell is supervised");

        tm.write("chat-1", "pwd; echo kite-$((40+2)) $KITE_TEST\n")
            .unwrap();
        wait_for("echo output", || {
            sink.out.lock().unwrap().contains("kite-42 env-ok")
        });
        let canon = std::fs::canonicalize(&dir).unwrap();
        assert!(
            sink.out.lock().unwrap().contains(canon.to_str().unwrap()),
            "runs in the project folder"
        );

        tm.resize("chat-1", 120, 40).unwrap();
        tm.write("chat-1", "stty size\n").unwrap();
        wait_for("new size", || sink.out.lock().unwrap().contains("40 120"));

        // Reattach: same shell, scrollback replayed.
        let again = tm.open("chat-1", &dir, &sh(), 120, 40).unwrap();
        assert!(!again.created);
        assert!(again.scrollback.contains("kite-42"));

        tm.close("chat-1").await;
        wait_for("exit event", || !sink.exits.lock().unwrap().is_empty());
        wait_for("forgotten", || !tm.is_open("chat-1"));
        assert!(sup.list().is_empty(), "untracked after exit");
        assert!(tm.write("chat-1", "x").is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn concurrent_opens_start_one_shell() {
        let dir = std::env::temp_dir().join(format!("agent-term-once-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sink = Arc::new(Collect::default());
        let (sup, _) = Supervisor::new(None);
        let tm = Arc::new(TerminalManager::new(sup.clone(), sink));

        // Eight panes asking for the same id at the same instant.
        let created = {
            let barrier = Arc::new(std::sync::Barrier::new(8));
            std::thread::scope(|scope| {
                let handles: Vec<_> = (0..8)
                    .map(|_| {
                        let (tm, dir, barrier) = (tm.clone(), dir.clone(), barrier.clone());
                        scope.spawn(move || {
                            barrier.wait();
                            tm.open("same", &dir, &sh(), 80, 24)
                                .expect("open succeeds")
                                .created
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .filter_map(|h| h.join().unwrap().then_some(()))
                    .count()
            })
        };
        assert_eq!(created, 1, "exactly one shell was started");
        assert_eq!(sup.list().len(), 1, "the others reattached to it");

        tm.close("same").await;
        wait_for("forgotten", || !tm.is_open("same"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn typing_exit_reports_the_code() {
        let sink = Arc::new(Collect::default());
        let (sup, _) = Supervisor::new(None);
        let tm = TerminalManager::new(sup, sink.clone());
        tm.open("t", Path::new("/"), &sh(), 80, 24).unwrap();
        tm.write("t", "exit 7\n").unwrap();
        wait_for("exit", || !sink.exits.lock().unwrap().is_empty());
        assert_eq!(sink.exits.lock().unwrap()[0], ("t".to_string(), Some(7)));
    }
}
