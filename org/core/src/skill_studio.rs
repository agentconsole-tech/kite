//! Skill Studio rules (`skills/authoring`, `skills/versions`,
//! `skills/testing`; `ui/src/pages/SkillStudio.tsx`,
//! `server/src/services/company-skill*`). Pure: the text files a version
//! holds, checks on a draft before it's saved, `SKILL.md` frontmatter, a
//! content hash to spot source updates, line diffs between versions, and the
//! request a bounded test run gets. `org-store::skills` keeps versions and
//! test runs; `org-engine::skill_studio` writes the files.
//!
//! Kite differences: library skills are always writable (they're Kite's own
//! copies); repository and account skills are read-only and are **forked**
//! into the library under a new name. A version holds a skill's text files;
//! non-text files stay in the library folder as imported and aren't versioned.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{OrgError, Result};

/// Most text in one skill version (all files), in bytes.
pub const MAX_VERSION_BYTES: usize = 2 * 1024 * 1024;
/// Longest line count the diff compares exactly; longer files show as replaced.
const MAX_DIFF_LINES: usize = 4000;
/// Longest test request, in characters.
pub const MAX_TEST_INPUT: usize = 4000;

/// One text file of a skill.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillFile {
    /// Relative to the skill folder, `/`-separated.
    pub path: String,
    pub text: String,
}

/// A `SKILL.md` with frontmatter.
pub fn render_skill_md(name: &str, description: Option<&str>, body: &str) -> String {
    let mut out = format!("---\nname: {name}\n");
    if let Some(d) = description.map(str::trim).filter(|d| !d.is_empty()) {
        out.push_str(&format!("description: {}\n", d.replace('\n', " ")));
    }
    out.push_str("---\n\n");
    out.push_str(body.trim());
    out.push('\n');
    out
}

/// The `name:` in a `SKILL.md`'s frontmatter, if any.
pub fn frontmatter_name(skill_md: &str) -> Option<String> {
    let rest = skill_md
        .strip_prefix("---\n")
        .or_else(|| skill_md.strip_prefix("---\r\n"))?;
    let front = &rest[..rest.find("\n---")?];
    front
        .lines()
        .find_map(|l| {
            Some(
                l.strip_prefix("name")?
                    .strip_prefix(':')?
                    .trim()
                    .trim_matches(|c| c == '"' || c == '\'')
                    .to_string(),
            )
        })
        .filter(|n| !n.is_empty())
}

/// Replace (or add) the frontmatter `name:` so a fork carries its new name.
pub fn rename_skill_md(skill_md: &str, name: &str) -> String {
    let Some(rest) = skill_md.strip_prefix("---\n") else {
        return render_skill_md(name, None, skill_md);
    };
    let Some(end) = rest.find("\n---") else {
        return render_skill_md(name, None, skill_md);
    };
    let (front, after) = rest.split_at(end);
    let mut found = false;
    let lines: Vec<String> = front
        .lines()
        .map(|l| {
            if l.trim_start().starts_with("name:") {
                found = true;
                format!("name: {name}")
            } else {
                l.to_string()
            }
        })
        .collect();
    let mut front = lines.join("\n");
    if !found {
        front = format!("name: {name}\n{front}");
    }
    format!("---\n{front}{after}")
}

/// Check a draft before it's saved: at least a `SKILL.md`, safe unique paths,
/// within the size limit, and a frontmatter name equal to the skill's (a skill
/// is renamed by forking, never in place). Returns the files sorted by path.
pub fn check_draft(name: &str, files: &[SkillFile]) -> Result<Vec<SkillFile>> {
    let mut seen = BTreeSet::new();
    let mut total = 0;
    for f in files {
        let ok = crate::worktree::safe_relative(&f.path)
            && !f.path.is_empty()
            && f.path
                .split('/')
                .all(|p| !p.is_empty() && p != "." && p != ".." && p != ".git");
        if !ok {
            return Err(OrgError::invalid(format!(
                "{} isn't a path inside the skill folder",
                f.path
            )));
        }
        if !seen.insert(f.path.as_str()) {
            return Err(OrgError::invalid(format!("{} is listed twice", f.path)));
        }
        total += f.text.len();
    }
    if total > MAX_VERSION_BYTES {
        return Err(OrgError::invalid("A skill's text is limited to 2 MB"));
    }
    let skill_md = files
        .iter()
        .find(|f| f.path == "SKILL.md")
        .ok_or_else(|| OrgError::invalid("A skill needs a SKILL.md"))?;
    match frontmatter_name(&skill_md.text) {
        Some(n) if n == name => {}
        Some(n) => {
            return Err(OrgError::invalid(format!(
                "SKILL.md says its name is {n}, but this skill is {name}. To rename it, fork it."
            )))
        }
        None => {
            return Err(OrgError::invalid(
                "SKILL.md needs frontmatter with its name (---\\nname: …\\n---)",
            ))
        }
    }
    let mut out = files.to_vec();
    out.sort();
    Ok(out)
}

/// A stable hash of a set of files (paths and text), to tell whether a source changed.
pub fn files_hash(files: &[SkillFile]) -> String {
    // FNV-1a 64: stable across builds, no extra dependency; this only spots change.
    let mut sorted: Vec<&SkillFile> = files.iter().collect();
    sorted.sort();
    let mut h: u64 = 0xcbf29ce484222325;
    for f in sorted {
        for b in f.path.bytes().chain([0]).chain(f.text.bytes()).chain([0]) {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

/// How a line differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LineKind {
    Same,
    Added,
    Removed,
}

/// One line of a diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: LineKind,
    pub text: String,
}

/// What happened to a file between two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileChange {
    Added,
    Removed,
    Changed,
}

/// One file's diff. Unchanged files aren't listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub path: String,
    pub change: FileChange,
    pub added: usize,
    pub removed: usize,
    /// Changed lines with up to 2 lines of context around each; `None` stands
    /// for skipped unchanged lines (shown as "…").
    pub lines: Vec<Option<DiffLine>>,
}

/// Line diff by longest common subsequence (exact up to 4000 lines a side).
pub fn diff_lines(old: &str, new: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    if a.len() > MAX_DIFF_LINES || b.len() > MAX_DIFF_LINES {
        return a
            .iter()
            .map(|l| DiffLine {
                kind: LineKind::Removed,
                text: l.to_string(),
            })
            .chain(b.iter().map(|l| DiffLine {
                kind: LineKind::Added,
                text: l.to_string(),
            }))
            .collect();
    }
    let (n, m) = (a.len(), b.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            out.push(DiffLine {
                kind: LineKind::Same,
                text: a[i].into(),
            });
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            out.push(DiffLine {
                kind: LineKind::Added,
                text: b[j].into(),
            });
            j += 1;
        } else {
            out.push(DiffLine {
                kind: LineKind::Removed,
                text: a[i].into(),
            });
            i += 1;
        }
    }
    out
}

fn with_context(lines: Vec<DiffLine>) -> Vec<Option<DiffLine>> {
    let keep: Vec<bool> = (0..lines.len())
        .map(|i| {
            (i.saturating_sub(2)..=(i + 2).min(lines.len().saturating_sub(1)))
                .any(|k| lines[k].kind != LineKind::Same)
        })
        .collect();
    let mut out = Vec::new();
    for (i, l) in lines.into_iter().enumerate() {
        if keep[i] {
            out.push(Some(l));
        } else if out.last().is_some_and(Option::is_some) || (i == 0) {
            out.push(None);
        }
    }
    out
}

/// What changed from `old` to `new`, file by file (sorted by path).
pub fn diff_files(old: &[SkillFile], new: &[SkillFile]) -> Vec<FileDiff> {
    let a: BTreeMap<&str, &str> = old
        .iter()
        .map(|f| (f.path.as_str(), f.text.as_str()))
        .collect();
    let b: BTreeMap<&str, &str> = new
        .iter()
        .map(|f| (f.path.as_str(), f.text.as_str()))
        .collect();
    let paths: BTreeSet<&str> = a.keys().chain(b.keys()).copied().collect();
    let mut out = Vec::new();
    for p in paths {
        let (change, lines) = match (a.get(p), b.get(p)) {
            (Some(x), Some(y)) if x == y => continue,
            (Some(x), Some(y)) => (FileChange::Changed, diff_lines(x, y)),
            (None, Some(y)) => (FileChange::Added, diff_lines("", y)),
            (Some(x), None) => (FileChange::Removed, diff_lines(x, "")),
            (None, None) => continue,
        };
        let added = lines.iter().filter(|l| l.kind == LineKind::Added).count();
        let removed = lines.iter().filter(|l| l.kind == LineKind::Removed).count();
        out.push(FileDiff {
            path: p.into(),
            change,
            added,
            removed,
            lines: with_context(lines),
        });
    }
    out
}

/// The task text a bounded Studio test run gets.
pub fn test_request(skill: &str, version: i64, input: &str) -> Result<String> {
    let input = input.trim();
    if input.is_empty() {
        return Err(OrgError::invalid(
            "Say what the test should ask the skill to do",
        ));
    }
    if input.chars().count() > MAX_TEST_INPUT {
        return Err(OrgError::invalid(format!(
            "A test request is limited to {MAX_TEST_INPUT} characters"
        )));
    }
    Ok(format!(
        "This is a Skill Studio test of the skill `{skill}` (version {version}). Use that skill for the request below, \
         then put the result in your final message. Don't start, change or hand off other work.\n\nRequest:\n{input}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, text: &str) -> SkillFile {
        SkillFile {
            path: path.into(),
            text: text.into(),
        }
    }

    #[test]
    fn skill_md_is_written_read_and_renamed() {
        let md = render_skill_md(
            "release-notes",
            Some("Write notes\nfrom commits"),
            "  Do it.  ",
        );
        assert_eq!(
            md,
            "---\nname: release-notes\ndescription: Write notes from commits\n---\n\nDo it.\n"
        );
        assert_eq!(frontmatter_name(&md).as_deref(), Some("release-notes"));
        let renamed = rename_skill_md(&md, "release-notes-2");
        assert_eq!(
            frontmatter_name(&renamed).as_deref(),
            Some("release-notes-2")
        );
        assert!(
            renamed.contains("description: Write notes from commits")
                && renamed.ends_with("Do it.\n")
        );
        assert_eq!(
            frontmatter_name(&rename_skill_md("just a body", "x")).as_deref(),
            Some("x")
        );
        assert_eq!(frontmatter_name("no frontmatter"), None);
    }

    #[test]
    fn drafts_need_a_matching_skill_md_and_safe_paths() {
        let md = render_skill_md("notes", None, "body");
        assert_eq!(
            check_draft("notes", &[f("ref/a.md", "x"), f("SKILL.md", &md)]).unwrap()[0].path,
            "SKILL.md",
            "sorted"
        );
        assert!(check_draft("notes", &[f("a.md", "x")])
            .unwrap_err()
            .to_string()
            .contains("needs a SKILL.md"));
        assert!(check_draft("other", &[f("SKILL.md", &md)])
            .unwrap_err()
            .to_string()
            .contains("fork it"));
        assert!(check_draft("notes", &[f("SKILL.md", &md), f("../x", "")]).is_err());
        assert!(check_draft("notes", &[f("SKILL.md", &md), f("a//b", "")]).is_err());
        assert!(check_draft("notes", &[f("SKILL.md", &md), f("SKILL.md", &md)]).is_err());
        assert!(check_draft("notes", &[f("SKILL.md", "plain")]).is_err());
    }

    #[test]
    fn the_hash_follows_content_not_order() {
        let a = [f("a", "1"), f("b", "2")];
        let b = [f("b", "2"), f("a", "1")];
        assert_eq!(files_hash(&a), files_hash(&b));
        assert_ne!(files_hash(&a), files_hash(&[f("a", "1"), f("b", "3")]));
        assert_ne!(files_hash(&[f("ab", "")]), files_hash(&[f("a", "b")]));
    }

    #[test]
    fn diffs_show_changes_with_context() {
        let lines = diff_lines("a\nb\nc", "a\nc\nd");
        let kinds: Vec<_> = lines.iter().map(|l| (l.kind, l.text.as_str())).collect();
        assert_eq!(
            kinds,
            [
                (LineKind::Same, "a"),
                (LineKind::Removed, "b"),
                (LineKind::Same, "c"),
                (LineKind::Added, "d")
            ]
        );

        let long_old: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let long_new = long_old.replace("line 10\n", "line ten\n");
        let d = diff_files(
            &[f("SKILL.md", &long_old), f("gone.md", "x")],
            &[f("SKILL.md", &long_new), f("new.md", "y")],
        );
        assert_eq!(
            d.iter()
                .map(|x| (x.path.as_str(), x.change))
                .collect::<Vec<_>>(),
            [
                ("SKILL.md", FileChange::Changed),
                ("gone.md", FileChange::Removed),
                ("new.md", FileChange::Added)
            ]
        );
        let skill = &d[0];
        assert_eq!((skill.added, skill.removed), (1, 1));
        assert!(
            skill.lines.len() < 10,
            "only context around the change: {:?}",
            skill.lines
        );
        assert!(
            skill.lines.first().unwrap().is_none() && skill.lines.last().unwrap().is_none(),
            "skipped runs are marked"
        );
        assert!(diff_files(&[f("a", "1")], &[f("a", "1")]).is_empty());
    }

    #[test]
    fn a_test_request_is_bounded_and_names_the_version() {
        let r = test_request("notes", 3, "Summarise the last release").unwrap();
        assert!(r.contains("`notes` (version 3)") && r.contains("Summarise the last release"));
        assert!(test_request("notes", 1, "  ").is_err());
        assert!(test_request("notes", 1, &"x".repeat(MAX_TEST_INPUT + 1)).is_err());
    }
}
