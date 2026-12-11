//! Minimal read-only git queries for the editor header: the current branch
//! and whether a folder is a repository. Writes stay in the save path; this
//! module never changes the checkout.

use std::path::Path;
use std::process::Command;

use org_core::worktree::{parse_status, FileChange};

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The current branch, or `None` for a detached HEAD / non-repository.
pub fn branch(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).filter(|b| b != "HEAD")
}

/// Is `dir` inside a git work tree?
pub fn is_repo(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--is-inside-work-tree"]).as_deref() == Some("true")
}

/// Changed files in a work tree (empty for a non-repository or clean tree).
pub fn status(dir: &Path) -> Vec<FileChange> {
    git(dir, &["status", "--porcelain=v1"])
        .map(|text| parse_status(&text))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_folder_is_not_a_repository() {
        let dir = std::env::temp_dir().join(format!("kite-editor-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_repo(&dir));
        assert!(branch(&dir).is_none());
        assert!(status(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
