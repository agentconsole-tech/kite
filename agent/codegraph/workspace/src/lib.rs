//! # codegraph-workspace
//!
//! Find the repositories inside a folder. A Kite project may point at an umbrella
//! folder like `cosmicfusion`, which contains several independent git repositories.
//! The indexer scans each repository separately, and the org engine creates one
//! worktree per repository for a task.
//!
//! Discovery is a plain filesystem walk: it deliberately does **not** apply the
//! umbrella's `.gitignore`, because that file often hides the nested repositories
//! (`bitbucket/`, `wordpress/`). Each repository is walked with its own ignore rules
//! later, by the indexer.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// A repository found under a project path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repo {
    /// Stable, filesystem-safe name (for worktree folders).
    pub name: String,
    /// Absolute repository root.
    pub root: PathBuf,
    /// Path relative to the project root (`"."` for the root itself).
    pub relative: String,
    /// True when this is the project root itself.
    pub is_root: bool,
}

/// Directories that never contain a repository we should scan.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "bin",
    "obj",
    "coverage",
    "logs",
    "tmp",
    "vendor",
    "venv",
    ".venv",
    "__pycache__",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".parcel-cache",
    ".cache",
    ".cargo",
    ".bundle",
    ".gradle",
    ".kotlin",
    "Pods",
    "DerivedData",
    "packages",
    "artifacts",
    "TestResults",
];

/// Discover repositories under `path`.
///
/// The root is included when it is itself a git repository. Nested repositories are
/// found even when the root's `.gitignore` hides their folders. The result is sorted
/// root-first, then by relative path. Names are unique.
pub fn discover_repos(path: &Path) -> Vec<Repo> {
    let root = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if !root.is_dir() {
        return Vec::new();
    }
    let mut found = Vec::new();
    walk(&root, &root, 0, &mut found);
    found.sort_by(|a, b| {
        b.is_root
            .cmp(&a.is_root)
            .then_with(|| a.relative.cmp(&b.relative))
    });
    found.dedup_by(|a, b| a.root == b.root);
    assign_names(&mut found);
    found
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<Repo>) {
    if depth > 16 {
        return;
    }
    if dir != root && dir.join(".git").is_dir() {
        let relative = relative(root, dir);
        out.push(Repo {
            name: String::new(),
            root: dir.to_path_buf(),
            relative,
            is_root: false,
        });
        // A nested repository may contain its own nested repositories; keep going.
    }
    if dir == root && dir.join(".git").is_dir() {
        out.push(Repo {
            name: String::new(),
            root: dir.to_path_buf(),
            relative: ".".to_string(),
            is_root: true,
        });
    }

    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        walk(root, &path, depth + 1, out);
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn assign_names(repos: &mut [Repo]) {
    let mut used = std::collections::HashSet::new();
    for repo in repos.iter_mut() {
        let base = repo
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("repo");
        let mut candidate = if repo.is_root {
            base.to_string()
        } else {
            repo.relative.replace(['/', '\\'], "__")
        };
        if candidate.is_empty() {
            candidate = base.to_string();
        }
        let mut suffix = 2;
        while !used.insert(candidate.clone()) {
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        repo.name = candidate;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "codegraph-workspace-{nanos}-{}",
            SEQ.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn finds_nested_repos_even_when_the_parent_gitignore_hides_them() {
        let root = temp();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("a/.git")).unwrap();
        std::fs::create_dir_all(root.join("b/.git")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x/.git")).unwrap();
        std::fs::write(root.join(".gitignore"), "a/\nb/\n").unwrap();

        let repos = discover_repos(&root);
        assert_eq!(repos.len(), 3);
        assert!(repos[0].is_root, "root first");
        assert!(repos.iter().any(|r| r.relative == "a"));
        assert!(repos.iter().any(|r| r.relative == "b"));
        assert!(repos.iter().all(|r| !r.root.ends_with("node_modules/x")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names_are_unique_and_worktree_safe() {
        let root = temp();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("a/.git")).unwrap();
        std::fs::create_dir_all(root.join("b/.git")).unwrap();
        let repos = discover_repos(&root);
        let names: std::collections::HashSet<_> = repos.iter().map(|r| &r.name).collect();
        assert_eq!(names.len(), repos.len());
        assert!(repos.iter().all(|r| !r.name.contains('/')));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_plain_folder_has_no_repos() {
        let root = temp();
        std::fs::create_dir_all(root.join("src")).unwrap();
        assert!(discover_repos(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
