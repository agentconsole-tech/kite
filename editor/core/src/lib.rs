//! Kite Code's UI-free editor primitives.
//!
//! The Tauri layer (`app/src-tauri/src/editor.rs`) issues a **root token** from a
//! task worktree or project folder; every file operation takes that token and a
//! relative path. This crate resolves the path, refuses escapes and `.git`, and
//! reads/writes with conflict detection. It knows nothing about Tauri or React.
//!
//! See `plan/editor/01-architecture.md` §3–§5.

/// File read, atomic write, hashing and conflict detection.
pub mod files;
/// Read-only git queries for the editor header.
pub mod git;
/// Data transfer objects shared with the editor window.
pub mod model;
/// Root-relative path resolution that cannot escape the root.
pub mod paths;
/// Recursive, debounced file watching for one root.
pub mod watch;

pub use model::{EditorContext, EditorEntry, EditorFile, EditorSaved};
