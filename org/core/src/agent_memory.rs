//! Agent memory on disk: every agent's memory is also kept as Markdown files
//! in one folder Kite assigns it, `<app data>/org/memory/<org id>/<agent id>/`.
//! Kite-native (no V1 org equivalent).
//!
//! An agent's memory is what it carries from one task to the next:
//! - **Running notes** (`notes.md`), every agent, written with `note_write`.
//! - **Repo knowledge** (`repo-knowledge.md`), repo agents only, written with
//!   `repo_knowledge_write`.
//!
//! The database stays the record (caps, Ledger, prompts); the files mirror it
//! after every write, and an edit made to a file outside Kite is taken in the
//! next time Kite reads that memory (its Memory tab, a prompt, a read tool) when
//! the file is newer than the stored copy. A file over its cap is not taken in
//! and is left as it is, so nothing typed there is lost.
//!
//! The folder is named by ids, so renaming an agent or company never moves it.
//! Agents can't reach it directly: it's a protected path for their runs, so
//! their memory changes only through the tools (capped and recorded).
//!
//! This module holds the pure parts. No I/O.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{OrgError, Result};
use crate::model::Timestamp;

/// One kind of agent memory, each kept in its own file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryKind {
    /// Running notes (every agent): `notes.md`.
    Notes,
    /// Repo knowledge (repo agents only): `repo-knowledge.md`.
    RepoKnowledge,
}

impl MemoryKind {
    /// Both kinds, in the order they're shown (repo knowledge first for a repo agent).
    pub const ALL: [MemoryKind; 2] = [MemoryKind::RepoKnowledge, MemoryKind::Notes];

    /// The file this memory lives in, inside the agent's memory folder.
    pub fn file_name(self) -> &'static str {
        match self {
            MemoryKind::Notes => "notes.md",
            MemoryKind::RepoKnowledge => "repo-knowledge.md",
        }
    }

    /// Its name on screen.
    pub fn label(self) -> &'static str {
        match self {
            MemoryKind::Notes => "Running notes",
            MemoryKind::RepoKnowledge => "Repo knowledge",
        }
    }

    /// One line on what it holds and how the agent keeps it.
    pub fn about(self) -> &'static str {
        match self {
            MemoryKind::Notes => {
                "Durable facts the agent keeps for itself across tasks. In every prompt; it rewrites them with `note_write`."
            }
            MemoryKind::RepoKnowledge => {
                "What the agent knows about its repository. In every new chat; it rewrites it with `repo_knowledge_write`."
            }
        }
    }

    /// The longest it may be, in characters (over is refused, never cut).
    pub fn limit(self) -> usize {
        match self {
            MemoryKind::Notes => crate::intake::MAX_NOTE_CHARS,
            MemoryKind::RepoKnowledge => crate::repo_agents::MAX_KNOWLEDGE_CHARS,
        }
    }

    /// The agent tool that writes it.
    pub fn tool(self) -> &'static str {
        match self {
            MemoryKind::Notes => "note_write",
            MemoryKind::RepoKnowledge => "repo_knowledge_write",
        }
    }
}

/// One id as a folder name: refused when it could leave the memory root.
fn id_part(id: &str) -> Result<&str> {
    let ok = !id.is_empty()
        && id != "."
        && id != ".."
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(id)
    } else {
        Err(OrgError::invalid(format!("`{id}` can't name a memory folder")))
    }
}

/// The agent's memory folder under `root` (`<app data>/org/memory`):
/// `root/<org id>/<agent id>`. Ids that aren't plain (letters, digits, `-`,
/// `_`) are refused, so the folder never leaves `root`.
pub fn agent_folder(root: &Path, org_id: &str, agent_id: &str) -> Result<PathBuf> {
    Ok(root.join(id_part(org_id)?).join(id_part(agent_id)?))
}

/// What the file holds for a stored body: the trimmed text and one newline,
/// or nothing for empty memory.
pub fn file_text(body: &str) -> String {
    let body = body.trim();
    if body.is_empty() {
        String::new()
    } else {
        format!("{body}\n")
    }
}

/// Should the file's text replace the stored memory? Only when it says
/// something different (whitespace at the ends aside) **and** the file was
/// changed after the memory was last stored. With nothing stored yet, any
/// different file wins; a file with no known time never does.
pub fn disk_edit_wins(
    disk: &str,
    stored: &str,
    disk_modified: Option<Timestamp>,
    stored_at: Option<Timestamp>,
) -> bool {
    if disk.trim() == stored.trim() {
        return false;
    }
    match (disk_modified, stored_at) {
        (Some(d), Some(s)) => d > s,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    #[test]
    fn the_folder_is_ids_under_the_root() {
        let root = Path::new("/data/org/memory");
        assert_eq!(
            agent_folder(root, "org-1", "agent_2").unwrap(),
            PathBuf::from("/data/org/memory/org-1/agent_2")
        );
        for bad in ["", ".", "..", "a/b", "../x", "-rf", "a b", "a\\b"] {
            assert!(agent_folder(root, bad, "a").is_err(), "{bad}");
            assert!(agent_folder(root, "o", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn files_hold_trimmed_text_and_one_newline() {
        assert_eq!(file_text("  ## Purpose\nPay \n\n"), "## Purpose\nPay\n");
        assert_eq!(file_text(" \n "), "");
    }

    #[test]
    fn a_newer_different_file_wins_and_nothing_else_does() {
        let now = Utc::now();
        let later = Some(now + Duration::seconds(5));
        assert!(disk_edit_wins("new", "old", later, Some(now)));
        assert!(!disk_edit_wins("new", "old", Some(now - Duration::seconds(5)), Some(now)));
        assert!(!disk_edit_wins("same\n", " same", later, Some(now)));
        assert!(disk_edit_wins("first", "", later, None));
        assert!(!disk_edit_wins("x", "y", None, Some(now)));
    }

    #[test]
    fn kinds_name_their_files_limits_and_tools() {
        assert_eq!(MemoryKind::Notes.file_name(), "notes.md");
        assert_eq!(MemoryKind::RepoKnowledge.file_name(), "repo-knowledge.md");
        assert_eq!(MemoryKind::Notes.limit(), crate::intake::MAX_NOTE_CHARS);
        assert_eq!(MemoryKind::RepoKnowledge.tool(), "repo_knowledge_write");
    }
}
