//! Feedback votes, store v36 (feature `cli-operations/feedback-export`).
//! One vote per person per agent comment,
//! changeable or removable; each change writes a Ledger row. Rules are
//! `org_core::feedback`; traces and exports are `org-engine::feedback`.

use org_core::feedback::{clean_reason, FeedbackFilter, Vote};
use org_core::{Actor, Comment, Id, OrgError, Result, Timestamp};
use rusqlite::{params, OptionalExtension, Row, ToSql};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::{sql, OrgStore};

/// One vote, with the names a report shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackVote {
    pub id: Id,
    pub org_id: Id,
    pub task_id: Id,
    pub task_identifier: String,
    pub task_title: String,
    pub project_id: Option<Id>,
    pub comment_id: Id,
    pub agent_id: Id,
    pub agent_name: String,
    pub run_id: Option<Id>,
    pub user_id: String,
    pub vote: Vote,
    pub reason: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

const SELECT: &str = "SELECT v.*, t.identifier AS task_identifier, t.title AS task_title, t.project_id AS project_id, COALESCE(a.name, 'Agent') AS agent_name
    FROM feedback_votes v JOIN tasks t ON t.id = v.task_id LEFT JOIN agents a ON a.id = v.agent_id";

fn row_to_vote(r: &Row<'_>) -> rusqlite::Result<FeedbackVote> {
    Ok(FeedbackVote {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        task_identifier: r.get("task_identifier")?,
        task_title: r.get("task_title")?,
        project_id: r.get("project_id")?,
        comment_id: r.get("comment_id")?,
        agent_id: r.get("agent_id")?,
        agent_name: r.get("agent_name")?,
        run_id: r.get("run_id")?,
        user_id: r.get("user_id")?,
        vote: sql::get_enum(r, "vote", Vote::parse)?,
        reason: r.get("reason")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

fn person(actor: &Actor) -> Result<&str> {
    match actor {
        Actor::Board(id) => Ok(id),
        _ => Err(OrgError::forbidden("Only a person votes on agent output")),
    }
}

impl OrgStore {
    /// Vote on an agent's comment (`Some`), or take the vote back (`None`).
    /// Returns the vote now in place.
    pub fn set_feedback_vote(
        &self,
        actor: &Actor,
        comment_id: &Id,
        vote: Option<Vote>,
        reason: Option<&str>,
    ) -> Result<Option<FeedbackVote>> {
        let user = person(actor)?.to_string();
        let reason = clean_reason(reason)?;
        self.write(|tx, now| {
            let c: Comment = tx.query_row("SELECT * FROM comments WHERE id = ?1", [comment_id], crate::tasks::row_to_comment).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Comment"))?;
            let Actor::Agent(agent) = &c.author else { return Err(OrgError::invalid("Votes are for agent output")) };
            let at = sql::ts(now);
            match vote {
                Some(v) => {
                    tx.execute(
                        "INSERT INTO feedback_votes (id, org_id, task_id, comment_id, agent_id, run_id, user_id, vote, reason, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
                         ON CONFLICT (comment_id, user_id) DO UPDATE SET vote = excluded.vote, reason = excluded.reason, updated_at = excluded.updated_at",
                        params![sql::new_id(), c.org_id, c.task_id, c.id, agent, c.run_id, user, v.as_str(), reason, at],
                    )
                    .map_err(sql::err)?;
                    ledger::record(tx, now, Entry::new(&c.org_id, actor, "feedback.voted", "comment", &c.id).agent(agent).details(json!({ "vote": v.as_str(), "task": c.task_id })))?;
                    tx.query_row(&format!("{SELECT} WHERE v.comment_id = ?1 AND v.user_id = ?2"), params![c.id, user], row_to_vote).optional().map_err(sql::err)
                }
                None => {
                    if tx.execute("DELETE FROM feedback_votes WHERE comment_id = ?1 AND user_id = ?2", params![c.id, user]).map_err(sql::err)? > 0 {
                        ledger::record(tx, now, Entry::new(&c.org_id, actor, "feedback.cleared", "comment", &c.id).agent(agent))?;
                    }
                    Ok(None)
                }
            }
        })
    }

    /// This person's votes on a task's comments: (comment id, vote).
    pub fn task_feedback(&self, actor: &Actor, task_id: &str) -> Result<Vec<(Id, Vote)>> {
        let user = person(actor)?.to_string();
        self.read(|c| {
            let mut stmt = c.prepare("SELECT comment_id, vote FROM feedback_votes WHERE task_id = ?1 AND user_id = ?2").map_err(sql::err)?;
            let rows = stmt.query_map(params![task_id, user], |r| Ok((r.get(0)?, sql::get_enum(r, "vote", Vote::parse)?))).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// A company's votes matching `filter`, newest first (at most 1000).
    pub fn feedback_votes(
        &self,
        org_id: &str,
        filter: &FeedbackFilter,
    ) -> Result<Vec<FeedbackVote>> {
        filter.check()?;
        let mut clauses = vec!["v.org_id = ?".to_string()];
        let mut args: Vec<Box<dyn ToSql>> = vec![Box::new(org_id.to_string())];
        if let Some(v) = filter.vote {
            clauses.push("v.vote = ?".into());
            args.push(Box::new(v.as_str()));
        }
        for (col, val) in [
            ("v.task_id", &filter.task_id),
            ("t.project_id", &filter.project_id),
            ("v.agent_id", &filter.agent_id),
        ] {
            if let Some(v) = val {
                clauses.push(format!("{col} = ?"));
                args.push(Box::new(v.clone()));
            }
        }
        if let Some(f) = filter.from {
            clauses.push("v.updated_at >= ?".into());
            args.push(Box::new(sql::ts(f)));
        }
        if let Some(t) = filter.to {
            clauses.push("v.updated_at <= ?".into());
            args.push(Box::new(sql::ts(t)));
        }
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!(
                    "{SELECT} WHERE {} ORDER BY v.updated_at DESC, v.rowid DESC LIMIT 1000",
                    clauses.join(" AND ")
                ))
                .map_err(sql::err)?;
            let refs: Vec<&dyn ToSql> = args.iter().map(|b| b.as_ref()).collect();
            let rows = stmt
                .query_map(refs.as_slice(), row_to_vote)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One vote.
    pub fn feedback_vote(&self, id: &str) -> Result<FeedbackVote> {
        self.read(|c| {
            c.query_row(&format!("{SELECT} WHERE v.id = ?1"), [id], row_to_vote)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Feedback"))
        })
    }
}
