//! Watch project roots and rescan after changes.
//!
//! Events are debounced and filtered so the indexer's own SQLite writes under
//! `.kite/` do not retrigger a scan. This is the engine-level watcher; the UI owns
//! starting and stopping it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::{CancelToken, IndexError, IndexOptions, IndexReport, Indexer};

/// A running watcher. Drop it to stop watching.
pub struct WatchHandle {
    /// Kept alive for the watcher thread; dropping it stops OS events.
    #[allow(dead_code)]
    watcher: RecommendedWatcher,
    stop: Arc<AtomicBool>,
}

impl Drop for WatchHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Watch roots and call `on_report` after each debounced change.
pub fn watch(
    indexer: Arc<Indexer>,
    org_id: String,
    roots: Vec<PathBuf>,
    options: IndexOptions,
    on_report: Box<dyn Fn(IndexReport) + Send>,
) -> Result<WatchHandle, IndexError> {
    let (tx, rx) = channel();
    let mut watcher = notify::recommended_watcher(move |event| {
        let _ = tx.send(event);
    })
    .map_err(|e| IndexError::Watch(e.to_string()))?;
    for root in &roots {
        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|e| IndexError::Watch(e.to_string()))?;
    }

    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    std::thread::spawn(move || {
        let mut pending = false;
        let mut changed_at = Instant::now();
        loop {
            if thread_stop.load(Ordering::Relaxed) {
                break;
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Ok(event)) => {
                    if event.paths.iter().any(|path| relevant(path)) {
                        pending = true;
                        changed_at = Instant::now();
                    }
                }
                Ok(Err(_)) => {}
                Err(RecvTimeoutError::Timeout) => {
                    if pending && changed_at.elapsed() >= Duration::from_millis(500) {
                        pending = false;
                        if let Ok(report) = indexer.scan(
                            &org_id,
                            &roots,
                            &options,
                            &mut |_| {},
                            &CancelToken::default(),
                        ) {
                            on_report(report);
                        }
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });

    Ok(WatchHandle { watcher, stop })
}

fn relevant(path: &Path) -> bool {
    let text = path.to_string_lossy();
    if text.contains("/.kite/") || text.contains("/.git/") || text.contains("/node_modules/") {
        return false;
    }
    !matches!(path.file_name().and_then(|n| n.to_str()), Some(".DS_Store"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn a_change_triggers_a_report() {
        let root = std::env::temp_dir().join(format!("codegraph-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["init", "-q", "-b", "main"])
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::write(root.join("a.ts"), "export const a = 1;\n").unwrap();

        let store =
            Arc::new(codegraph_store::SqliteStore::open(&root.join(".kite/db.sqlite3")).unwrap());
        let indexer = Arc::new(Indexer::new(store, codegraph_registry::Registry::tier1()));
        let (tx, rx) = channel();
        let _handle = watch(
            indexer,
            "org".into(),
            vec![root.clone()],
            IndexOptions::default(),
            Box::new(move |report| {
                let _ = tx.send(report);
            }),
        )
        .unwrap();

        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(root.join("b.ts"), "export const b = 2;\n").unwrap();
        let report = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("watch report");
        assert!(report.files_seen >= 2, "{report:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
