//! Org search (the `company-search` service shape; feature
//! `inbox-search/search`): SQLite FTS5 over task identifiers and titles,
//! descriptions, comments, documents, document comments, projects and agents.
//!
//! The migration's triggers keep `search_docs` and `search_fts` current, so
//! every writer is indexed in its own transaction and a result is never stale.
//! Every query is scoped by `org_id`; `org_core::search` guarantees that typed
//! text can't reach FTS5 as syntax.
//!
//! Ranking: an exact identifier first, then BM25 with identifier and title
//! weighted over body text, then the most recently changed.

use org_core::search::{
    parse_query, snippet_parts, AssigneeFilter, ParsedQuery, SearchFilters, SearchPill,
    SnippetPart, HIT_END, HIT_START,
};
use org_core::{Id, Result, TaskStatus, Timestamp};
use rusqlite::{params_from_iter, types::Value, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::sql;
use crate::OrgStore;

/// What to search.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchQuery {
    pub org_id: Id,
    /// Text plus operators (`org_core::search`).
    pub text: String,
    /// Only these kinds (`task`, `comment`, `document`, `annotation`, `project`, `agent`). Empty = all.
    pub kinds: Vec<String>,
    /// Default 40, at most 100.
    pub limit: Option<u32>,
}

/// One result, ready to render and to follow to its record.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub kind: String,
    pub record_id: Id,
    /// The task it belongs to, if any; following the hit opens this task.
    pub task_id: Option<Id>,
    /// Set when it's in a conversation: following the hit opens that chat instead.
    pub chat_agent_id: Option<Id>,
    /// The task's identifier, if any.
    pub identifier: Option<String>,
    /// The task's title, the document's title, or the project or agent name.
    pub title: String,
    pub task_status: Option<TaskStatus>,
    /// The matching passage. Empty for a match on operators alone.
    pub snippet: Vec<SnippetPart>,
    pub updated_at: Timestamp,
}

/// Results plus how the query was understood.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub pills: Vec<SearchPill>,
    /// Why nothing could match (an `assignee:` or `project:` name that doesn't exist).
    pub note: Option<String>,
}

/// What operators turn into.
enum Filter {
    /// Clauses on the joined `tasks t`, and their arguments.
    Clauses(Vec<String>, Vec<Value>),
    /// A name that doesn't exist, so nothing can match; the Board is told why.
    NoSuchName(String),
}

fn filter_clauses(
    c: &Connection,
    org_id: &str,
    f: &SearchFilters,
    now: Timestamp,
) -> Result<Filter> {
    let mut clauses: Vec<String> = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    if !f.statuses.is_empty() {
        clauses.push(format!(
            "t.status IN ({})",
            vec!["?"; f.statuses.len()].join(", ")
        ));
        args.extend(
            f.statuses
                .iter()
                .map(|s| Value::from(s.as_str().to_string())),
        );
    }
    if !f.priorities.is_empty() {
        clauses.push(format!(
            "t.priority IN ({})",
            vec!["?"; f.priorities.len()].join(", ")
        ));
        args.extend(
            f.priorities
                .iter()
                .map(|p| Value::from(p.as_str().to_string())),
        );
    }
    match &f.assignee {
        Some(AssigneeFilter::Me) => clauses.push("t.assignee_user_id IS NOT NULL".into()),
        Some(AssigneeFilter::Agent(name)) => {
            let found: Option<String> = c
                .query_row(
                    "SELECT id FROM agents WHERE org_id = ?1 AND name = ?2 COLLATE NOCASE LIMIT 1",
                    [org_id, name.as_str()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?;
            let Some(id) = found else {
                return Ok(Filter::NoSuchName(format!("No agent is called {name}")));
            };
            clauses.push("t.assignee_agent_id = ?".into());
            args.push(id.into());
        }
        None => {}
    }
    if let Some(name) = &f.project {
        let found: Option<String> = c
            .query_row(
                "SELECT id FROM projects WHERE org_id = ?1 AND name = ?2 COLLATE NOCASE LIMIT 1",
                [org_id, name.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql::err)?;
        let Some(id) = found else {
            return Ok(Filter::NoSuchName(format!("No project is called {name}")));
        };
        clauses.push("t.project_id = ?".into());
        args.push(id.into());
    }
    if let Some(d) = f.updated_within {
        clauses.push("t.updated_at >= ?".into());
        args.push(sql::ts(now - d).into());
    }
    Ok(Filter::Clauses(clauses, args))
}

fn run(
    c: &Connection,
    q: &SearchQuery,
    parsed: &ParsedQuery,
    now: Timestamp,
) -> Result<SearchResults> {
    let pills = parsed.pills.clone();
    let empty = |note| SearchResults {
        hits: Vec::new(),
        pills: pills.clone(),
        note,
    };
    let (mut clauses, filter_args) = match filter_clauses(c, &q.org_id, &parsed.filters, now)? {
        Filter::Clauses(clauses, args) => (clauses, args),
        Filter::NoSuchName(note) => return Ok(empty(Some(note))),
    };
    let matching = parsed.fts_match();
    if matching.is_none() && parsed.filters.is_empty() {
        return Ok(empty(None));
    }
    let limit = q.limit.unwrap_or(40).clamp(1, 100);
    let mut args: Vec<Value> = Vec::new();
    clauses.insert(0, "d.org_id = ?".into());
    args.push(q.org_id.clone().into());
    args.extend(filter_args);
    // Operators are about tasks; without text they list the tasks themselves.
    if !parsed.filters.is_empty() {
        clauses.push("t.id IS NOT NULL".into());
    }
    if matching.is_none() {
        clauses.push("d.kind = 'task'".into());
    }
    if !q.kinds.is_empty() {
        clauses.push(format!(
            "d.kind IN ({})",
            vec!["?"; q.kinds.len()].join(", ")
        ));
        args.extend(q.kinds.iter().cloned().map(Value::from));
    }
    // A conversation's messages are searchable; the task underneath it isn't a result.
    clauses.push("(d.kind <> 'task' OR t.conversation_agent_id IS NULL)".into());
    // A status card's refresh is plumbing, and a card must not find its own past refreshes.
    clauses.push("(t.id IS NULL OR t.origin NOT IN ('status_card', 'skill_test', 'map_build'))".into());
    let base = "d.kind, d.record_id, d.task_id, d.title AS doc_title, t.identifier, t.title AS task_title, t.status, t.conversation_agent_id,
                COALESCE(t.updated_at, d.updated_at) AS changed_at";
    let text = match &matching {
        Some(m) => {
            let mut full: Vec<Value> = vec![m.clone().into()];
            full.append(&mut args);
            args = full;
            let exact = match parsed.identifier_candidate() {
                Some(id) => {
                    args.push(id.into());
                    "(d.ident = ?) DESC,"
                }
                None => "",
            };
            format!(
                "SELECT {base}, snippet(search_fts, 2, '{HIT_START}', '{HIT_END}', '…', 24) AS snip
                 FROM search_fts JOIN search_docs d ON d.id = search_fts.rowid
                 LEFT JOIN tasks t ON t.id = d.task_id
                 WHERE search_fts MATCH ? AND {}
                 ORDER BY {exact} bm25(search_fts, 20.0, 8.0, 1.0), changed_at DESC LIMIT ?",
                clauses.join(" AND ")
            )
        }
        None => format!(
            "SELECT {base}, '' AS snip FROM search_docs d LEFT JOIN tasks t ON t.id = d.task_id
             WHERE {} ORDER BY changed_at DESC LIMIT ?",
            clauses.join(" AND ")
        ),
    };
    args.push((limit as i64).into());
    let mut stmt = c.prepare(&text).map_err(sql::err)?;
    let hits = stmt
        .query_map(params_from_iter(args), |r| {
            let task_title: Option<String> = r.get("task_title")?;
            let doc_title: String = r.get("doc_title")?;
            let chat_agent_id: Option<String> = r.get("conversation_agent_id")?;
            Ok(SearchHit {
                kind: r.get("kind")?,
                record_id: r.get("record_id")?,
                task_id: r.get("task_id")?,
                // A conversation's number means nothing to anyone.
                identifier: if chat_agent_id.is_some() {
                    None
                } else {
                    r.get("identifier")?
                },
                title: if doc_title.is_empty() {
                    task_title.unwrap_or_default()
                } else {
                    doc_title
                },
                task_status: if chat_agent_id.is_some() {
                    None
                } else {
                    sql::get_enum_opt(r, "status", TaskStatus::parse)?
                },
                chat_agent_id,
                snippet: snippet_parts(&r.get::<_, String>("snip")?),
                updated_at: sql::get_ts(r, "changed_at")?,
            })
        })
        .map_err(sql::err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql::err)?;
    Ok(SearchResults {
        hits,
        pills,
        note: None,
    })
}

impl OrgStore {
    /// Search one org. Only that org's records can come back. Empty text returns nothing.
    pub fn search(&self, q: &SearchQuery) -> Result<SearchResults> {
        let parsed = parse_query(&q.text);
        let now = self.now();
        self.read(|c| run(c, q, &parsed, now))
    }
}
