//! # agent-skills
//!
//! Skills for the agent workspace (PLAN 6.f) — stored **as Claude Code's own
//! skills**, not a Kite format. A skill is `<dir>/<name>/SKILL.md` with YAML
//! frontmatter (`name`, `description`) and markdown instructions. Claude
//! Code discovers them itself and runs one when the prompt is `/<name>`
//! (verified on CLI 2.1.310: a project skill appeared in the init event's
//! `skills` and `/kite-hello` piped to `claude -p` ran it). So Kite's job
//! is only: list, create, edit, delete, and suggest.
//!
//! Scopes:
//! - **Global** — `<config dir>/skills` (`~/.claude/skills` for the default
//!   login): available in every project.
//! - **Project** — `<project>/.claude/skills`: travels with the repo.
//!
//! Pure file operations; no Tauri, no store.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where a skill lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillScope {
    Global,
    Project,
    /// Reported by the CLI (built-in skills, plugin skills, slash
    /// commands) — listable and invokable, not editable from Kite.
    Builtin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub name: String,
    pub description: Option<String>,
    pub scope: SkillScope,
    /// `SKILL.md` path (none for built-ins).
    pub path: Option<String>,
    /// The instructions (markdown after the frontmatter).
    pub body: String,
}

/// Skills folder for a scope root: `<root>/skills` (global, root = CLI
/// config dir) or `<project>/.claude/skills`.
pub fn global_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("skills")
}

pub fn project_dir(project: &Path) -> PathBuf {
    project.join(".claude").join("skills")
}

/// Every readable `*/SKILL.md` under `dir`, sorted by name. Malformed files
/// are skipped (a broken skill shouldn't hide the rest).
pub fn list(dir: &Path, scope: SkillScope) -> Vec<Skill> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut skills: Vec<Skill> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let path = e.path().join("SKILL.md");
            let content = std::fs::read_to_string(&path).ok()?;
            let folder = e.file_name().to_string_lossy().into_owned();
            let (name, description, body) = parse(&content);
            Some(Skill {
                name: name.unwrap_or(folder),
                description,
                scope,
                path: Some(path.display().to_string()),
                body,
            })
        })
        .collect();
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

/// Split a SKILL.md into (frontmatter name, description, body). Handles
/// plain and quoted single-line values — what Claude Code's own skills use.
pub fn parse(content: &str) -> (Option<String>, Option<String>, String) {
    let Some(rest) = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))
    else {
        return (None, None, content.trim().to_string());
    };
    let Some(end) = rest.find("\n---") else {
        return (None, None, content.trim().to_string());
    };
    let (front, after) = rest.split_at(end);
    let body = after
        .trim_start_matches("\n---")
        .trim_start_matches(['\r', '\n'])
        .trim()
        .to_string();
    let field = |key: &str| {
        front.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix(':')?.trim();
            let v = v.trim_matches(|c| c == '"' || c == '\'');
            (!v.is_empty()).then(|| v.to_string())
        })
    };
    (field("name"), field("description"), body)
}

/// Skill names become folder names and `/commands`: lowercase letters,
/// digits and hyphens, starting with a letter, ≤ 64 chars.
pub fn validate_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if ok {
        Ok(())
    } else {
        Err("Use lowercase letters, numbers and hyphens, starting with a letter (e.g. release-notes)".into())
    }
}

/// Create or replace `<dir>/<name>/SKILL.md`.
pub fn write(
    dir: &Path,
    scope: SkillScope,
    name: &str,
    description: &str,
    body: &str,
) -> Result<Skill, String> {
    validate_name(name)?;
    let description = description.trim();
    if description.is_empty() {
        return Err("Describe when the agent should use this skill".into());
    }
    if body.trim().is_empty() {
        return Err("Write the skill's instructions".into());
    }
    let folder = dir.join(name);
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("Couldn't create {}: {e}", folder.display()))?;
    // Single-line description; quotes keep YAML happy with ':' inside.
    let desc = description.replace(['\n', '\r'], " ").replace('"', "'");
    let content = format!(
        "---\nname: {name}\ndescription: \"{desc}\"\n---\n\n{}\n",
        body.trim()
    );
    let path = folder.join("SKILL.md");
    std::fs::write(&path, content).map_err(|e| format!("Couldn't save {}: {e}", path.display()))?;
    Ok(Skill {
        name: name.into(),
        description: Some(desc),
        scope,
        path: Some(path.display().to_string()),
        body: body.trim().into(),
    })
}

/// Remove a skill folder Kite manages (`<dir>/<name>`). Refuses anything
/// that isn't a skill folder directly inside `dir`.
pub fn delete(dir: &Path, name: &str) -> Result<(), String> {
    validate_name(name)?;
    let folder = dir.join(name);
    if !folder.join("SKILL.md").is_file() {
        return Err(format!("No skill named {name}"));
    }
    std::fs::remove_dir_all(&folder)
        .map_err(|e| format!("Couldn't delete {}: {e}", folder.display()))
}

/// Skills whose description shares at least two meaningful words with
/// `text` (the composer draft), best first, at most `limit` — the
/// suggestion chips (6.f). Cheap and local on purpose: no model call per
/// keystroke.
pub fn suggest<'a>(skills: &'a [Skill], text: &str, limit: usize) -> Vec<&'a Skill> {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 3)
            .map(|w| w.to_lowercase())
            .filter(|w| !STOP.contains(&w.as_str()))
            .collect()
    };
    let draft = words(text);
    if draft.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, &Skill)> = skills
        .iter()
        .filter_map(|s| {
            let desc = words(&format!(
                "{} {}",
                s.name.replace('-', " "),
                s.description.as_deref().unwrap_or("")
            ));
            let hits = draft.iter().filter(|w| desc.contains(w)).count();
            (hits >= 2).then_some((hits, s))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.name.cmp(&b.1.name)));
    scored.into_iter().take(limit).map(|(_, s)| s).collect()
}

const STOP: &[&str] = &[
    "this", "that", "with", "from", "when", "what", "your", "have", "will", "into", "about",
    "them", "then", "they", "should", "would", "could", "please", "make", "need", "want", "skill",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "agent-skills-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parses_frontmatter_and_body() {
        let (n, d, b) = parse("---\nname: release-notes\ndescription: \"Write release notes: from git log\"\n---\n\nSteps here.\n");
        assert_eq!(
            (n.as_deref(), d.as_deref(), b.as_str()),
            (
                Some("release-notes"),
                Some("Write release notes: from git log"),
                "Steps here."
            )
        );
        let (n, d, b) = parse("just text");
        assert_eq!((n, d, b.as_str()), (None, None, "just text"));
    }

    #[test]
    fn write_list_delete_round_trip() {
        let dir = tmp();
        let s = write(
            &dir,
            SkillScope::Project,
            "kite-hello",
            "Greets: politely",
            "Reply hello",
        )
        .unwrap();
        assert!(Path::new(s.path.as_ref().unwrap()).ends_with("kite-hello/SKILL.md"));
        // A stray folder without SKILL.md and a broken file don't break listing.
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        let listed = list(&dir, SkillScope::Project);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].description.as_deref(), Some("Greets: politely"));
        assert_eq!(listed[0].body, "Reply hello");
        // The file is a real Claude skill: frontmatter round-trips.
        let raw = std::fs::read_to_string(s.path.unwrap()).unwrap();
        assert!(raw.starts_with("---\nname: kite-hello\ndescription: \"Greets: politely\"\n---"));

        assert!(delete(&dir, "nope").is_err());
        delete(&dir, "kite-hello").unwrap();
        assert!(list(&dir, SkillScope::Project).is_empty());
    }

    #[test]
    fn names_and_fields_are_validated() {
        let dir = tmp();
        for bad in ["", "Hello", "1st", "has space", "../escape", "a/b"] {
            assert!(
                write(&dir, SkillScope::Global, bad, "d", "b").is_err(),
                "{bad:?}"
            );
        }
        assert!(write(&dir, SkillScope::Global, "ok", "  ", "b").is_err());
        assert!(write(&dir, SkillScope::Global, "ok", "d", " ").is_err());
        assert!(delete(&dir, "../..").is_err(), "never deletes outside dir");
    }

    #[test]
    fn suggests_by_description_overlap() {
        let skill = |name: &str, d: &str| Skill {
            name: name.into(),
            description: Some(d.into()),
            scope: SkillScope::Global,
            path: None,
            body: String::new(),
        };
        let all = vec![
            skill(
                "release-notes",
                "Write release notes from the git history of a repository",
            ),
            skill("tweet-news", "Research technology news and draft tweets"),
        ];
        let names = |t: &str| {
            suggest(&all, t, 3)
                .into_iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("Draft the release notes for this repository"),
            vec!["release-notes"]
        );
        assert_eq!(
            names("find technology news and draft two tweets"),
            vec!["tweet-news"]
        );
        assert!(names("fix the login bug").is_empty());
    }
}
