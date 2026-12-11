//! Read-only view of a task's worktree for the Board
//! (`workspaces/files-git`): what changed (git status), one folder at a time,
//! and a text preview of a file. Every path is checked twice: by
//! `org_core::worktree::safe_relative` (no `..`, no absolute paths, no
//! `.git`) and by resolving it and requiring it to stay under the worktree
//! root, so a symlink can't point a read outside. Nothing here writes.

use std::path::{Path, PathBuf};
use std::process::Command;

use org_core::worktree::{self, FileChange, FileStatus, MAX_ENTRIES, PREVIEW_BYTES};
use org_core::{Id, OrgError, Result};
use serde::Serialize;

use crate::Engine;

/// A task worktree's branch and changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeStatus {
    /// Absolute path of the worktree.
    pub root: String,
    pub branch: Option<String>,
    pub changes: Vec<FileChange>,
}

/// One entry of a folder listing.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeEntry {
    pub name: String,
    /// Relative to the worktree root.
    pub path: String,
    pub is_dir: bool,
    /// Set when the file (or something inside the folder) changed.
    pub status: Option<FileStatus>,
}

/// A file's preview.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeFile {
    pub path: String,
    pub size: u64,
    /// `None` for a binary file.
    pub text: Option<String>,
    /// Cut at `PREVIEW_BYTES`.
    pub truncated: bool,
}

/// Repository worktrees under a multi-repository task folder.
fn workspace_repos(root: &Path) -> Option<Vec<(String, PathBuf)>> {
    let text = std::fs::read_to_string(root.join(crate::git::WORKSPACE_MANIFEST)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let mut out = Vec::new();
    for repo in value["repos"].as_array()? {
        let name = repo["name"].as_str()?.to_string();
        let worktree = PathBuf::from(repo["worktree"].as_str()?);
        out.push((name, worktree));
    }
    Some(out)
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// `rel` inside `root`, resolved, refused if it leaves the worktree.
fn inside(root: &Path, rel: &str) -> Result<PathBuf> {
    if !worktree::safe_relative(rel) {
        return Err(OrgError::invalid(
            "That path isn't inside the task's worktree",
        ));
    }
    let base = root
        .canonicalize()
        .map_err(|_| OrgError::not_found("The task's worktree"))?;
    let rel = rel.trim_start_matches("./");
    let path = if rel.is_empty() {
        base.clone()
    } else {
        base.join(rel)
    };
    let resolved = path
        .canonicalize()
        .map_err(|_| OrgError::not_found(format!("`{rel}`")))?;
    if !resolved.starts_with(&base) {
        return Err(OrgError::invalid(
            "That path leads outside the task's worktree",
        ));
    }
    Ok(resolved)
}

impl Engine {
    fn worktree_root(&self, task_id: &Id) -> Result<PathBuf> {
        let task = self.store.task(task_id)?;
        let dir = task
            .worktree_path
            .ok_or_else(|| OrgError::invalid("This task hasn't started in a worktree yet"))?;
        let dir = PathBuf::from(dir);
        if !dir.is_dir() {
            return Err(OrgError::not_found(
                "The task's worktree (it was merged or discarded)",
            ));
        }
        Ok(dir)
    }

    /// The worktree's branch and changed files (git status, untracked folders collapsed).
    pub fn worktree_status(&self, task_id: &Id) -> Result<WorktreeStatus> {
        let root = self.worktree_root(task_id)?;
        if let Some(repos) = workspace_repos(&root) {
            let mut changes = Vec::new();
            for (name, dir) in repos {
                if let Some(status) = git(&dir, &["status", "--porcelain=v1"]) {
                    let mut parsed = worktree::parse_status(&status);
                    for change in &mut parsed {
                        change.path = format!("{name}/{}", change.path);
                    }
                    changes.extend(parsed);
                }
            }
            return Ok(WorktreeStatus {
                root: root.display().to_string(),
                branch: None,
                changes,
            });
        }
        let changes = git(&root, &["status", "--porcelain=v1"])
            .map(|s| worktree::parse_status(&s))
            .unwrap_or_default();
        Ok(WorktreeStatus {
            root: root.display().to_string(),
            branch: git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]),
            changes,
        })
    }

    /// One folder of the worktree (`""` = root): folders first, then files, by
    /// name; `.git`, a `.kite` left by an older Kite, and the workspace manifest
    /// are left out. Capped at `MAX_ENTRIES`.
    pub fn worktree_dir(&self, task_id: &Id, dir: &str) -> Result<Vec<WorktreeEntry>> {
        let root = self.worktree_root(task_id)?;
        let path = inside(&root, dir)?;
        let changes = self.worktree_status(task_id)?.changes;
        let prefix = dir.trim_start_matches("./").trim_end_matches('/');
        let mut out = Vec::new();
        for entry in std::fs::read_dir(&path)
            .map_err(|e| OrgError::storage(e.to_string()))?
            .flatten()
            .take(MAX_ENTRIES * 2)
        {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" || name == ".kite" || name == crate::git::WORKSPACE_MANIFEST {
                continue;
            }
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let status = changes
                .iter()
                .find(|c| {
                    c.path == rel
                        || c.path.trim_end_matches('/') == rel
                        || (is_dir && c.path.starts_with(&format!("{rel}/")))
                })
                .map(|c| {
                    if is_dir && c.path.trim_end_matches('/') != rel {
                        FileStatus::Modified
                    } else {
                        c.status
                    }
                });
            out.push(WorktreeEntry {
                name,
                path: rel,
                is_dir,
                status,
            });
        }
        out.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out.truncate(MAX_ENTRIES);
        Ok(out)
    }

    /// A text preview of one file (first `PREVIEW_BYTES`); binary files have no text.
    pub fn worktree_file(&self, task_id: &Id, path: &str) -> Result<WorktreeFile> {
        let root = self.worktree_root(task_id)?;
        let file = inside(&root, path)?;
        if !file.is_file() {
            return Err(OrgError::invalid(format!("`{path}` is a folder")));
        }
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut bytes = Vec::new();
        use std::io::Read;
        std::fs::File::open(&file)
            .and_then(|f| f.take(PREVIEW_BYTES as u64).read_to_end(&mut bytes))
            .map_err(|e| OrgError::storage(e.to_string()))?;
        let text = (!bytes.contains(&0)).then(|| String::from_utf8_lossy(&bytes).to_string());
        Ok(WorktreeFile {
            path: path.to_string(),
            size,
            text,
            truncated: size > PREVIEW_BYTES as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_must_stay_inside_even_through_symlinks() {
        let dir = std::env::temp_dir().join(format!("kite-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "fn a() {}").unwrap();
        std::os::unix::fs::symlink("/etc", dir.join("escape")).unwrap();
        assert!(inside(&dir, "src/a.rs").is_ok());
        assert!(inside(&dir, "").is_ok());
        assert!(
            inside(&dir, "escape/hosts").is_err(),
            "a symlink out is refused"
        );
        assert!(inside(&dir, "../x").is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
