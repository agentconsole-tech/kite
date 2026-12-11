//! [`GitWorkspaces`](crate::git::GitWorkspaces): one git worktree per task (plan/v2 D7,
//! `workspaces/binding`, `workspaces/provisioning`, `workspaces/files-git`,
//! `workspaces/closure`).
//!
//! - Worktree at `<app data>/org/repos/<repo path>/worktrees/<IDENT>` on branch
//!   `kite/<agent-slug>/<ident>`, created from the repo's current HEAD. Nothing
//!   is written into the checkout (see [`crate::repo_state`]), so the founder's
//!   `git status` stays clean and `.gitignore` needs no Kite entry.
//! - **Umbrella projects:** when a project points at a folder containing several
//!   git repositories (`cosmicfusion`), the task gets a workspace root at
//!   `<app data>/org/repos/<project path>/worktrees/<IDENT>`, with one worktree per
//!   repository named by discovery. A `.kite-workspace.json` manifest records each
//!   repo and branch.
//! - After each run the agent's changes are committed on each task branch
//!   ([`Workspaces::snapshot`]), so a result is always reviewable.
//! - Merge needs clean main checkouts, uses `--no-ff`, and aborts on conflict.
//! - Tasks without a repo get a plain folder under the scratch root.

use std::path::{Path, PathBuf};
use std::process::Command;

use codegraph_workspace::discover_repos;
use serde::{Deserialize, Serialize};

use crate::ports::{DiffStat, MergeOutcome, WorkspaceRequest, Workspaces};

/// The manifest that marks a task folder as a multi-repository workspace.
pub const WORKSPACE_MANIFEST: &str = ".kite-workspace.json";

/// [`Workspaces`] on git: one or more worktrees per task.
pub struct GitWorkspaces {
    /// `<app data>/org/workspaces`: folders for tasks with no repository.
    pub scratch_root: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkspaceManifest {
    repos: Vec<WorkspaceRepo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkspaceRepo {
    name: String,
    root: String,
    worktree: String,
    branch: String,
    base: String,
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        // Never prompt (credentials, editors) from a background engine.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .output()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            err
        })
    }
}

/// `CTO Agent` → `cto-agent`.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        "agent".into()
    } else {
        out
    }
}

fn is_repo(path: &Path) -> bool {
    git(path, &["rev-parse", "--is-inside-work-tree"])
        .map(|o| o == "true")
        .unwrap_or(false)
}

fn branch_of(workdir: &Path) -> Result<String, String> {
    git(workdir, &["rev-parse", "--abbrev-ref", "HEAD"])
}

/// The commit the task branch started from (stored as a git note-free
/// config value on the worktree so it survives restarts).
fn base_of(workdir: &Path) -> Option<String> {
    git(workdir, &["config", "--worktree", "kite.base"])
        .ok()
        .filter(|s| !s.is_empty())
}

/// Can agents branch from this folder? Checked when a repository is chosen,
/// so a bad choice is caught at setup, not at the first run.
pub fn check_repo(path: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Err(format!("{} doesn't exist", path.display()));
    }
    if !is_repo(path) {
        let nested = discover_repos(path);
        if nested.is_empty() {
            return Err(format!("{} isn't a git repository. Run `git init` there and make a first commit, or choose another folder.", path.display()));
        }
        for repo in nested {
            if git(&repo.root, &["rev-parse", "HEAD"]).is_err() {
                return Err(format!(
                    "{} has no commits yet; make a first commit so agents can branch from it",
                    repo.root.display()
                ));
            }
        }
        return Ok(());
    }
    if git(path, &["rev-parse", "HEAD"]).is_err() {
        return Err(
            "This repository has no commits yet; make a first commit so agents can branch from it"
                .into(),
        );
    }
    Ok(())
}

/// Is this task folder a multi-repository workspace?
pub fn is_workspace(path: &Path) -> bool {
    path.join(WORKSPACE_MANIFEST).is_file()
}

fn workspace_manifest(workdir: &Path) -> Option<WorkspaceManifest> {
    let text = std::fs::read_to_string(workdir.join(WORKSPACE_MANIFEST)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_workspace_manifest(workdir: &Path, manifest: &WorkspaceManifest) -> Result<(), String> {
    let text = serde_json::to_string_pretty(manifest).map_err(|e| e.to_string())?;
    std::fs::write(workdir.join(WORKSPACE_MANIFEST), text).map_err(|e| e.to_string())
}

impl GitWorkspaces {
    /// `<app data>/org/repos`.
    pub fn repos_root(&self) -> PathBuf {
        let org_dir = self
            .scratch_root
            .parent()
            .unwrap_or(self.scratch_root.as_path());
        crate::repo_state::repos_root(org_dir)
    }

    /// One repository's Kite state folder, outside the checkout.
    pub fn state_dir(&self, repo: &Path) -> PathBuf {
        crate::repo_state::state_dir(&self.repos_root(), repo)
    }

    fn prepare_one(top: &Path, dir: &Path, ident: &str, agent_name: &str) -> Result<(), String> {
        if dir.join(".git").exists() && is_repo(dir) {
            return Ok(());
        }
        // A worktree folder deleted by hand stays registered in git and blocks
        // re-adding it; prune those stale entries first.
        let _ = git(top, &["worktree", "prune"]);
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // Per-worktree config, so each task remembers its own base.
        git(top, &["config", "extensions.worktreeConfig", "true"])?;
        let branch = format!("kite/{}/{}", slug(agent_name), ident.to_ascii_lowercase());
        let base = git(top, &["rev-parse", "HEAD"])
            .map_err(|_| "This repository has no commits yet; make a first commit so agents can branch from it".to_string())?;
        let dir_str = dir.to_string_lossy().to_string();
        let exists = git(
            top,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ],
        )
        .is_ok();
        if exists {
            git(top, &["worktree", "add", &dir_str, &branch])?;
        } else {
            git(top, &["worktree", "add", "-b", &branch, &dir_str, &base])?;
        }
        git(dir, &["config", "--worktree", "kite.base", &base])?;
        // The branch the task should land on (not when HEAD is detached).
        if let Ok(on) = branch_of(top) {
            if on != "HEAD" {
                let _ = git(dir, &["config", "--worktree", "kite.baseBranch", &on]);
            }
        }
        Ok(())
    }

    /// Refuse to merge when the checkout has moved to another branch since the
    /// task branched (the result would land on the wrong branch). Worktrees made
    /// before this was recorded, or from a detached HEAD, aren't checked.
    fn check_base_branch(repo: &Path, workdir: &Path) -> Result<(), String> {
        let Some(expected) = git(workdir, &["config", "--worktree", "kite.baseBranch"])
            .ok()
            .filter(|s| !s.is_empty())
        else {
            return Ok(());
        };
        let on = branch_of(repo)?;
        if on != expected {
            return Err(format!(
                "{} is on `{on}`, but this task branched from `{expected}`. Switch it back to `{expected}`, then merge again",
                repo.display()
            ));
        }
        Ok(())
    }

    fn prepare_workspace(
        &self,
        repo: &Path,
        ident: &str,
        agent_name: &str,
    ) -> Result<PathBuf, String> {
        let workspace = self.state_dir(repo).join("worktrees").join(ident);
        if workspace_manifest(&workspace).is_some() {
            return Ok(workspace);
        }
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let repos = discover_repos(repo);
        if repos.len() < 2 {
            return Err(format!(
                "{} isn't a multi-repository workspace",
                repo.display()
            ));
        }
        let mut manifest = WorkspaceManifest { repos: Vec::new() };
        for discovered in repos {
            let top = PathBuf::from(git(&discovered.root, &["rev-parse", "--show-toplevel"])?);
            let dir = workspace.join(&discovered.name);
            let branch = format!(
                "kite/{}/{}__{}",
                slug(agent_name),
                ident.to_ascii_lowercase(),
                slug(&discovered.name)
            );
            Self::prepare_one(
                &top,
                &dir,
                &format!("{ident}__{}", slug(&discovered.name)),
                agent_name,
            )?;
            // The branch name above is what the worktree actually uses; record it.
            let base = git(&dir, &["config", "--worktree", "kite.base"]).unwrap_or_default();
            manifest.repos.push(WorkspaceRepo {
                name: discovered.name,
                root: top.to_string_lossy().to_string(),
                worktree: dir.to_string_lossy().to_string(),
                branch,
                base,
            });
        }
        write_workspace_manifest(&workspace, &manifest)?;
        Ok(workspace)
    }

    fn snapshot_one(workdir: &Path, message: &str, author: &str) -> Result<Option<String>, String> {
        if !is_repo(workdir) || base_of(workdir).is_none() {
            return Ok(None);
        }
        git(workdir, &["add", "-A"])?;
        if git(workdir, &["diff", "--cached", "--quiet"]).is_ok() {
            return Ok(None);
        }
        let author_arg = format!("{author} <{}@agents.kite.local>", slug(author));
        git(
            workdir,
            &[
                "-c",
                &format!("user.name={author}"),
                "-c",
                &format!("user.email={}@agents.kite.local", slug(author)),
                "commit",
                "--no-verify",
                "-q",
                "--author",
                &author_arg,
                "-m",
                message,
            ],
        )?;
        git(workdir, &["rev-parse", "HEAD"]).map(Some)
    }

    fn diff_stat_one(workdir: &Path) -> Option<DiffStat> {
        let base = base_of(workdir)?;
        let out = git(workdir, &["diff", "--shortstat", &format!("{base}..HEAD")]).ok()?;
        let mut stat = DiffStat::default();
        for part in out.split(',') {
            let n: u32 = part
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            if part.contains("file") {
                stat.files_changed = n;
            } else if part.contains("insertion") {
                stat.insertions = n;
            } else if part.contains("deletion") {
                stat.deletions = n;
            }
        }
        Some(stat)
    }

    fn merge_one(repo: &Path, workdir: &Path, message: &str) -> Result<MergeOutcome, String> {
        Self::check_base_branch(repo, workdir)?;
        let branch = branch_of(workdir)?;
        let dirty = git(repo, &["status", "--porcelain", "--untracked-files=no"])?;
        if !dirty.is_empty() {
            return Err(
                "Your repository has uncommitted changes; commit or stash them, then merge again"
                    .into(),
            );
        }
        if let Err(e) = git(
            repo,
            &[
                "-c",
                "user.name=Kite",
                "-c",
                "user.email=board@kite.local",
                "merge",
                "--no-ff",
                "--no-edit",
                "-m",
                message,
                &branch,
            ],
        ) {
            let conflicts =
                git(repo, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
            let _ = git(repo, &["merge", "--abort"]);
            let files = conflicts.lines().collect::<Vec<_>>().join(", ");
            return Err(if files.is_empty() {
                format!("Merge failed: {e}")
            } else {
                format!("Merge conflict in {files}; nothing was changed")
            });
        }
        let commit = git(repo, &["rev-parse", "HEAD"])?;
        Ok(MergeOutcome { branch, commit })
    }

    /// Remove a merged task worktree and its branch.
    fn cleanup_merged(repo: &Path, workdir: &Path, branch: &str) {
        let _ = git(
            repo,
            &["worktree", "remove", "--force", &workdir.to_string_lossy()],
        );
        let _ = git(repo, &["branch", "-D", branch]);
    }

    /// Would merging the task branch into the checkout's HEAD conflict?
    /// A dry run (`git merge-tree --write-tree`, git 2.38+) that touches no
    /// working tree. `Ok(())` when it merges cleanly, or when this git is too
    /// old to tell (the real merge still aborts on a conflict).
    fn precheck_merge(repo: &Path, workdir: &Path) -> Result<(), String> {
        let branch = branch_of(workdir)?;
        let out = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["merge-tree", "--write-tree", "--name-only", "--no-messages", "HEAD", &branch])
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .map_err(|e| format!("Couldn't run git: {e}"))?;
        match out.status.code() {
            Some(0) => Ok(()),
            // Exit 1 = conflicts: line 1 is the tree, then the conflicted files.
            Some(1) => {
                let text = String::from_utf8_lossy(&out.stdout);
                let files = text.lines().skip(1).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(", ");
                Err(format!(
                    "Merge conflict in {} ({}); nothing was merged",
                    if files.is_empty() { "this branch".to_string() } else { files },
                    repo.display()
                ))
            }
            _ => Ok(()),
        }
    }

    fn discard_one(repo: Option<&Path>, workdir: &Path) -> Result<(), String> {
        match repo.filter(|r| is_repo(r)) {
            Some(repo) if is_repo(workdir) => {
                let branch = branch_of(workdir).ok();
                git(
                    repo,
                    &["worktree", "remove", "--force", &workdir.to_string_lossy()],
                )?;
                if let Some(b) = branch.filter(|b| b.starts_with("kite/")) {
                    let _ = git(repo, &["branch", "-D", &b]);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

impl Workspaces for GitWorkspaces {
    fn prepare(&self, req: &WorkspaceRequest<'_>) -> Result<PathBuf, String> {
        let ident = &req.task.identifier;
        match req.repo {
            // A configured repository that's unusable is an error, never a
            // silent fallback to an empty scratch folder.
            Some(repo) if !is_repo(repo) && discover_repos(repo).len() < 2 => {
                Err(format!("{} is no longer a git repository", repo.display()))
            }
            Some(repo) => {
                let nested = discover_repos(repo);
                if nested.len() > 1 {
                    return self.prepare_workspace(repo, ident, &req.agent.name);
                }
                let top = PathBuf::from(git(repo, &["rev-parse", "--show-toplevel"])?);
                let dir = self.state_dir(&top).join("worktrees").join(ident);
                Self::prepare_one(&top, &dir, ident, &req.agent.name)?;
                Ok(dir)
            }
            None => {
                let dir = self.scratch_root.join(slug(req.org_id)).join(ident);
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
                Ok(dir)
            }
        }
    }

    fn snapshot(
        &self,
        workdir: &Path,
        message: &str,
        author: &str,
    ) -> Result<Option<String>, String> {
        if let Some(manifest) = workspace_manifest(workdir) {
            let mut first = None;
            for repo in &manifest.repos {
                if let Some(commit) =
                    Self::snapshot_one(Path::new(&repo.worktree), message, author)?
                {
                    first.get_or_insert(commit);
                }
            }
            return Ok(first.or_else(|| Some(format!("workspace:{}", manifest.repos.len()))));
        }
        Self::snapshot_one(workdir, message, author)
    }

    fn diff_stat(&self, workdir: &Path) -> Option<DiffStat> {
        if let Some(manifest) = workspace_manifest(workdir) {
            let mut total = DiffStat::default();
            let mut any = false;
            for repo in &manifest.repos {
                if let Some(stat) = Self::diff_stat_one(Path::new(&repo.worktree)) {
                    any = true;
                    total.files_changed += stat.files_changed;
                    total.insertions += stat.insertions;
                    total.deletions += stat.deletions;
                }
            }
            return any.then_some(total);
        }
        Self::diff_stat_one(workdir)
    }

    fn merge(&self, repo: &Path, workdir: &Path, message: &str) -> Result<MergeOutcome, String> {
        if let Some(manifest) = workspace_manifest(workdir) {
            for entry in &manifest.repos {
                let dirty = git(
                    Path::new(&entry.root),
                    &["status", "--porcelain", "--untracked-files=no"],
                )?;
                if !dirty.is_empty() {
                    return Err(format!(
                        "{} has uncommitted changes; commit or stash them, then merge again",
                        entry.root
                    ));
                }
            }
            // Check every repo before merging any, so a conflict in one never
            // leaves the others half-landed.
            for entry in &manifest.repos {
                Self::check_base_branch(Path::new(&entry.root), Path::new(&entry.worktree))?;
                Self::precheck_merge(Path::new(&entry.root), Path::new(&entry.worktree))?;
            }
            let mut branches = Vec::new();
            let mut first_commit = None;
            for entry in &manifest.repos {
                // A repo merged on an earlier, interrupted attempt merges again
                // as "already up to date": its worktree is only removed below.
                let merged =
                    Self::merge_one(Path::new(&entry.root), Path::new(&entry.worktree), message)?;
                branches.push(merged.branch);
                first_commit.get_or_insert(merged.commit);
            }
            // Every repo merged: only now remove the worktrees and branches.
            for (entry, branch) in manifest.repos.iter().zip(&branches) {
                Self::cleanup_merged(Path::new(&entry.root), Path::new(&entry.worktree), branch);
            }
            let _ = std::fs::remove_dir_all(workdir);
            return Ok(MergeOutcome {
                branch: format!("workspace ({})", branches.join(", ")),
                commit: first_commit.unwrap_or_default(),
            });
        }
        let merged = Self::merge_one(repo, workdir, message)?;
        Self::cleanup_merged(repo, workdir, &merged.branch);
        Ok(merged)
    }

    fn discard(&self, repo: Option<&Path>, workdir: &Path) -> Result<(), String> {
        if let Some(manifest) = workspace_manifest(workdir) {
            for entry in &manifest.repos {
                Self::discard_one(Some(Path::new(&entry.root)), Path::new(&entry.worktree))?;
            }
            let _ = std::fs::remove_dir_all(workdir);
            return Ok(());
        }
        match repo.filter(|r| is_repo(r)) {
            Some(repo) if is_repo(workdir) => Self::discard_one(Some(repo), workdir),
            _ => {
                if workdir.exists() {
                    std::fs::remove_dir_all(workdir).map_err(|e| e.to_string())?;
                }
                Ok(())
            }
        }
    }

    fn repo_state_dir(&self, repo: &Path) -> Option<PathBuf> {
        Some(self.state_dir(repo))
    }

    fn workspace_dirs(&self) -> Vec<PathBuf> {
        let org_dir = self
            .scratch_root
            .parent()
            .unwrap_or(self.scratch_root.as_path());
        crate::repo_state::workspace_dirs(org_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::{check_repo, slug, GitWorkspaces, WORKSPACE_MANIFEST};
    use crate::ports::Workspaces;
    use std::path::Path;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["config", "user.name", "Founder"]);
        git(dir, &["config", "user.email", "founder@example.com"]);
        std::fs::write(dir.join("README.md"), "hello\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "init"]);
    }

    #[test]
    fn repo_checks() {
        let dir = std::env::temp_dir().join(format!("kite-checkrepo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(check_repo(&dir).unwrap_err().contains("doesn't exist"));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(check_repo(&dir)
            .unwrap_err()
            .contains("isn't a git repository"));
        std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["init", "-q"])
            .status()
            .unwrap();
        assert!(check_repo(&dir).unwrap_err().contains("no commits"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("CTO Agent"), "cto-agent");
        assert_eq!(slug("  Chief of Staff!! "), "chief-of-staff");
        assert_eq!(slug("✨"), "agent");
    }

    #[test]
    fn multi_repo_workspace_prepares_snapshots_and_merges() {
        let root = std::env::temp_dir().join(format!("kite-workspace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        repo(&root.join("a"));
        repo(&root.join("b"));
        std::fs::write(root.join(".gitignore"), "a/\nb/\n").unwrap();

        let workspaces = GitWorkspaces {
            scratch_root: root.join("scratch"),
        };
        let workspace = workspaces
            .prepare_workspace(&root, "KITE-1", "CTO")
            .unwrap();
        assert!(workspace.join(WORKSPACE_MANIFEST).is_file());
        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(workspace.join(WORKSPACE_MANIFEST)).unwrap(),
        )
        .unwrap();
        let repos = manifest["repos"].as_array().unwrap();
        assert_eq!(repos.len(), 2, "{manifest}");

        let a_name = repos[0]["name"].as_str().unwrap();
        std::fs::write(workspace.join(a_name).join("hello.txt"), "hi\n").unwrap();
        let commit = workspaces
            .snapshot(&workspace, "KITE-1: work", "CTO")
            .unwrap();
        assert!(commit.is_some());

        let merged = workspaces.merge(&root, &workspace, "Merge KITE-1").unwrap();
        assert!(merged.branch.starts_with("workspace"));
        let merged_into = repos.iter().find(|repo| repo["name"] == a_name).unwrap()["root"]
            .as_str()
            .unwrap();
        assert!(Path::new(merged_into).join("hello.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A conflict in the second repo merges nothing: the first repo is
    /// untouched and every worktree stays, so the Board can fix it and retry.
    #[test]
    fn multi_repo_merge_is_all_or_nothing() {
        let root = std::env::temp_dir().join(format!("kite-allornothing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        repo(&root.join("a"));
        repo(&root.join("b"));
        let ws = GitWorkspaces { scratch_root: root.join("scratch") };
        let workspace = ws.prepare_workspace(&root, "KITE-2", "CTO").unwrap();
        let wt = |name: &str| workspace.join(name);
        // a: a clean change. b: a change that conflicts with the main checkout.
        std::fs::write(wt("a").join("new.txt"), "a\n").unwrap();
        std::fs::write(wt("b").join("README.md"), "agent\n").unwrap();
        ws.snapshot(&workspace, "KITE-2: work", "CTO").unwrap();
        std::fs::write(root.join("b/README.md"), "founder\n").unwrap();
        git(&root.join("b"), &["commit", "-qam", "founder edit"]);
        let head_a = |_: ()| String::from_utf8(Command::new("git").arg("-C").arg(root.join("a")).args(["rev-parse", "HEAD"]).output().unwrap().stdout).unwrap();
        let before = head_a(());

        let err = ws.merge(&root, &workspace, "Merge KITE-2").unwrap_err();
        assert!(err.contains("conflict"), "{err}");
        assert_eq!(head_a(()), before, "repo a untouched");
        assert!(wt("a").join("new.txt").is_file() && wt("b").is_dir(), "worktrees kept");

        // Fix the conflict on the task side and retry: both land.
        std::fs::write(wt("b").join("README.md"), "founder\n").unwrap();
        ws.snapshot(&workspace, "KITE-2: resolve", "CTO").unwrap();
        ws.merge(&root, &workspace, "Merge KITE-2").unwrap();
        assert!(root.join("a/new.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A checkout switched to another branch since the task started isn't merged into.
    #[test]
    fn merge_refuses_a_moved_base_branch() {
        let root = std::env::temp_dir().join(format!("kite-basebranch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        repo(&root);
        let ws = GitWorkspaces { scratch_root: root.join("scratch") };
        let dir = root.join("wt");
        GitWorkspaces::prepare_one(&root, &dir, "KITE-3", "CTO").unwrap();
        std::fs::write(dir.join("x.txt"), "x\n").unwrap();
        ws.snapshot(&dir, "KITE-3: work", "CTO").unwrap();
        git(&root, &["checkout", "-q", "-b", "experiment"]);
        let err = ws.merge(&root, &dir, "Merge KITE-3").unwrap_err();
        assert!(err.contains("`experiment`") && err.contains("`main`"), "{err}");
        git(&root, &["checkout", "-q", "main"]);
        ws.merge(&root, &dir, "Merge KITE-3").unwrap();
        assert!(root.join("x.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }
}
