//! Kite Code's language-server manager.
//!
//! E0 only establishes the crate so the workspace and the Tauri bindings exist.
//! E5 adds the server registry, JSON-RPC framing, document sync and the
//! event bridge described in `plan/editor/01-architecture.md` §6.

/// The milestone this crate is waiting on.
pub const PHASE: &str = "E0";
