//! Where Kite keeps each repository's own state, outside the checkout.
//!
//! A repository is keyed by its absolute path, the way Claude Code names its
//! project folders: `/Users/me/code/app` becomes `-Users-me-code-app`. Under
//! that folder:
//!
//! ```text
//! <app data>/org/repos/-Users-me-code-app/
//!   map.json          the Map scan (agent-map)
//!   worktrees/KIT-1/  a task's git worktree
//! ```
//!
//! Nothing here is ever written into the repository, so a scan or a run can't
//! leave a `.kite/` folder in the founder's working tree and `git status` stays
//! clean even where `.gitignore` doesn't mention Kite.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// `<app data>/org/repos`: one folder per repository Kite has seen.
pub fn repos_root(org_dir: &Path) -> PathBuf {
    org_dir.join("repos")
}

/// `/Users/me/code/app` → `-Users-me-code-app`.
///
/// Separators (and a Windows drive's colon) become `-`, so the folder name is
/// safe on every filesystem. Two paths that differ only where a `-` already was
/// would share a folder; [`state_dir`] canonicalizes first so a symlink doesn't
/// create a second one.
pub fn encode_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if std::path::is_separator(c) || c == ':' {
            out.push('-');
        } else {
            out.push(c);
        }
    }
    out
}

/// One repository's state folder: `<repos root>/<encoded path>`.
pub fn state_dir(repos_root: &Path, repo: &Path) -> PathBuf {
    let key = std::fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
    repos_root.join(encode_path(&key))
}

/// `<state dir>/map.json`: the Map scan for a repository.
pub fn map_file(repos_root: &Path, repo: &Path) -> PathBuf {
    state_dir(repos_root, repo).join(agent_map::MAP_FILE)
}

/// One local folder Kite keeps checkouts in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFolder {
    /// `repos`, `workspaces` or `team-workspaces`.
    pub name: String,
    pub path: String,
    pub exists: bool,
    pub bytes: u64,
    pub size: String,
}

/// The local workspace files under `<app data>/org`, for Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceReport {
    pub folders: Vec<WorkspaceFolder>,
    pub bytes: u64,
    pub size: String,
    /// Tasks whose stored worktree path points into one of these folders.
    pub tasks: usize,
}

/// What cleaning removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceClean {
    pub bytes: u64,
    pub size: String,
    /// Folders that existed and were removed.
    pub folders: usize,
    /// Task worktree paths forgotten, so the next run starts fresh.
    pub tasks: usize,
}

/// The folders Kite makes for local checkouts under `<app data>/org`.
///
/// `repos` holds each repository's Map file and task worktrees, `workspaces`
/// the folders for tasks with no repository, and `team-workspaces` the folders
/// for runs on this Mac's team runner.
pub fn workspace_dirs(org_dir: &Path) -> Vec<PathBuf> {
    ["repos", "workspaces", "team-workspaces"]
        .into_iter()
        .map(|name| org_dir.join(name))
        .collect()
}

/// Sizes each workspace folder and counts what would be cleaned.
pub fn workspace_report(dirs: &[PathBuf], tasks: usize) -> WorkspaceReport {
    let folders: Vec<WorkspaceFolder> = dirs
        .iter()
        .map(|path| {
            let bytes = path_size(path);
            WorkspaceFolder {
                name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into())
                    .unwrap_or_default(),
                path: path.display().to_string(),
                exists: path.exists(),
                bytes,
                size: org_core::doctor::human_bytes(bytes),
            }
        })
        .collect();
    let bytes = folders.iter().map(|f| f.bytes).sum();
    WorkspaceReport {
        folders,
        bytes,
        size: org_core::doctor::human_bytes(bytes),
        tasks,
    }
}

/// Delete every workspace folder. Returns bytes freed and how many existed.
pub fn clean(dirs: &[PathBuf]) -> Result<(u64, usize), String> {
    let mut bytes = 0;
    let mut removed = 0;
    for dir in dirs {
        if !dir.exists() {
            continue;
        }
        bytes += path_size(dir);
        std::fs::remove_dir_all(dir)
            .map_err(|e| format!("Couldn't remove {}: {e}", dir.display()))?;
        removed += 1;
    }
    Ok((bytes, removed))
}

fn path_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(path)
            .map(|entries| entries.flatten().map(|e| path_size(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repo_path_becomes_one_flat_folder_name() {
        assert_eq!(
            encode_path(Path::new("/Users/me/code/app")),
            "-Users-me-code-app"
        );
        #[cfg(windows)]
        assert_eq!(
            encode_path(Path::new(r"C:\code\app")),
            "C--code-app"
        );
    }

    #[test]
    fn state_lives_under_the_repos_root() {
        let root = Path::new("/tmp/kite/repos");
        let dir = state_dir(root, Path::new("/Users/me/code/app"));
        assert_eq!(dir, root.join("-Users-me-code-app"));
        assert_eq!(
            map_file(root, Path::new("/Users/me/code/app")),
            dir.join("map.json")
        );
    }

    #[test]
    fn cleaning_removes_every_workspace_folder_and_reports_the_size() {
        let org = std::env::temp_dir().join(format!("kite-repo-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&org);
        let dirs = workspace_dirs(&org);
        std::fs::create_dir_all(&dirs[0]).unwrap();
        std::fs::write(dirs[0].join("map.json"), "{}").unwrap();
        std::fs::create_dir_all(&dirs[1]).unwrap();
        std::fs::write(dirs[1].join("notes.txt"), "hi").unwrap();

        let report = workspace_report(&dirs, 2);
        assert_eq!(report.tasks, 2);
        assert!(report.bytes > 0);
        assert_eq!(report.folders.iter().filter(|f| f.exists).count(), 2);

        let (bytes, removed) = clean(&dirs).unwrap();
        assert_eq!(removed, 2);
        assert_eq!(bytes, report.bytes);
        assert!(dirs.iter().all(|d| !d.exists()));
        assert_eq!(workspace_report(&dirs, 0).bytes, 0);
        let _ = std::fs::remove_dir_all(&org);
    }
}
