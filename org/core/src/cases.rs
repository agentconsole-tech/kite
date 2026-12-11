//! Cases and status cards: pure rules (`doc/SPEC.md` cases,
//! `server/src/services/case-handoffs.ts`, `server/src/services/status-cards.ts`; features
//! `cases/*`, `status-cards/*`).
//!
//! - **A case** is a structured record: a type, fields, parent and children, and work.
//!   One primary task moves between agents through handoffs, so its history stays in
//!   one place. An open case alone never makes anyone work.
//! - **Details read as dotted paths:** nested objects become `a.b`, an array with one
//!   object leaves out the index (`items.qty`), and several keep it (`items[0].qty`).
//! - **A status card's summary is only as new as its last success.** A failed refresh
//!   keeps the old text and says so, so stale is never mistaken for current.
//!
//! A card watches what one search query finds, not compiled
//! queries, and it refreshes only when asked or daily if chosen. Every refresh is a paid
//! agent run, so nothing refreshes on change by itself.

use chrono::NaiveDate;
use serde::Serialize;
use serde_json::Value;

use crate::error::{OrgError, Result};

/// Local hour from which daily cards refresh.
pub const CARD_REFRESH_HOUR: u32 = 7;
/// Tasks a card shows its agent, so one broad query can't fill the prompt.
pub const MAX_WATCHED: usize = 50;

str_enum! {
    /// Where a case stands.
    CaseStatus { Draft => "draft", Active => "active", Waiting => "waiting", Done => "done", Cancelled => "cancelled" }
}

impl CaseStatus {
    /// `done` and `cancelled`: closed, though they can be reopened.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }
}

str_enum! {
    /// When a card refreshes by itself.
    CardRefresh { Manual => "manual", Daily => "daily" }
}

str_enum! {
    /// What a card is doing.
    CardState {
        Idle => "idle",
        Refreshing => "refreshing",
        /// The last refresh failed; any summary shown is from before that.
        Failed => "failed",
    }
}

/// Is a daily card due? Once per local day, from [`CARD_REFRESH_HOUR`].
pub fn card_due(policy: CardRefresh, last: Option<NaiveDate>, today: NaiveDate, hour: u32) -> bool {
    policy == CardRefresh::Daily && hour >= CARD_REFRESH_HOUR && last.is_none_or(|d| d < today)
}

/// One row of a case's details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldRow {
    pub key: String,
    pub value: String,
}

fn walk(path: &str, v: &Value, out: &mut Vec<FieldRow>) {
    match v {
        Value::Object(map) => {
            for (k, x) in map {
                let next = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                walk(&next, x, out);
            }
        }
        Value::Array(items) if items.iter().any(Value::is_object) => {
            if let [only] = items.as_slice() {
                walk(path, only, out);
            } else {
                for (i, x) in items.iter().enumerate() {
                    walk(&format!("{path}[{i}]"), x, out);
                }
            }
        }
        Value::Array(items) => out.push(FieldRow {
            key: path.to_string(),
            value: items.iter().map(scalar).collect::<Vec<_>>().join(", "),
        }),
        other => out.push(FieldRow {
            key: path.to_string(),
            value: scalar(other),
        }),
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "—".to_string(),
        other => other.to_string(),
    }
}

/// A case's fields as rows of dotted paths.
pub fn flatten_fields(fields: &Value) -> Vec<FieldRow> {
    let mut out = Vec::new();
    walk("", fields, &mut out);
    out
}

/// Fields must be a JSON object: rows need names.
pub fn check_fields(fields: &Value) -> Result<()> {
    if fields.is_object() {
        Ok(())
    } else {
        Err(OrgError::invalid(
            "A case's fields must be a set of named values",
        ))
    }
}

/// A case type: lowercase words, like `customer_issue`.
pub fn clean_case_type(t: &str) -> Result<String> {
    let t = t.trim().to_lowercase().replace([' ', '-'], "_");
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(OrgError::invalid(
            "A case type uses letters, digits and spaces, like customer issue",
        ));
    }
    Ok(t)
}

/// What a refresh asks of the agent, with the tasks the card's query found.
pub fn card_request(prompt: &str, watched: &[String]) -> String {
    let mut out = format!(
        "Write a short status summary for the Board.\n\nWhat they want to know: {}",
        prompt.trim()
    );
    if watched.is_empty() {
        out.push_str(
            "\n\nNo tasks are being watched. Use ledger_summary and task tools for what happened.",
        );
    } else {
        out.push_str(&format!("\n\nWork being watched:\n{}", watched.join("\n")));
    }
    out.push_str("\n\nDon't change anything. Your final message is the summary, a few plain sentences. Say plainly when you don't know something.");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(v: Value) -> Vec<(String, String)> {
        flatten_fields(&v)
            .into_iter()
            .map(|r| (r.key, r.value))
            .collect()
    }

    #[test]
    fn details_read_as_dotted_paths() {
        let got = rows(
            json!({ "customer": { "name": "Ada", "tier": 2 }, "items": [{ "qty": 1 }], "lines": [{ "qty": 1 }, { "qty": 2 }], "tags": ["a", "b"], "none": null }),
        );
        let want = [
            ("customer.name", "Ada"),
            ("customer.tier", "2"),
            ("items.qty", "1"),
            ("lines[0].qty", "1"),
            ("lines[1].qty", "2"),
            ("none", "—"),
            ("tags", "a, b"),
        ];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
        assert!(flatten_fields(&json!({})).is_empty());
    }

    #[test]
    fn fields_and_types_are_checked() {
        assert!(check_fields(&json!({})).is_ok());
        assert!(check_fields(&json!([1])).is_err());
        assert_eq!(
            clean_case_type(" Customer Issue ").unwrap(),
            "customer_issue"
        );
        assert!(clean_case_type("").is_err());
        assert!(clean_case_type("a/b").is_err());
    }

    #[test]
    fn only_daily_cards_refresh_by_themselves_and_once_a_day() {
        let d = |n| NaiveDate::from_ymd_opt(2026, 10, n).unwrap();
        assert!(
            !card_due(CardRefresh::Manual, None, d(31), 12),
            "manual never does"
        );
        assert!(card_due(CardRefresh::Daily, None, d(31), 7));
        assert!(!card_due(CardRefresh::Daily, None, d(31), 6));
        assert!(!card_due(CardRefresh::Daily, Some(d(31)), d(31), 12));
        assert!(card_due(CardRefresh::Daily, Some(d(30)), d(31), 12));
    }
}
