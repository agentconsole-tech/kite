//! DTOs shared by the Tauri layer and the editor window. Field names are
//! camelCase, matching every other Kite payload.

use serde::{Deserialize, Serialize};

/// Everything the editor window needs to render its header and start work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorContext {
    /// Opaque token the webview passes back on every file command.
    pub root_id: String,
    /// Stable key for this root's local session: `task:<id>` or `project:<id>`.
    pub source_key: String,
    /// `task` (a task's worktree) or `project` (a repository folder).
    pub root_kind: String,
    /// The task this root belongs to; `None` for a project folder.
    pub task_id: Option<String>,
    pub identifier: String,
    pub title: String,
    pub company: String,
    /// The agent that owns the task, when one is assigned.
    pub agent: Option<String>,
    pub branch: Option<String>,
    /// The branch the task's work will be merged into, when known.
    pub base: Option<String>,
    pub read_only: bool,
}

/// One entry of a folder listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorEntry {
    pub name: String,
    /// Relative to the root (`""` is the root itself).
    pub path: String,
    pub is_dir: bool,
}

/// A file opened for editing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorFile {
    pub path: String,
    pub size: u64,
    /// Milliseconds since the Unix epoch, for conflict checks and display.
    pub mtime_ms: i64,
    /// SHA-256 of the bytes on disk; the save command checks this.
    pub hash: String,
    /// `None` for binary files and files over the editable cap.
    pub text: Option<String>,
    pub binary: bool,
    /// The file's line ending, preserved on save (`\n` or `\r\n`).
    pub line_ending: String,
    /// The file starts with a UTF-8 BOM; put it back on save.
    pub bom: bool,
    /// Over the soft cap (2 MB or 50k lines): no syntax or minimap.
    pub large: bool,
    /// Cut at the editable cap (10 MB).
    pub truncated: bool,
    /// Binary, too large, or the root was opened read-only.
    pub read_only: bool,
    /// A short sentence for the window's banner, when there is one.
    pub notice: Option<String>,
}

/// The result of a save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorSaved {
    pub mtime_ms: i64,
    pub hash: String,
}
