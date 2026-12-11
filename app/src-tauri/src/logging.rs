//! App-wide structured logs (plan/v2 M0: "structured logs with redaction,
//! Send logs").
//!
//! - One `tracing` subscriber for the whole process, so `tracing::…` calls
//!   in every linked engine (brain today, the org engine next) land in the
//!   same place. Before this, nothing was installed and those calls were
//!   dropped.
//! - JSON lines in the OS log dir (`~/Library/Logs/com.divyamverma.kite` on
//!   macOS), rotated daily, 7 files kept.
//! - Every line goes through [`crate::redact::redact`] before it reaches the
//!   disk, so tokens and passwords never get written, even by accident.
//! - Panics are logged before the default hook runs.
//! - "Create log bundle" joins the newest logs (max 5 MB) behind a header
//!   with version and OS, redacts the result again, and saves it locally.
//!   Nothing is uploaded: the user chooses where to send it (plan D10).

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use tauri::{AppHandle, Manager};
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::prelude::*;
use tracing_subscriber::EnvFilter;

use crate::redact::redact;

const LOG_PREFIX: &str = "kite";
const LOG_SUFFIX: &str = "log";
const KEEP_FILES: usize = 7;
const BUNDLE_MAX_BYTES: usize = 5 * 1024 * 1024;

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Install the global subscriber. Safe to call once at startup; a second
/// call (or a failure to open the log dir) is reported and ignored, so
/// logging problems never stop the app from starting.
pub fn init(app: &AppHandle) {
    let dir = match app.path().app_log_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("logging: no log dir: {e}");
            return;
        }
    };
    if let Err(e) = fs::create_dir_all(&dir) {
        eprintln!("logging: can't create {}: {e}", dir.display());
        return;
    }
    let appender = match RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_PREFIX)
        .filename_suffix(LOG_SUFFIX)
        .max_log_files(KEEP_FILES)
        .build(&dir)
    {
        Ok(a) => a,
        Err(e) => {
            eprintln!("logging: can't open log file: {e}");
            return;
        }
    };
    let _ = LOG_DIR.set(dir.clone());

    // KITE_LOG=debug (or any EnvFilter directive) overrides the default.
    let filter = EnvFilter::try_from_env("KITE_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let file_layer = tracing_subscriber::fmt::layer()
        .json()
        .with_current_span(false)
        .with_target(true)
        .with_writer(RedactingMakeWriter { inner: Arc::new(Mutex::new(appender)) });
    // Dev builds also print readable lines to stderr.
    let stderr_layer = cfg!(debug_assertions).then(|| {
        tracing_subscriber::fmt::layer().with_writer(|| RedactingLine::new(StderrSink))
    });
    if tracing_subscriber::registry().with(filter).with(file_layer).with(stderr_layer).try_init().is_err() {
        eprintln!("logging: a subscriber was already installed");
        return;
    }

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(target: "kite::panic", "{info}");
        default_hook(info);
    }));

    tracing::info!(
        version = %app.package_info().version,
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        "Kite started"
    );
}

// ─── Redacting writer ────────────────────────────────────────────────────────

/// `fmt` asks for one writer per event and drops it after the event is
/// written, so buffering until `Drop` gives us the whole line to redact.
struct RedactingMakeWriter {
    inner: Arc<Mutex<RollingFileAppender>>,
}

impl<'a> MakeWriter<'a> for RedactingMakeWriter {
    type Writer = RedactingLine<SharedAppender>;
    fn make_writer(&'a self) -> Self::Writer {
        RedactingLine::new(SharedAppender(self.inner.clone()))
    }
}

/// Where a finished, redacted line goes.
trait Sink {
    fn put(&mut self, bytes: &[u8]);
}

struct SharedAppender(Arc<Mutex<RollingFileAppender>>);
impl Sink for SharedAppender {
    fn put(&mut self, bytes: &[u8]) {
        if let Ok(mut a) = self.0.lock() {
            let _ = a.write_all(bytes);
        }
    }
}

struct StderrSink;
impl Sink for StderrSink {
    fn put(&mut self, bytes: &[u8]) {
        let _ = io::stderr().write_all(bytes);
    }
}

struct RedactingLine<S: Sink> {
    buf: Vec<u8>,
    sink: S,
}

impl<S: Sink> RedactingLine<S> {
    fn new(sink: S) -> Self {
        Self { buf: Vec::with_capacity(256), sink }
    }
}

impl<S: Sink> Write for RedactingLine<S> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<S: Sink> Drop for RedactingLine<S> {
    fn drop(&mut self) {
        if !self.buf.is_empty() {
            let line = redact(&String::from_utf8_lossy(&self.buf));
            self.sink.put(line.as_bytes());
        }
    }
}

// ─── Bundle ──────────────────────────────────────────────────────────────────

/// The newest log text that fits in `max_bytes`, oldest first, behind
/// `header`. Redacted as a whole as a second line of defence (older files
/// may predate a redaction rule).
fn build_bundle(dir: &Path, header: &str, max_bytes: usize) -> io::Result<String> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            name.starts_with(&format!("{LOG_PREFIX}.")) && name.ends_with(&format!(".{LOG_SUFFIX}"))
        })
        .collect();
    // Date-stamped names sort chronologically.
    files.sort();

    let mut chunks: Vec<String> = Vec::new();
    let mut budget = max_bytes;
    for path in files.iter().rev() {
        if budget == 0 {
            break;
        }
        let text = fs::read_to_string(path).unwrap_or_default();
        let text = if text.len() > budget {
            // Keep the newest part, starting at a line boundary.
            let cut = text.len() - budget;
            let start = text[cut..].find('\n').map_or(text.len(), |i| cut + i + 1);
            text[start..].to_string()
        } else {
            text
        };
        budget = budget.saturating_sub(text.len());
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        chunks.push(format!("===== {name} =====\n{text}"));
    }
    chunks.reverse();
    Ok(redact(&format!("{header}\n{}", chunks.join("\n"))))
}

// ─── Commands ────────────────────────────────────────────────────────────────

/// Frontend errors (window.onerror, unhandled rejections, error boundaries).
#[tauri::command]
pub fn rust_log_frontend(level: String, message: String, context: Option<String>) {
    let context = context.unwrap_or_default();
    match level.as_str() {
        "error" => tracing::error!(target: "kite::ui", context = %context, "{message}"),
        "warn" => tracing::warn!(target: "kite::ui", context = %context, "{message}"),
        _ => tracing::info!(target: "kite::ui", context = %context, "{message}"),
    }
}

/// Folder holding the log files, for "Open logs folder".
#[tauri::command]
pub fn rust_logs_dir() -> Result<String, String> {
    LOG_DIR.get().map(|d| d.display().to_string()).ok_or_else(|| "Logging is not running".into())
}

/// Write a redacted log bundle and return its path.
#[tauri::command]
pub fn rust_logs_bundle(app: AppHandle) -> Result<String, String> {
    let dir = LOG_DIR.get().ok_or("Logging is not running")?;
    let now = chrono::Local::now();
    let header = format!(
        "Kite log bundle\nversion: {}\nos: {} {}\ncreated: {}\n",
        app.package_info().version,
        std::env::consts::OS,
        std::env::consts::ARCH,
        now.to_rfc3339(),
    );
    let text = build_bundle(dir, &header, BUNDLE_MAX_BYTES).map_err(|e| format!("Couldn't read logs: {e}"))?;
    let out_dir = dir.join("bundles");
    fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let path = out_dir.join(format!("kite-logs-{}.txt", now.format("%Y%m%d-%H%M%S")));
    crate::atomic_write::write_atomic(&path, text.as_bytes()).map_err(|e| format!("Couldn't save bundle: {e}"))?;
    tracing::info!(path = %path.display(), bytes = text.len(), "log bundle created");
    Ok(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct VecSink(Arc<Mutex<Vec<u8>>>);
    impl Sink for VecSink {
        fn put(&mut self, bytes: &[u8]) {
            self.0.lock().unwrap().extend_from_slice(bytes);
        }
    }

    #[test]
    fn lines_are_redacted_before_they_reach_the_sink() {
        let out = Arc::new(Mutex::new(Vec::new()));
        {
            let mut w = RedactingLine::new(VecSink(out.clone()));
            write!(w, r#"{{"message":"login","password":"hunter2"}}"#).unwrap();
            writeln!(w).unwrap();
        }
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn bundle_keeps_newest_logs_within_budget_and_redacts() {
        let dir = std::env::temp_dir().join(format!("kite-logs-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("kite.2026-10-27.log"), "old line 1\nold line 2\n").unwrap();
        fs::write(dir.join("kite.2026-10-28.log"), "mid token=abc123\n").unwrap();
        fs::write(dir.join("kite.2026-10-29.log"), "new line\n").unwrap();
        fs::write(dir.join("unrelated.txt"), "ignore me\n").unwrap();

        let all = build_bundle(&dir, "HEADER", 1_000_000).unwrap();
        assert!(all.starts_with("HEADER\n"));
        let (a, b, c) = (all.find("old line 1").unwrap(), all.find("mid").unwrap(), all.find("new line").unwrap());
        assert!(a < b && b < c, "files must be in date order:\n{all}");
        assert!(!all.contains("abc123") && !all.contains("ignore me"), "{all}");

        let small = build_bundle(&dir, "H", 12).unwrap();
        assert!(small.contains("new line") && !small.contains("old line"), "{small}");
        fs::remove_dir_all(dir).unwrap();
    }
}
