//! Skill Studio, the parts with files (`skills/authoring`,
//! `skills/versions`, `skills/testing`; `ui/src/pages/SkillStudio.tsx`).
//!
//! - **Authoring**: create a library skill from a name, description and
//!   instructions; edit a library skill's text files; **fork** a read-only
//!   skill (a repository's or this Mac's account skills) into the library
//!   under a new name. Every save is checked by `org_core::skill_studio::check_draft`
//!   and the same `inspect` an import uses, before anything is written.
//! - **Versions**: each save is a numbered version (`org_store::skill_studio`).
//!   A skill imported before Studio gets version 1 ("Imported") from its
//!   files the first time it's opened. Diff any two versions, restore one
//!   (as a new version), and take an update from the folder it was imported
//!   or forked from after reading the diff.
//! - **Testing**: one bounded run of a chosen agent on the current version
//!   (a hidden `skill_test` task; see `Engine::prepare_run_skills`), with its
//!   output saved against that version.
//!
//! Non-text files (images, binaries) stay in the library folder as imported;
//! versions hold text only.

use std::path::{Path, PathBuf};

use org_core::skill_studio::{
    self, check_draft, diff_files, files_hash, rename_skill_md, render_skill_md, FileDiff,
    SkillFile,
};
use org_core::skills::{inspect, Inspection};
use org_core::{Actor, Id, OrgError, Result};
use org_store::skill_studio::{NewSkillVersion, SkillTestRun, SkillVersionMeta};
use org_store::skills::{LibrarySkill, NewLibrarySkill};
use serde::Serialize;

use crate::skills::walk;
use crate::{Engine, OrgEvent};

/// Largest text file read into a version, in bytes.
const MAX_TEXT_FILE: u64 = 512 * 1024;
/// What a Studio-made skill records as its source.
const STUDIO_SOURCE: &str = "studio";

/// Where a library skill came from, and whether that source has changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillOrigin {
    /// `studio` (made here), `folder` (imported or forked from a folder that's still there), `git` (from a git skill source's checkout) or `missing`.
    pub kind: String,
    pub path: Option<String>,
    /// The folder's text differs from the last version taken from it.
    pub changed: bool,
}

/// A skill as Studio edits it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDraft {
    pub skill: LibrarySkill,
    /// The current version's text files.
    pub files: Vec<SkillFile>,
    /// Files in the folder that aren't text (kept, not versioned).
    pub other_files: Vec<String>,
    pub source: SkillOrigin,
}

/// A pending update from a skill's source folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceUpdate {
    pub source: SkillOrigin,
    /// Current version → source, empty when nothing changed.
    pub diff: Vec<FileDiff>,
}

/// A folder's text files (sorted) and the relative paths of everything else.
pub(crate) fn read_text_files(dir: &Path) -> Result<(Vec<SkillFile>, Vec<String>)> {
    let mut found = Vec::new();
    walk(dir, dir, &mut found)?;
    let (mut text, mut other) = (Vec::new(), Vec::new());
    for (rel, path, size) in found {
        let rel = rel.replace('\\', "/");
        match (size <= MAX_TEXT_FILE)
            .then(|| std::fs::read_to_string(&path).ok())
            .flatten()
        {
            Some(t) => text.push(SkillFile { path: rel, text: t }),
            None => other.push(rel),
        }
    }
    text.sort();
    other.sort();
    Ok((text, other))
}

fn inspect_files(text: &[SkillFile], other: &[(String, u64)]) -> Result<Inspection> {
    inspect(
        text.iter()
            .map(|f| (f.path.as_str(), f.text.len() as u64, Some(f.text.as_str())))
            .chain(other.iter().map(|(p, s)| (p.as_str(), *s, None))),
    )
}

fn body_and_description(files: &[SkillFile]) -> (Option<String>, String) {
    let md = files
        .iter()
        .find(|f| f.path == "SKILL.md")
        .map(|f| f.text.as_str())
        .unwrap_or("");
    let (_, description, body) = agent_skills::parse(md);
    (description, body)
}

impl Engine {
    fn source_of(&self, skill: &LibrarySkill) -> Result<SkillOrigin> {
        if skill.source_path == STUDIO_SOURCE {
            return Ok(SkillOrigin {
                kind: STUDIO_SOURCE.into(),
                path: None,
                changed: false,
            });
        }
        let dir = PathBuf::from(&skill.source_path);
        if !dir.join("SKILL.md").is_file() {
            return Ok(SkillOrigin {
                kind: "missing".into(),
                path: Some(skill.source_path.clone()),
                changed: false,
            });
        }
        let changed = match (
            read_text_files(&dir),
            self.store.skill_source_hash(&skill.id)?,
        ) {
            (Ok((files, _)), Some(seen)) => files_hash(&files) != seen,
            _ => false,
        };
        let kind = if self.in_skill_source(&dir) {
            "git"
        } else {
            "folder"
        };
        Ok(SkillOrigin {
            kind: kind.into(),
            path: Some(skill.source_path.clone()),
            changed,
        })
    }

    fn draft(&self, skill_id: &str) -> Result<SkillDraft> {
        let skill = self.store.library_skill(skill_id)?;
        let files = self
            .store
            .skill_version(&skill.id, skill.current_version)?
            .files;
        let (_, other_files) =
            read_text_files(&self.library_dir(&skill.org_id, &skill.name)?).unwrap_or_default();
        Ok(SkillDraft {
            source: self.source_of(&skill)?,
            skill,
            files,
            other_files,
        })
    }

    /// Write `files` as the skill's new text in its library folder (text files
    /// of the previous version that are gone are removed; other files stay),
    /// after the same checks as an import, then record the version.
    fn write_version(
        &self,
        actor: &Actor,
        skill: &LibrarySkill,
        base: Option<i64>,
        files: &[SkillFile],
        note: &str,
        source_hash: Option<&str>,
    ) -> Result<SkillVersionMeta> {
        let files = check_draft(&skill.name, files)?;
        let dir = self.library_dir(&skill.org_id, &skill.name)?;
        let (_, other) = read_text_files(&dir).unwrap_or_default();
        let other: Vec<(String, u64)> = other
            .into_iter()
            .filter(|p| !files.iter().any(|f| &f.path == p))
            .map(|p| {
                (
                    p.clone(),
                    std::fs::metadata(dir.join(&p))
                        .map(|m| m.len())
                        .unwrap_or(0),
                )
            })
            .collect();
        let inspection = inspect_files(&files, &other)?;
        let previous = if skill.current_version > 0 {
            self.store
                .skill_version(&skill.id, skill.current_version)?
                .files
        } else {
            Vec::new()
        };
        if base.is_some_and(|b| b != skill.current_version) {
            return Err(OrgError::conflict(format!("{} was saved as version {} since you opened it. Your draft is kept: reload to see theirs, then save again.", skill.name, skill.current_version), None));
        }
        // Stage every file first. The guarded version row is the authority: a
        // stale save is refused by the store, and because the library folder
        // is untouched until that write succeeds, a rejected save can never
        // overwrite a newer skill on disk.
        let staging = dir.parent().unwrap_or(&dir).join(format!(
            ".staging-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&staging);
        for f in &files {
            let p = staging.join(&f.path);
            std::fs::create_dir_all(p.parent().unwrap_or(&staging))
                .and_then(|_| std::fs::write(&p, &f.text))
                .map_err(|e| OrgError::storage(format!("Couldn't write {}: {e}", f.path)))?;
        }
        let (description, body) = body_and_description(&files);
        let meta = match self.store.record_skill_version(
            actor,
            NewSkillVersion {
                skill_id: &skill.id,
                base_version: Some(skill.current_version),
                files: &files,
                description: description.as_deref(),
                body: &body,
                note: Some(note),
                source_hash,
                inspection: &inspection,
            },
        ) {
            Ok(meta) => meta,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(e);
            }
        };
        // The version row is committed. Move the staged text into the library.
        std::fs::create_dir_all(&dir)
            .map_err(|e| OrgError::storage(format!("Couldn't open {}: {e}", dir.display())))?;
        for gone in previous
            .iter()
            .filter(|p| !files.iter().any(|f| f.path == p.path))
        {
            let _ = std::fs::remove_file(dir.join(&gone.path));
        }
        for f in &files {
            let (from, to) = (staging.join(&f.path), dir.join(&f.path));
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    OrgError::storage(format!("Couldn't open {}: {e}", parent.display()))
                })?;
            }
            std::fs::rename(&from, &to)
                .or_else(|_| std::fs::copy(&from, &to).and_then(|_| std::fs::remove_file(&from)))
                .map_err(|e| OrgError::storage(format!("Couldn't write {}: {e}", f.path)))?;
        }
        let _ = std::fs::remove_dir_all(&staging);
        self.emit(OrgEvent::Org(skill.org_id.clone()));
        Ok(meta)
    }

    /// Open a library skill in Studio. One imported before Studio gets version 1 from its files now.
    pub fn open_skill(&self, actor: &Actor, skill_id: &Id) -> Result<SkillDraft> {
        let skill = self.store.library_skill(skill_id)?;
        if skill.current_version == 0 {
            let (mut files, _) = read_text_files(&self.library_dir(&skill.org_id, &skill.name)?)?;
            // An import may have taken its name from the folder; Studio keeps it in the frontmatter.
            if let Some(md) = files.iter_mut().find(|f| f.path == "SKILL.md").filter(|f| {
                skill_studio::frontmatter_name(&f.text).as_deref() != Some(skill.name.as_str())
            }) {
                md.text = rename_skill_md(&md.text, &skill.name);
            }
            // The library copy is what was imported, so its hash is the source's at import time.
            let hash = (skill.source_path != STUDIO_SOURCE).then(|| files_hash(&files));
            self.write_version(actor, &skill, Some(0), &files, "Imported", hash.as_deref())?;
        }
        self.draft(skill_id)
    }

    fn add_studio_skill(
        &self,
        actor: &Actor,
        org_id: &Id,
        name: &str,
        files: &[SkillFile],
        source: &str,
        note: &str,
    ) -> Result<SkillDraft> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board changes the skill library",
            ));
        }
        agent_skills::validate_name(name).map_err(OrgError::invalid)?;
        let files = check_draft(name, files)?;
        let inspection = inspect_files(&files, &[])?;
        if self
            .store
            .library_skills(org_id)?
            .iter()
            .any(|s| s.name == name)
        {
            return Err(OrgError::conflict(
                format!("The library already has a skill called {name}"),
                None,
            ));
        }
        let dir = self.library_dir(org_id, name)?;
        let _ = std::fs::remove_dir_all(&dir);
        for f in &files {
            let p = dir.join(&f.path);
            std::fs::create_dir_all(p.parent().unwrap_or(&dir))
                .and_then(|_| std::fs::write(&p, &f.text))
                .map_err(|e| OrgError::storage(format!("Couldn't write {}: {e}", f.path)))?;
        }
        let (description, body) = body_and_description(&files);
        let id = uuid::Uuid::new_v4().to_string();
        let added = self.store.add_library_skill(
            actor,
            NewLibrarySkill {
                id: &id,
                org_id,
                name,
                description: description.as_deref(),
                body: &body,
                source_path: source,
                inspection: &inspection,
            },
        );
        let skill = match added {
            Ok(s) => s,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(e);
            }
        };
        let hash = (source != STUDIO_SOURCE).then(|| files_hash(&files));
        self.write_version(actor, &skill, Some(0), &files, note, hash.as_deref())?;
        self.draft(&skill.id)
    }

    /// Create a library skill from scratch: `SKILL.md` from the name, description and instructions.
    pub fn create_skill(
        &self,
        actor: &Actor,
        org_id: &Id,
        name: &str,
        description: Option<&str>,
        instructions: &str,
    ) -> Result<SkillDraft> {
        let name = name.trim();
        if instructions.trim().is_empty() {
            return Err(OrgError::invalid("Write the skill's instructions"));
        }
        let files = [SkillFile {
            path: "SKILL.md".into(),
            text: render_skill_md(name, description, instructions),
        }];
        self.add_studio_skill(actor, org_id, name, &files, STUDIO_SOURCE, "Created")
    }

    /// Fork a read-only skill folder (one the catalog lists from a repository
    /// or this Mac's account) into the library as `name`. Its text files are
    /// copied with `SKILL.md` renamed; the folder is remembered as the source,
    /// so later changes there show as updates to take or leave.
    pub fn fork_skill(
        &self,
        actor: &Actor,
        org_id: &Id,
        from: &Path,
        name: &str,
    ) -> Result<SkillDraft> {
        let name = name.trim();
        // The catalog hands over a skill's SKILL.md path or its folder; either works.
        let from = if from.file_name().is_some_and(|n| n == "SKILL.md") {
            from.parent().unwrap_or(from)
        } else {
            from
        };
        // Catalog paths point at a skill's SKILL.md (repository, account) or its folder (discovered).
        let catalog = self.skill_catalog(org_id)?;
        let same = |p: &str| {
            let p = Path::new(p);
            let p = if p.file_name().is_some_and(|n| n == "SKILL.md") {
                p.parent().unwrap_or(p)
            } else {
                p
            };
            p == from
                || (p.canonicalize().ok().is_some()
                    && p.canonicalize().ok() == from.canonicalize().ok())
        };
        let listed = catalog
            .installed
            .iter()
            .filter(|s| s.library_id.is_none())
            .filter_map(|s| s.path.as_deref())
            .chain(catalog.discover.iter().map(|s| s.folder.as_str()))
            .any(same);
        if !listed {
            return Err(OrgError::invalid(
                "Fork a skill from the catalog (a repository's or this Mac's)",
            ));
        }
        let (mut files, _) = read_text_files(from)?;
        let md = files
            .iter_mut()
            .find(|f| f.path == "SKILL.md")
            .ok_or_else(|| OrgError::invalid("That folder has no SKILL.md"))?;
        md.text = rename_skill_md(&md.text, name);
        self.add_studio_skill(
            actor,
            org_id,
            name,
            &files,
            &from.display().to_string(),
            "Forked",
        )
    }

    /// Save an edit as a new version. `base_version` is the version the edit
    /// started from: if someone saved since, this is a conflict and nothing changes.
    pub fn save_skill(
        &self,
        actor: &Actor,
        skill_id: &Id,
        base_version: i64,
        files: &[SkillFile],
        note: Option<&str>,
    ) -> Result<SkillDraft> {
        let skill = self.store.library_skill(skill_id)?;
        if skill.current_version == 0 {
            return Err(OrgError::conflict(
                "Open the skill in Studio before saving",
                None,
            ));
        }
        let note = note
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or("Edited");
        self.write_version(actor, &skill, Some(base_version), files, note, None)?;
        self.draft(skill_id)
    }

    /// A skill's versions, newest first.
    pub fn skill_versions(&self, skill_id: &Id) -> Result<Vec<SkillVersionMeta>> {
        self.store.skill_versions(skill_id)
    }

    /// What changed from version `from` to version `to`.
    pub fn diff_skill_versions(&self, skill_id: &Id, from: i64, to: i64) -> Result<Vec<FileDiff>> {
        Ok(diff_files(
            &self.store.skill_version(skill_id, from)?.files,
            &self.store.skill_version(skill_id, to)?.files,
        ))
    }

    /// Make an older version current again, as a new version ("Restored vN").
    pub fn restore_skill_version(
        &self,
        actor: &Actor,
        skill_id: &Id,
        version: i64,
        base_version: i64,
    ) -> Result<SkillDraft> {
        let skill = self.store.library_skill(skill_id)?;
        let old = self.store.skill_version(skill_id, version)?;
        self.write_version(
            actor,
            &skill,
            Some(base_version),
            &old.files,
            &format!("Restored v{version}"),
            old.meta.source_hash.as_deref(),
        )?;
        self.draft(skill_id)
    }

    /// The update waiting in the skill's source folder, as a diff from the current version.
    pub fn skill_source_update(&self, skill_id: &Id) -> Result<SourceUpdate> {
        let skill = self.store.library_skill(skill_id)?;
        let source = self.source_of(&skill)?;
        if !source.changed {
            return Ok(SourceUpdate {
                source,
                diff: Vec::new(),
            });
        }
        let (mut theirs, _) = read_text_files(Path::new(&skill.source_path))?;
        if let Some(md) = theirs.iter_mut().find(|f| f.path == "SKILL.md") {
            md.text = rename_skill_md(&md.text, &skill.name);
        }
        let ours = self
            .store
            .skill_version(skill_id, skill.current_version)?
            .files;
        Ok(SourceUpdate {
            source,
            diff: diff_files(&ours, &theirs),
        })
    }

    /// Take the source folder's current text as a new version ("Updated from source").
    pub fn accept_source_update(
        &self,
        actor: &Actor,
        skill_id: &Id,
        base_version: i64,
    ) -> Result<SkillDraft> {
        let skill = self.store.library_skill(skill_id)?;
        if !self.source_of(&skill)?.changed {
            return Err(OrgError::conflict(
                "There's no update waiting in the source folder",
                None,
            ));
        }
        let (raw, _) = read_text_files(Path::new(&skill.source_path))?;
        let hash = files_hash(&raw);
        let mut files = raw;
        if let Some(md) = files.iter_mut().find(|f| f.path == "SKILL.md") {
            md.text = rename_skill_md(&md.text, &skill.name);
        }
        self.write_version(
            actor,
            &skill,
            Some(base_version),
            &files,
            "Updated from source",
            Some(&hash),
        )?;
        self.draft(skill_id)
    }

    /// Start a bounded test of the current version with `agent_id`; the agent picks it up on the next tick.
    pub fn test_skill(
        &self,
        actor: &Actor,
        skill_id: &Id,
        agent_id: &Id,
        input: &str,
    ) -> Result<SkillTestRun> {
        let skill = self.store.library_skill(skill_id)?;
        let request = skill_studio::test_request(&skill.name, skill.current_version, input)?;
        let test = self
            .store
            .start_skill_test(actor, skill_id, agent_id, input, request)?;
        self.emit(OrgEvent::Org(skill.org_id));
        self.poke();
        Ok(test)
    }

    /// A skill's newest tests.
    pub fn skill_tests(&self, skill_id: &Id) -> Result<Vec<SkillTestRun>> {
        self.store.skill_tests(skill_id)
    }
}
