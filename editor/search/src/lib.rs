//! Kite Code's project search and quick-open ranking.
//!
//! E0 only establishes the crate so the workspace and the Tauri bindings exist.
//! E4 adds the `ignore` walker, grep matching, caps and cancellation described
//! in `plan/editor/01-architecture.md` §7.

/// The milestone this crate is waiting on.
pub const PHASE: &str = "E0";
