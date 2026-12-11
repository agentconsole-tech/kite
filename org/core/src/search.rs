//! Search query language and result text (`ui/src/lib/search-query-parser.ts`,
//! `server/src/services/company-search.ts`;
//! features `inbox-search/search`, `navigation-preferences/command-palette`).
//!
//! A query is free text plus operators: `assignee:me`, `assignee:"Name"`,
//! `project:"Name"`, `status:blocked`, `priority:high`, `is:open`, `is:closed`,
//! `updated:>7d`. A token that looks like an operator but isn't one
//! (`http://x`, `status:banana`) stays ordinary text, so nothing a person
//! types is silently dropped.
//!
//! The index is SQLite FTS5 rather than
//! Postgres trigram. [`ParsedQuery::fts_match`](crate::search::ParsedQuery::fts_match) quotes every term, so no user
//! input can reach FTS5 as query syntax.

use chrono::Duration;
use serde::Serialize;

use crate::model::{TaskPriority, TaskStatus};

/// Snippet highlight start marker the store asks FTS5 to write.
pub const HIT_START: char = '\u{1}';
/// Snippet highlight end marker the store asks FTS5 to write.
pub const HIT_END: char = '\u{2}';

/// Who an `assignee:` operator names, before the store resolves agent names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssigneeFilter {
    /// `assignee:me`: the Board.
    Me,
    /// An agent's name, case-insensitive.
    Agent(String),
}

/// The operators found in a query. All of them narrow results to tasks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchFilters {
    /// Empty = any status. `is:` and `status:` add to the same list.
    pub statuses: Vec<TaskStatus>,
    pub priorities: Vec<TaskPriority>,
    pub assignee: Option<AssigneeFilter>,
    /// A project's name, case-insensitive.
    pub project: Option<String>,
    /// `updated:>7d`: changed within this window.
    pub updated_within: Option<Duration>,
}

impl SearchFilters {
    /// True when no operator was given.
    pub fn is_empty(&self) -> bool {
        self.statuses.is_empty()
            && self.priorities.is_empty()
            && self.assignee.is_none()
            && self.project.is_none()
            && self.updated_within.is_none()
    }
}

/// A recognized operator, for showing what the query was understood to mean.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPill {
    pub key: String,
    pub value: String,
}

/// A query split into text terms and operators.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedQuery {
    /// Bare words; matched as prefixes.
    pub terms: Vec<String>,
    /// `"quoted text"`; matched exactly.
    pub phrases: Vec<String>,
    pub filters: SearchFilters,
    pub pills: Vec<SearchPill>,
}

/// One piece of a snippet; `hit` pieces matched the query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetPart {
    pub text: String,
    pub hit: bool,
}

fn tokens(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in input.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn unquote(s: &str) -> &str {
    let s = s.strip_prefix('"').unwrap_or(s);
    s.strip_suffix('"').unwrap_or(s)
}

/// `>7d`, `>12h`, `>2w` as a duration. Anything else is not an operator value.
fn parse_within(v: &str) -> Option<Duration> {
    let v = v.strip_prefix('>')?;
    let unit = v.chars().last()?;
    let n: i64 = v[..v.len() - unit.len_utf8()].parse().ok()?;
    if !(1..=3650).contains(&n) {
        return None;
    }
    match unit {
        'h' => Some(Duration::hours(n)),
        'd' => Some(Duration::days(n)),
        'w' => Some(Duration::weeks(n)),
        _ => None,
    }
}

/// Apply `key:value` to `q`. False means it isn't an operator: treat as text.
fn apply_operator(q: &mut ParsedQuery, key: &str, value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    match key {
        "is" => match lower.as_str() {
            "open" => q.filters.statuses.extend([
                TaskStatus::Backlog,
                TaskStatus::Todo,
                TaskStatus::InProgress,
                TaskStatus::InReview,
                TaskStatus::Blocked,
            ]),
            "closed" => q
                .filters
                .statuses
                .extend([TaskStatus::Done, TaskStatus::Cancelled]),
            _ => return false,
        },
        "status" => match TaskStatus::parse(&lower) {
            Some(s) => q.filters.statuses.push(s),
            None => return false,
        },
        "priority" => match TaskPriority::parse(&lower) {
            Some(p) => q.filters.priorities.push(p),
            None => return false,
        },
        "assignee" => {
            q.filters.assignee = Some(if lower == "me" {
                AssigneeFilter::Me
            } else {
                AssigneeFilter::Agent(value.to_string())
            })
        }
        "project" => q.filters.project = Some(value.to_string()),
        "updated" => match parse_within(&lower) {
            Some(d) => q.filters.updated_within = Some(d),
            None => return false,
        },
        _ => return false,
    }
    q.pills.push(SearchPill {
        key: key.to_string(),
        value: value.to_string(),
    });
    true
}

/// Split a query into terms, phrases and operators.
pub fn parse_query(input: &str) -> ParsedQuery {
    let mut q = ParsedQuery::default();
    for token in tokens(input) {
        if let Some((key, value)) = token.split_once(':') {
            if apply_operator(&mut q, &key.to_ascii_lowercase(), unquote(value)) {
                continue;
            }
        }
        if token.starts_with('"') {
            let phrase = unquote(&token).trim();
            if !phrase.is_empty() {
                q.phrases.push(phrase.to_string());
            }
        } else {
            q.terms.push(token.replace('"', ""));
        }
    }
    q
}

impl ParsedQuery {
    /// True when there is text to match (otherwise only operators apply).
    pub fn has_text(&self) -> bool {
        !self.terms.is_empty() || !self.phrases.is_empty()
    }

    /// The FTS5 MATCH expression: every term quoted, words as prefixes, all
    /// required. `None` when there is no text.
    pub fn fts_match(&self) -> Option<String> {
        if !self.has_text() {
            return None;
        }
        let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let parts: Vec<String> = self
            .terms
            .iter()
            .map(|t| format!("{}*", quote(t)))
            .chain(self.phrases.iter().map(|p| quote(p)))
            .collect();
        Some(parts.join(" "))
    }

    /// The single term if the query could be a task identifier (`KIT-42`),
    /// upper-cased, so an exact match ranks first.
    pub fn identifier_candidate(&self) -> Option<String> {
        match (self.terms.as_slice(), self.phrases.is_empty()) {
            ([t], true) if t.contains('-') => Some(t.to_ascii_uppercase()),
            _ => None,
        }
    }
}

/// Split FTS5 snippet text at the [`HIT_START`]/[`HIT_END`] markers, collapsing
/// whitespace so a snippet stays on one line.
pub fn snippet_parts(raw: &str) -> Vec<SnippetPart> {
    let mut parts: Vec<SnippetPart> = Vec::new();
    let mut cur = String::new();
    let mut hit = false;
    let flush = |cur: &mut String, hit: bool, parts: &mut Vec<SnippetPart>| {
        if !cur.is_empty() {
            parts.push(SnippetPart {
                text: std::mem::take(cur),
                hit,
            });
        }
    };
    for c in raw.chars() {
        match c {
            HIT_START => {
                flush(&mut cur, hit, &mut parts);
                hit = true;
            }
            HIT_END => {
                flush(&mut cur, hit, &mut parts);
                hit = false;
            }
            c if c.is_whitespace() => {
                if !cur.ends_with(' ') {
                    cur.push(' ');
                }
            }
            c => cur.push(c),
        }
    }
    flush(&mut cur, hit, &mut parts);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operators_are_separated_from_text() {
        let q = parse_query(
            r#"stripe key assignee:me is:open updated:>7d priority:HIGH project:"Acme App""#,
        );
        assert_eq!(q.terms, ["stripe", "key"]);
        assert_eq!(q.filters.assignee, Some(AssigneeFilter::Me));
        assert_eq!(q.filters.statuses.len(), 5);
        assert_eq!(q.filters.updated_within, Some(Duration::days(7)));
        assert_eq!(q.filters.priorities, [TaskPriority::High]);
        assert_eq!(q.filters.project.as_deref(), Some("Acme App"));
        assert_eq!(q.pills.len(), 5);
    }

    #[test]
    fn things_that_only_look_like_operators_stay_text() {
        for s in [
            "http://x",
            "status:banana",
            "is:maybe",
            "updated:yesterday",
            "updated:>0d",
            "note:",
            "assignee:",
        ] {
            let q = parse_query(s);
            assert!(q.filters.is_empty(), "{s}");
            assert_eq!(q.terms, [s], "{s}");
        }
    }

    #[test]
    fn user_input_cannot_become_fts_syntax() {
        assert_eq!(
            parse_query("foo OR bar").fts_match().unwrap(),
            r#""foo"* "OR"* "bar"*"#
        );
        assert_eq!(
            parse_query(r#"NEAR(a b) col:x"#).fts_match().unwrap(),
            r#""NEAR(a"* "b)"* "col:x"*"#
        );
        assert_eq!(
            parse_query(r#""exact words" pre"#).fts_match().unwrap(),
            r#""pre"* "exact words""#
        );
        assert_eq!(
            parse_query(r#"ha"lf"#).fts_match().unwrap(),
            r#""half"*"#,
            "an unmatched quote is dropped"
        );
        assert_eq!(parse_query("assignee:me").fts_match(), None);
        assert_eq!(parse_query("  ").fts_match(), None);
    }

    #[test]
    fn identifier_candidates_are_single_hyphenated_terms() {
        assert_eq!(
            parse_query("kit-42").identifier_candidate().as_deref(),
            Some("KIT-42")
        );
        assert_eq!(parse_query("kit-42 more").identifier_candidate(), None);
        assert_eq!(parse_query("kit").identifier_candidate(), None);
    }

    #[test]
    fn snippets_split_at_markers_on_one_line() {
        let raw = "the\n\n\u{1}stripe\u{2}  key \u{1}here\u{2}";
        let parts = snippet_parts(raw);
        assert_eq!(
            parts,
            [
                SnippetPart {
                    text: "the ".into(),
                    hit: false
                },
                SnippetPart {
                    text: "stripe".into(),
                    hit: true
                },
                SnippetPart {
                    text: " key ".into(),
                    hit: false
                },
                SnippetPart {
                    text: "here".into(),
                    hit: true
                },
            ]
        );
    }
}
