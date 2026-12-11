//! Git repositories as skill sources (feature `skills/discovery`).
//!
//! Adding a source checks the address (`org_core::skills::check_git_url`) and
//! makes a shallow clone in `<skills>/sources/<id>`; every folder in it with a
//! `SKILL.md` is listed to import, through the same import as a folder
//! (symlinks refused, unsafe content refused). **Refresh** fetches the branch
//! and moves the checkout to it; an imported skill whose files changed then
//! shows Skill Studio's "update from source" review, so nothing changes in the
//! library until the Board takes it. Git never prompts (askpass is
//! `/usr/bin/false`), remote helpers are off, and every call has a time limit.

use std::path::{Path, PathBuf};
use std::time::Duration;

use org_core::skills::{check_git_ref, check_git_url, GitLocation};
use org_core::{Actor, Id, OrgError, Result};
use org_store::skill_sources::SkillSource;
use serde::Serialize;

use crate::{Engine, OrgEvent};

/// How long a clone or fetch may take.
const GIT_TIMEOUT: Duration = Duration::from_secs(120);
/// How deep under the checkout `SKILL.md` files are looked for.
const MAX_DEPTH: usize = 4;

/// A skill found in a source's checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSkill {
    pub name: String,
    pub description: Option<String>,
    /// The folder to import (inside the checkout).
    pub folder: String,
    /// Path inside the repository, for display.
    pub path: String,
    /// Already in the library from this folder.
    pub imported: bool,
}

/// A source with what's in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSourceView {
    #[serde(flatten)]
    pub source: SkillSource,
    pub skills: Vec<SourceSkill>,
}

/// Git's first meaningful error line, for the Board.
fn git_error(stderr: &str) -> String {
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
        .or_else(|| stderr.lines().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or("git failed");
    let line = line
        .trim_start_matches("fatal: ")
        .trim_start_matches("error: ");
    format!("git: {line}")
}

/// Folders under `dir` holding a `SKILL.md`, at most [`MAX_DEPTH`] deep; `.git` and symlinks skipped.
fn find_skills(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if dir.join("SKILL.md").is_file() {
        out.push(dir.to_path_buf());
        return;
    }
    if depth >= MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n != ".git" && n != "node_modules")
        })
        .collect();
    dirs.sort();
    for d in dirs {
        find_skills(&d, depth + 1, out);
    }
}

impl Engine {
    fn sources_dir(&self) -> Result<PathBuf> {
        Ok(self.skills_root()?.join("sources"))
    }

    fn checkout(&self, source_id: &str) -> Result<PathBuf> {
        Ok(self.sources_dir()?.join(source_id))
    }

    /// Whether `path` is inside a git skill source's checkout (Skill Studio names the origin "git").
    pub(crate) fn in_skill_source(&self, path: &Path) -> bool {
        self.sources_dir().is_ok_and(|d| path.starts_with(d))
    }

    async fn git(&self, args: &[&str]) -> Result<String> {
        let mut all: Vec<String> = [
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "core.askPass=/usr/bin/false",
            "-c",
            "core.symlinks=false",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        all.extend(args.iter().map(|s| s.to_string()));
        let out = self
            .commands()
            .run("git", &all, GIT_TIMEOUT)
            .await
            .map_err(OrgError::invalid)?;
        if out.ok {
            Ok(out.stdout.trim().to_string())
        } else {
            Err(OrgError::invalid(git_error(&out.stderr)))
        }
    }

    fn source_view(&self, source: SkillSource) -> Result<SkillSourceView> {
        let root = self.checkout(&source.id)?;
        let imported: Vec<String> = self
            .store
            .library_skills(&source.org_id)?
            .into_iter()
            .map(|s| s.source_path)
            .collect();
        let mut folders = Vec::new();
        find_skills(&root, 0, &mut folders);
        let skills = folders
            .into_iter()
            .filter_map(|f| {
                let text = std::fs::read_to_string(f.join("SKILL.md")).ok()?;
                let (name, description, _) = agent_skills::parse(&text);
                let folder = f.display().to_string();
                let path = f
                    .strip_prefix(&root)
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let name =
                    name.or_else(|| f.file_name().map(|n| n.to_string_lossy().to_string()))?;
                Some(SourceSkill {
                    imported: imported.contains(&folder),
                    name,
                    description,
                    path: if path.is_empty() { ".".into() } else { path },
                    folder,
                })
            })
            .collect();
        Ok(SkillSourceView { source, skills })
    }

    /// An org's git skill sources with the skills in each.
    pub fn skill_sources(&self, org_id: &Id) -> Result<Vec<SkillSourceView>> {
        self.store
            .skill_sources(org_id)?
            .into_iter()
            .map(|s| self.source_view(s))
            .collect()
    }

    /// Add a repository as a skill source and clone it (shallow). If git can't
    /// reach it, nothing is kept and git's reason is in the error.
    pub async fn add_skill_source(
        &self,
        actor: &Actor,
        org_id: &Id,
        url: &str,
        git_ref: &str,
    ) -> Result<SkillSourceView> {
        if !matches!(actor, Actor::Board(_)) {
            return Err(OrgError::forbidden(
                "Only the Board can change skill sources",
            ));
        }
        let url = match check_git_url(url)? {
            GitLocation::Remote(u) => u,
            GitLocation::Local(p) => {
                if !Path::new(&p).join(".git").exists() {
                    return Err(OrgError::invalid("That folder isn't a git repository"));
                }
                p
            }
        };
        let git_ref = check_git_ref(git_ref)?;
        let source = self
            .store
            .add_skill_source(actor, org_id, &url, git_ref.as_deref())?;
        let dir = self.checkout(&source.id)?;
        let _ = std::fs::remove_dir_all(&dir);
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| OrgError::storage(format!("Couldn't make the sources folder: {e}")))?;
        }
        let dir_s = dir.display().to_string();
        let mut args = vec!["clone", "--depth", "1", "--single-branch", "--no-tags"];
        if let Some(r) = git_ref.as_deref() {
            args.extend(["--branch", r]);
        }
        args.extend(["--", url.as_str(), dir_s.as_str()]);
        let cloned = match self.git(&args).await {
            Ok(_) => self.git(&["-C", &dir_s, "rev-parse", "HEAD"]).await,
            Err(e) => Err(e),
        };
        match cloned {
            Ok(commit) => {
                let s = self
                    .store
                    .skill_source_checked(&source.id, Some(&commit), None)?;
                self.emit(OrgEvent::Org(org_id.clone()));
                self.source_view(s)
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                let _ = self.store.remove_skill_source(actor, &source.id);
                Err(e)
            }
        }
    }

    /// Fetch the source's branch and move the checkout to it. Imported skills
    /// whose files changed then offer their update in Skill Studio.
    pub async fn refresh_skill_source(&self, actor: &Actor, id: &Id) -> Result<SkillSourceView> {
        if !matches!(actor, Actor::Board(_)) {
            return Err(OrgError::forbidden(
                "Only the Board can change skill sources",
            ));
        }
        let source = self.store.skill_source(id)?;
        let dir = self.checkout(id)?.display().to_string();
        let target = source.git_ref.clone().unwrap_or_else(|| "HEAD".into());
        let fetched = async {
            self.git(&[
                "-C",
                &dir,
                "fetch",
                "--depth",
                "1",
                "--no-tags",
                "origin",
                &target,
            ])
            .await?;
            self.git(&["-C", &dir, "reset", "--hard", "--quiet", "FETCH_HEAD"])
                .await?;
            self.git(&["-C", &dir, "rev-parse", "HEAD"]).await
        }
        .await;
        let s = match fetched {
            Ok(commit) => self.store.skill_source_checked(id, Some(&commit), None)?,
            Err(e) => self
                .store
                .skill_source_checked(id, None, Some(&e.to_string()))?,
        };
        self.emit(OrgEvent::Org(s.org_id.clone()));
        self.source_view(s)
    }

    /// Remove a source and its checkout. Skills imported from it stay in the library.
    pub fn remove_skill_source(&self, actor: &Actor, id: &Id) -> Result<()> {
        let s = self.store.remove_skill_source(actor, id)?;
        if let Ok(dir) = self.checkout(id) {
            let _ = std::fs::remove_dir_all(dir);
        }
        self.emit(OrgEvent::Org(s.org_id));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_errors_are_one_line() {
        assert_eq!(
            git_error("Cloning into 'x'...\nfatal: repository 'https://x/y' not found\n"),
            "git: repository 'https://x/y' not found"
        );
        assert_eq!(git_error(""), "git: git failed");
    }
}
