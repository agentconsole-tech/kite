//! One error type for the whole org engine. Variants map to how the UI and
//! agents should react, mirroring HTTP semantics (404, 409,
//! 422, 403) without HTTP. Messages are written for the person reading
//! them: they name the rejected action and the reason.

use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};

/// Every error the org engine returns, by how the caller should react.
///
/// Serialized as `{ kind, message | what, holder?, plain, fix }`: the variant
/// fields as before, plus [`OrgError::plain`]'s sentence and fix so the app
/// shows people a readable line instead of an engine message (a SQLite or OS
/// error). Deserializing ignores `plain` and `fix`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OrgError {
    /// The record doesn't exist (or isn't visible to this actor).
    #[error("{what} not found")]
    NotFound { what: String },

    /// Someone else got there first: checkout owned by another agent, a
    /// stale status version, a duplicate. Carries who or what holds it.
    #[error("{message}")]
    Conflict {
        message: String,
        holder: Option<String>,
    },

    /// The request is well-formed but breaks a rule (invalid transition,
    /// cycle in the org tree, cross-org link).
    #[error("{message}")]
    Invalid { message: String },

    /// The actor isn't allowed to do this.
    #[error("{message}")]
    Forbidden { message: String },

    /// The database itself failed (disk full, corrupt file). Not the
    /// caller's fault; shown as "Something went wrong saving…".
    #[error("Storage error: {message}")]
    Storage { message: String },
}

impl OrgError {
    /// `what` (e.g. "Task") doesn't exist or isn't visible.
    pub fn not_found(what: impl Into<String>) -> Self {
        Self::NotFound { what: what.into() }
    }
    /// Lost a race; `holder` names who or what holds it, if known.
    pub fn conflict(message: impl Into<String>, holder: Option<String>) -> Self {
        Self::Conflict {
            message: message.into(),
            holder,
        }
    }
    /// Breaks a rule; `message` says which, for the person reading it.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid {
            message: message.into(),
        }
    }
    /// The actor isn't allowed to do this.
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::Forbidden {
            message: message.into(),
        }
    }
    /// The database failed.
    pub fn storage(message: impl Into<String>) -> Self {
        Self::Storage {
            message: message.into(),
        }
    }
}

/// A next step the app can offer as a button under an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorFix {
    /// Settings → Diagnostics: database, folders, Keychain, background loops.
    OpenDiagnostics,
    /// Settings → Agents: which agent CLIs are installed and signed in.
    OpenAgentSettings,
}

/// `needle`s are lowercase; `hay` is already lowercased.
fn any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

impl OrgError {
    /// The sentence to show a person, and the button that would help, if any.
    ///
    /// Common engine and OS failures (a locked or full database, a missing or
    /// signed-out agent CLI, no network, a duplicate name) become a plain
    /// sentence; any storage failure is never shown raw. Messages the engine
    /// already writes for people (rule breaks, conflicts, permissions) pass
    /// through unchanged. The raw text stays in `message` for details.
    pub fn plain(&self) -> (String, Option<ErrorFix>) {
        let raw = self.to_string();
        let low = raw.to_lowercase();
        let cli = any(&low, &["claude", "codex", "opencode", "agent cli"]);
        if cli
            && any(
                &low,
                &[
                    "command not found",
                    "no such file or directory",
                    "not installed",
                    "couldn't find",
                ],
            )
        {
            return (
                "Kite can't find your agent CLI (Claude Code). Install it, or point Kite at it in Settings → Agents.".into(),
                Some(ErrorFix::OpenAgentSettings),
            );
        }
        if any(
            &low,
            &[
                "not logged in",
                "please run /login",
                "invalid api key",
                "authentication_error",
                "oauth token has expired",
            ],
        ) {
            return (
                "Your agent CLI isn't signed in. Open a terminal, run `claude`, and sign in, then try again.".into(),
                Some(ErrorFix::OpenAgentSettings),
            );
        }
        if any(
            &low,
            &[
                "error sending request",
                "connection refused",
                "dns error",
                "network is unreachable",
                "failed to lookup address",
            ],
        ) {
            return (
                "Kite couldn't reach the network. Check your connection and try again.".into(),
                None,
            );
        }
        if any(&low, &["unique constraint failed"]) {
            return (
                "That already exists. Pick a different name and try again.".into(),
                None,
            );
        }
        if any(&low, &["foreign key constraint failed"]) {
            return (
                "Something this refers to was just deleted. Reload the page and try again.".into(),
                None,
            );
        }
        if any(&low, &["timed out", "deadline has elapsed"])
            && !matches!(self, OrgError::Invalid { .. })
        {
            return (
                "That took too long and was stopped. Try again.".into(),
                None,
            );
        }
        match self {
            OrgError::NotFound { what } => (
                format!(
                    "This {} isn't here any more. It may have been deleted, or it belongs to another company.",
                    what.to_lowercase()
                ),
                None,
            ),
            OrgError::Storage { .. } => {
                if any(&low, &["database is locked", "database table is locked", "busy"]) {
                    ("Kite was busy saving something else. Try again in a moment.".into(), None)
                } else if any(&low, &["no space left", "disk is full", "database or disk is full"]) {
                    ("Your disk is full, so Kite couldn't save. Free some space and try again.".into(), None)
                } else if any(&low, &["malformed", "corrupt", "not a database"]) {
                    (
                        "Kite's data file looks damaged. Check it in Settings → Diagnostics before doing more.".into(),
                        Some(ErrorFix::OpenDiagnostics),
                    )
                } else if any(&low, &["readonly", "read-only", "unable to open database", "permission denied"]) {
                    (
                        "Kite can't write to its data folder. Settings → Diagnostics shows what's wrong.".into(),
                        Some(ErrorFix::OpenDiagnostics),
                    )
                } else if any(&low, &["panicked", "joinerror", "cancelled"]) {
                    (
                        "Something inside Kite stopped unexpectedly. Try again; if it keeps happening, check Settings → Diagnostics.".into(),
                        Some(ErrorFix::OpenDiagnostics),
                    )
                } else {
                    (
                        "Kite couldn't save or read that. Try again; if it keeps happening, check Settings → Diagnostics.".into(),
                        Some(ErrorFix::OpenDiagnostics),
                    )
                }
            }
            _ => (raw, None),
        }
    }
}

impl Serialize for OrgError {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let (plain, fix) = self.plain();
        let mut st = s.serialize_struct("OrgError", 5)?;
        match self {
            OrgError::NotFound { what } => {
                st.serialize_field("kind", "notFound")?;
                st.serialize_field("what", what)?;
            }
            OrgError::Conflict { message, holder } => {
                st.serialize_field("kind", "conflict")?;
                st.serialize_field("message", message)?;
                st.serialize_field("holder", holder)?;
            }
            OrgError::Invalid { message } => {
                st.serialize_field("kind", "invalid")?;
                st.serialize_field("message", message)?;
            }
            OrgError::Forbidden { message } => {
                st.serialize_field("kind", "forbidden")?;
                st.serialize_field("message", message)?;
            }
            OrgError::Storage { message } => {
                st.serialize_field("kind", "storage")?;
                st.serialize_field("message", message)?;
            }
        }
        st.serialize_field("plain", &plain)?;
        st.serialize_field("fix", &fix)?;
        st.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_failures_read_as_plain_sentences() {
        let (t, f) = OrgError::storage("database is locked").plain();
        assert!(t.starts_with("Kite was busy"), "{t}");
        assert_eq!(f, None);
        let (t, f) = OrgError::storage("UNIQUE constraint failed: skills.name").plain();
        assert!(t.starts_with("That already exists"), "{t}");
        assert_eq!(f, None);
        let (t, f) = OrgError::storage("attempt to write a readonly database").plain();
        assert!(t.contains("data folder"), "{t}");
        assert_eq!(f, Some(ErrorFix::OpenDiagnostics));
        let (t, _) = OrgError::storage("task 12 panicked").plain();
        assert!(!t.contains("panicked"), "{t}");
        let (_, f) = OrgError::invalid("claude: command not found").plain();
        assert_eq!(f, Some(ErrorFix::OpenAgentSettings));
        let (_, f) = OrgError::invalid("Not logged in · Please run /login").plain();
        assert_eq!(f, Some(ErrorFix::OpenAgentSettings));
        let (t, _) = OrgError::not_found("Task").plain();
        assert!(t.starts_with("This task isn't here"), "{t}");
        // Messages already written for people pass through.
        let (t, f) = OrgError::invalid("A task can't be its own parent").plain();
        assert_eq!((t.as_str(), f), ("A task can't be its own parent", None));
    }

    #[test]
    fn wire_shape_keeps_the_variant_and_adds_plain() {
        let e = OrgError::conflict("Taken", Some("Ada".into()));
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["kind"], "conflict");
        assert_eq!(v["holder"], "Ada");
        assert_eq!(v["plain"], "Taken");
        assert!(v["fix"].is_null());
        assert_eq!(serde_json::from_value::<OrgError>(v).unwrap(), e);
        let v = serde_json::to_value(OrgError::storage("disk I/O error")).unwrap();
        assert_eq!(v["fix"], "openDiagnostics");
        assert_eq!(
            serde_json::from_value::<OrgError>(v).unwrap(),
            OrgError::storage("disk I/O error")
        );
    }
}

/// `Result` with [`OrgError`] as the default error.
pub type Result<T, E = OrgError> = std::result::Result<T, E>;
