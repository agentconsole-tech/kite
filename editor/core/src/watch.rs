//! Recursive file watching for the editor window.
//!
//! One watcher per root; events are debounced (150 ms per path) and filtered
//! (`.git`, `node_modules`, `target`, `dist`, `.kite`, our own save temp files)
//! before a plain [`FsEvent`] reaches the Tauri layer. The webview never sees
//! absolute paths: `path` is relative to the root.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// One debounced change under a root.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FsEvent {
    /// `created`, `changed`, `deleted` or `renamed`.
    pub kind: String,
    /// Relative to the watched root.
    pub path: String,
}

/// Keep this alive: dropping it stops the watcher.
pub struct WatchHandle {
    _watcher: RecommendedWatcher,
}

/// Is this a path the editor should not react to?
pub fn ignored(path: &Path) -> bool {
    path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some(".git" | "node_modules" | "target" | "dist" | ".kite")
        )
    }) || path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.contains(".kite-tmp-"))
}

/// Watch `root` recursively. `on_event` runs on the watcher's thread.
pub fn watch(
    root: &Path,
    on_event: impl Fn(FsEvent) + Send + 'static,
) -> org_core::Result<WatchHandle> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let seen: Arc<Mutex<HashMap<PathBuf, Instant>>> = Arc::new(Mutex::new(HashMap::new()));
    let base = root.clone();
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let Ok(event) = result else {
            return;
        };
        let kind = match event.kind {
            EventKind::Create(_) => "created",
            EventKind::Remove(_) => "deleted",
            EventKind::Modify(ModifyKind::Name(_)) => "renamed",
            _ => "changed",
        };
        for path in event.paths {
            if ignored(&path) {
                continue;
            }
            let Ok(relative) = path.strip_prefix(&base) else {
                continue;
            };
            let relative = relative.to_path_buf();
            let now = Instant::now();
            {
                let mut seen = seen.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(last) = seen.insert(relative.clone(), now) {
                    if now.duration_since(last) < Duration::from_millis(150) {
                        continue;
                    }
                }
                if seen.len() > 512 {
                    seen.clear();
                }
            }
            on_event(FsEvent {
                kind: kind.to_string(),
                path: relative.to_string_lossy().replace('\\', "/"),
            });
        }
    })
    .map_err(|e| org_core::OrgError::storage(e.to_string()))?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|e| org_core::OrgError::storage(e.to_string()))?;
    Ok(WatchHandle { _watcher: watcher })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_folders_and_temp_files_are_ignored() {
        for path in [
            "/repo/.git/config",
            "/repo/node_modules/x.js",
            "/repo/target/debug/x",
            "/repo/dist/x.js",
            "/repo/.kite/x",
            "/repo/.a.rs.kite-tmp-123",
        ] {
            assert!(ignored(Path::new(path)), "{path}");
        }
        assert!(!ignored(Path::new("/repo/src/main.rs")));
    }
}
