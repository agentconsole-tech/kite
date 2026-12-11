//! Reading a task's worktree from the Board (`workspaces/files-git`: tree,
//! status, file view). Pure parts: parsing
//! `git status --porcelain=v1` and the path rule that keeps every read inside
//! the worktree. `org-engine::worktree` runs git and reads files.

use serde::{Deserialize, Serialize};

/// Largest file the preview shows, in bytes; bigger files are cut there.
pub const PREVIEW_BYTES: usize = 256 * 1024;
/// Most entries one folder listing returns.
pub const MAX_ENTRIES: usize = 500;

str_enum!(
    /// How a file differs from the task's base.
    FileStatus {
        Modified => "modified",
        Added => "added",
        Deleted => "deleted",
        Renamed => "renamed",
        Untracked => "untracked",
    }
);

/// One changed file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    /// Path relative to the worktree root (the new path for a rename).
    pub path: String,
    pub status: FileStatus,
}

/// Parses `git status --porcelain=v1` output. Unknown codes are skipped.
pub fn parse_status(porcelain: &str) -> Vec<FileChange> {
    let mut out = Vec::new();
    for line in porcelain.lines() {
        if line.len() < 4 {
            continue;
        }
        let (code, rest) = line.split_at(2);
        let path = rest.trim_start();
        let path = path
            .rsplit(" -> ")
            .next()
            .unwrap_or(path)
            .trim_matches('"')
            .to_string();
        let status = match code {
            "??" => FileStatus::Untracked,
            c if c.contains('R') => FileStatus::Renamed,
            c if c.contains('D') => FileStatus::Deleted,
            c if c.contains('A') => FileStatus::Added,
            c if c.contains('M') || c.contains('T') => FileStatus::Modified,
            _ => continue,
        };
        out.push(FileChange { path, status });
    }
    out
}

/// A relative path the Board may read: not empty-absolute, no `..`, no
/// `.git` internals. `""` means the worktree root.
pub fn safe_relative(path: &str) -> bool {
    let p = path.trim_start_matches("./");
    !p.starts_with('/')
        && !p.contains('\\')
        && p.split('/').all(|part| part != ".." && part != ".git")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_codes_map_to_statuses() {
        let out = parse_status(
            " M src/lib.rs\nA  docs/new.md\n D old.txt\nR  a.rs -> b.rs\n?? scratch/\nXY weird\n",
        );
        let got: Vec<(&str, FileStatus)> =
            out.iter().map(|c| (c.path.as_str(), c.status)).collect();
        assert_eq!(
            got,
            [
                ("src/lib.rs", FileStatus::Modified),
                ("docs/new.md", FileStatus::Added),
                ("old.txt", FileStatus::Deleted),
                ("b.rs", FileStatus::Renamed),
                ("scratch/", FileStatus::Untracked),
            ]
        );
    }

    #[test]
    fn only_paths_inside_the_worktree_are_readable() {
        for ok in ["", "src/lib.rs", "./README.md", "a/b/c"] {
            assert!(safe_relative(ok), "{ok}");
        }
        for bad in [
            "/etc/passwd",
            "../secret",
            "src/../../x",
            ".git/config",
            "a\\b",
        ] {
            assert!(!safe_relative(bad), "{bad}");
        }
    }
}
