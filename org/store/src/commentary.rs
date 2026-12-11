//! Agent commentary (`agent_commentary`, `doc/agent-commentary.md`;
//! feature `activity/agent-commentary`): suggestions and complaints agents
//! file about their tools, instructions or work, read by the Board in
//! Audit → Commentary.
//!
//! Contract ported exactly: body non-blank and at most 524,288 characters
//! (never truncated); idempotency key 1–240 characters, scoped to the run;
//! an identical replay returns the first record with `replayed: true`, the
//! same key with a different body is a conflict. Only an agent inside a run
//! can submit (the Board can't impersonate agent feedback). Submission never
//! changes the task.

use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, params_from_iter, types::Value, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

/// Longest commentary body.
pub const MAX_BODY_CHARS: usize = 524_288;
/// Longest idempotency key.
pub const MAX_KEY_CHARS: usize = 240;

/// Complaint or suggestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommentaryKind {
    Complaint,
    Suggestion,
}

impl CommentaryKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Complaint => "complaint",
            Self::Suggestion => "suggestion",
        }
    }
}

/// One piece of agent commentary.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commentary {
    pub id: Id,
    pub org_id: Id,
    pub agent_id: Id,
    pub run_id: Id,
    pub task_id: Option<Id>,
    pub kind: CommentaryKind,
    pub body: String,
    pub created_at: Timestamp,
}

/// What submitting did: saved, or a replay of the same key.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Submitted {
    pub commentary: Commentary,
    pub replayed: bool,
}

/// Filters for Audit → Commentary.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CommentaryQuery {
    pub org_id: Id,
    pub kind: Option<CommentaryKind>,
    pub agent_id: Option<Id>,
    /// Case-insensitive substring of the body.
    pub search: Option<String>,
    pub before: Option<Timestamp>,
    pub limit: Option<u32>,
}

fn row_to_commentary(r: &Row<'_>) -> rusqlite::Result<Commentary> {
    let kind: String = r.get("kind")?;
    Ok(Commentary {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        agent_id: r.get("agent_id")?,
        run_id: r.get("run_id")?,
        task_id: r.get("task_id")?,
        kind: if kind == "complaint" {
            CommentaryKind::Complaint
        } else {
            CommentaryKind::Suggestion
        },
        body: r.get("body")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

impl OrgStore {
    /// File commentary from an agent's run. Identity and task come from the
    /// run, never from the caller.
    pub fn submit_commentary(
        &self,
        actor: &Actor,
        run_id: &Id,
        kind: CommentaryKind,
        body: &str,
        key: &str,
    ) -> Result<Submitted> {
        let Actor::Agent(agent_id) = actor else {
            return Err(OrgError::forbidden(
                "Only an agent can file commentary, from inside its run",
            ));
        };
        if body.trim().is_empty() {
            return Err(OrgError::invalid("Commentary needs some text"));
        }
        if body.chars().count() > MAX_BODY_CHARS {
            return Err(OrgError::invalid(format!(
                "Commentary is limited to {MAX_BODY_CHARS} characters"
            )));
        }
        let key = key.trim();
        if key.is_empty() || key.chars().count() > MAX_KEY_CHARS {
            return Err(OrgError::invalid(format!(
                "The idempotency key must be 1–{MAX_KEY_CHARS} characters"
            )));
        }
        self.write(|tx, now| {
            let agent = load_agent(tx, agent_id)?;
            let (run_agent, task_id): (String, Option<String>) = tx
                .query_row("SELECT agent_id, task_id FROM runs WHERE id = ?1", [run_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Run"))?;
            if run_agent != agent.id {
                return Err(OrgError::forbidden("That run belongs to another agent"));
            }
            if let Some(existing) = tx
                .query_row(
                    "SELECT * FROM commentary WHERE org_id = ?1 AND run_id = ?2 AND idempotency_key = ?3",
                    params![agent.org_id, run_id, key],
                    row_to_commentary,
                )
                .optional()
                .map_err(sql::err)?
            {
                return if existing.kind == kind && existing.body == body {
                    Ok(Submitted { commentary: existing, replayed: true })
                } else {
                    Err(OrgError::conflict("This idempotency key was already used for different commentary in this run", Some(existing.id)))
                };
            }
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO commentary (id, org_id, agent_id, run_id, task_id, kind, body, idempotency_key, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![id, agent.org_id, agent.id, run_id, task_id, kind.as_str(), body, key, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&agent.org_id, actor, "commentary.submitted", "commentary", &id).run(run_id).details(json!({ "kind": kind })))?;
            let c = tx.query_row("SELECT * FROM commentary WHERE id = ?1", [&id], row_to_commentary).map_err(sql::err)?;
            Ok(Submitted { commentary: c, replayed: false })
        })
    }

    /// Newest first.
    pub fn commentary(&self, q: &CommentaryQuery) -> Result<Vec<Commentary>> {
        let mut clauses = vec!["org_id = ?".to_string()];
        let mut args: Vec<Value> = vec![q.org_id.clone().into()];
        if let Some(k) = q.kind {
            clauses.push("kind = ?".into());
            args.push(k.as_str().to_string().into());
        }
        if let Some(a) = &q.agent_id {
            clauses.push("agent_id = ?".into());
            args.push(a.clone().into());
        }
        if let Some(s) = q.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let escaped = s
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            clauses.push("body LIKE ? ESCAPE '\\'".into());
            args.push(format!("%{escaped}%").into());
        }
        if let Some(b) = q.before {
            clauses.push("created_at < ?".into());
            args.push(sql::ts(b).into());
        }
        args.push((q.limit.unwrap_or(100).clamp(1, 500) as i64).into());
        let text = format!(
            "SELECT * FROM commentary WHERE {} ORDER BY created_at DESC, rowid DESC LIMIT ?",
            clauses.join(" AND ")
        );
        self.read(|c| {
            let mut stmt = c.prepare(&text).map_err(sql::err)?;
            let rows = stmt
                .query_map(params_from_iter(args), row_to_commentary)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
