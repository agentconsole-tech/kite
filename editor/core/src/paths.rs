//! Root-relative paths: the only way the editor may name a file.
//!
//! The Tauri layer never hands the webview a reusable absolute path. A command
//! gets a root token and a relative path; [`resolve`] applies the worktree rule
//! (`org_core::worktree::safe_relative`: no absolute paths, no `..`, no `.git`,
//! no backslashes) and then resolves the real path, refusing anything that
//! lands outside the canonical root — including through a symlink.
//!
//! New files are allowed only inside an existing folder under the root; the
//! folder itself is canonicalized and checked, so `newdir/file` can't be used
//! to create a file outside.

use std::path::{Path, PathBuf};

use org_core::worktree::safe_relative;
use org_core::{OrgError, Result};

/// Resolve `rel` against `root`. `""` is the root itself.
pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf> {
    if !safe_relative(rel) {
        return Err(OrgError::invalid(
            "That path isn't inside this editor's folder",
        ));
    }
    let base = root
        .canonicalize()
        .map_err(|_| OrgError::not_found("This editor's folder"))?;
    let rel = rel.trim_start_matches("./");
    let candidate = if rel.is_empty() {
        base.clone()
    } else {
        base.join(rel)
    };

    // An existing file or folder: canonicalize the whole path.
    if candidate.exists() {
        let resolved = candidate
            .canonicalize()
            .map_err(|_| OrgError::not_found(format!("`{rel}`")))?;
        if !resolved.starts_with(&base) {
            return Err(OrgError::invalid(
                "That path leads outside this editor's folder",
            ));
        }
        return Ok(resolved);
    }

    // A new file: its folder must exist and stay inside the root.
    let parent = candidate
        .parent()
        .ok_or_else(|| OrgError::invalid("A file needs a folder"))?;
    let parent = parent
        .canonicalize()
        .map_err(|_| OrgError::not_found("That file's folder"))?;
    if !parent.starts_with(&base) {
        return Err(OrgError::invalid(
            "That path leads outside this editor's folder",
        ));
    }
    let name = candidate
        .file_name()
        .ok_or_else(|| OrgError::invalid("A file needs a name"))?;
    Ok(parent.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kite-editor-paths-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        dir
    }

    #[test]
    fn accepts_files_inside_the_root() {
        let dir = root("ok");
        assert!(resolve(&dir, "").is_ok());
        assert!(resolve(&dir, "src/main.rs").is_ok());
        assert!(resolve(&dir, "./src/main.rs").is_ok());
        assert!(resolve(&dir, "docs/new.md").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_parent_and_absolute_paths() {
        let dir = root("escape");
        for bad in ["../x", "src/../../x", "/etc/passwd", "src/../.."] {
            assert!(resolve(&dir, bad).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_git_and_backslashes() {
        let dir = root("git");
        for bad in [".git/config", "src\\main.rs"] {
            assert!(resolve(&dir, bad).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_a_symlink_that_leaves_the_root() {
        let dir = root("link");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", dir.join("escape")).unwrap();
            assert!(resolve(&dir, "escape/hosts").is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_a_new_file_in_a_folder_that_does_not_exist() {
        let dir = root("missing");
        assert!(resolve(&dir, "nope/new.md").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
