//! Feedback on agent output (`cli-operations/feedback-export`;
//! `server/src/services/feedback.ts`, `feedback-redaction.ts`,
//! `cli/src/commands/client/feedback.ts`). Pure: votes, report filters, the
//! trace's shape, and redaction applied before anything leaves the database.
//!
//! The Board votes up or down on an agent's comment (one vote per person per
//! comment, changeable). A trace is that comment with the task, agent and run
//! around it and up to 3 comments of context. Exports are local folders only:
//! Kite has no feedback upload, so exporting never shares anything.

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{OrgError, Result, Timestamp};

/// Comments of context kept before the voted one.
pub const CONTEXT_COMMENTS: usize = 3;
/// Longest voted text kept in a trace, in characters.
pub const MAX_PRIMARY_CHARS: usize = 8000;
/// Longest context comment kept, in characters.
pub const MAX_CONTEXT_CHARS: usize = 3000;
/// Longest reason a vote takes.
pub const MAX_REASON_CHARS: usize = 1000;
/// Report and trace format versions.
pub const REPORT_FORMAT: &str = "kite.feedback/1";

/// Up or down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Vote {
    Up,
    Down,
}

impl Vote {
    /// As stored.
    pub fn as_str(self) -> &'static str {
        match self {
            Vote::Up => "up",
            Vote::Down => "down",
        }
    }

    /// From storage.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "up" => Some(Vote::Up),
            "down" => Some(Vote::Down),
            _ => None,
        }
    }
}

/// Which votes a report or export takes. Empty = all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FeedbackFilter {
    pub vote: Option<Vote>,
    pub task_id: Option<String>,
    pub project_id: Option<String>,
    pub agent_id: Option<String>,
    pub from: Option<Timestamp>,
    pub to: Option<Timestamp>,
}

impl FeedbackFilter {
    /// Refuse a range that ends before it starts.
    pub fn check(&self) -> Result<()> {
        if let (Some(f), Some(t)) = (self.from, self.to) {
            if t < f {
                return Err(OrgError::invalid(
                    "The end of the range is before its start",
                ));
            }
        }
        Ok(())
    }
}

/// Clean a vote's reason: trimmed, empty → none, bounded.
pub fn clean_reason(reason: Option<&str>) -> Result<Option<String>> {
    let r = reason.map(str::trim).filter(|r| !r.is_empty());
    if r.is_some_and(|r| r.chars().count() > MAX_REASON_CHARS) {
        return Err(OrgError::invalid(format!(
            "A reason is limited to {MAX_REASON_CHARS} characters"
        )));
    }
    Ok(r.map(str::to_string))
}

fn patterns() -> &'static [(Regex, &'static str)] {
    static P: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    P.get_or_init(|| {
        [
            (r"sk-[A-Za-z0-9_\-]{16,}", "[api key]"),
            (r"ka_[A-Za-z0-9_\-]{16,}", "[kite key]"),
            (r"gh[pousr]_[A-Za-z0-9]{20,}", "[github token]"),
            (r"xox[abprs]-[A-Za-z0-9\-]{10,}", "[slack token]"),
            (r"AKIA[0-9A-Z]{16}", "[aws key]"),
            (r"(?i)bearer\s+[A-Za-z0-9._\-]{16,}", "Bearer [token]"),
            (
                r"eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}",
                "[jwt]",
            ),
            (
                r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----",
                "[private key]",
            ),
        ]
        .into_iter()
        .map(|(p, r)| (Regex::new(p).expect("valid redaction pattern"), r))
        .collect()
    })
}

/// Remove token- and key-shaped text and cut to `max` characters. Returns the
/// text and how many things were removed. (Values from the company's secret
/// vault never reach comments; this catches what an agent or person pasted.)
pub fn redact(text: &str, max: usize) -> (String, usize) {
    let mut out = text.to_string();
    let mut n = 0;
    for (re, with) in patterns() {
        n += re.find_iter(&out).count();
        out = re.replace_all(&out, *with).into_owned();
    }
    if out.chars().count() > max {
        out = format!("{}…", out.chars().take(max).collect::<String>());
    }
    (out, n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    #[test]
    fn tokens_are_removed_and_counted() {
        let (t, n) = redact("use sk-abcdefghijklmnop1234 and Authorization: Bearer abcdefghijklmnopqrstuv, ghp_abcdefghijklmnopqrstuvwx", 1000);
        assert_eq!(n, 3);
        assert!(
            !t.contains("sk-abc") && !t.contains("ghp_") && t.contains("Bearer [token]"),
            "{t}"
        );
        let (t, n) = redact(
            "-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----",
            1000,
        );
        assert_eq!((t.as_str(), n), ("[private key]", 1));
        assert_eq!(redact("plain words", 1000), ("plain words".into(), 0));
        assert_eq!(redact("abcdef", 3).0, "abc…");
    }

    #[test]
    fn filters_and_reasons_are_checked() {
        let at = |d| Utc.with_ymd_and_hms(2026, 11, d, 0, 0, 0).unwrap();
        assert!(FeedbackFilter {
            from: Some(at(5)),
            to: Some(at(1)),
            ..Default::default()
        }
        .check()
        .is_err());
        assert!(FeedbackFilter::default().check().is_ok());
        assert_eq!(clean_reason(Some("  ")).unwrap(), None);
        assert!(clean_reason(Some(&"x".repeat(MAX_REASON_CHARS + 1))).is_err());
        assert_eq!(Vote::parse("down"), Some(Vote::Down));
    }
}
