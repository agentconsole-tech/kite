//! Feedback reports, traces and local exports
//! (`cli-operations/feedback-export`: `feedback report`, `feedback trace`,
//! `feedback export`). Votes are `org_store::feedback`; redaction and limits
//! are `org_core::feedback`. Every text that leaves the database goes through
//! `redact` first, and an export only ever writes a new local folder: Kite
//! has no feedback upload, so nothing is shared by exporting.

use std::collections::BTreeMap;
use std::path::Path;

use org_core::feedback::{
    redact, FeedbackFilter, Vote, CONTEXT_COMMENTS, MAX_CONTEXT_CHARS, MAX_PRIMARY_CHARS,
    REPORT_FORMAT,
};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use org_store::feedback::FeedbackVote;
use serde::Serialize;

use crate::{Engine, OrgEvent};

/// One report row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackRow {
    #[serde(flatten)]
    pub vote: FeedbackVote,
    /// The voted comment's first 200 characters, redacted.
    pub excerpt: String,
}

/// Votes matching a filter, with totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackReport {
    pub format: String,
    pub up: usize,
    pub down: usize,
    /// Down votes per agent name, most first.
    pub down_by_agent: Vec<(String, usize)>,
    pub rows: Vec<FeedbackRow>,
}

/// One comment in a trace, redacted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceComment {
    pub author: String,
    pub body: String,
    pub created_at: Timestamp,
}

/// The run that wrote the voted comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceRun {
    pub id: Id,
    pub status: String,
    pub cost_micros: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
}

/// One vote with what it was about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackTrace {
    pub format: String,
    pub vote: FeedbackVote,
    pub agent_model: Option<String>,
    pub agent_provider: String,
    pub run: Option<TraceRun>,
    pub target: TraceComment,
    /// Up to 3 comments before it, oldest first.
    pub context: Vec<TraceComment>,
    /// Token- and key-shaped strings removed.
    pub redactions: usize,
}

/// What an export wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackExport {
    pub folder: String,
    pub votes: usize,
    pub traces: usize,
    pub redactions: usize,
}

fn author_name(engine: &Engine, a: &Actor) -> String {
    match a {
        Actor::Board(_) => "Board".into(),
        Actor::Agent(id) => engine
            .store
            .agent(id)
            .map(|x| x.name)
            .unwrap_or_else(|_| "Agent".into()),
        Actor::System => "Kite".into(),
    }
}

impl Engine {
    /// Vote on an agent's comment, or take the vote back with `None`.
    pub fn vote_feedback(
        &self,
        actor: &Actor,
        comment_id: &Id,
        vote: Option<Vote>,
        reason: Option<&str>,
    ) -> Result<Option<FeedbackVote>> {
        let v = self
            .store
            .set_feedback_vote(actor, comment_id, vote, reason)?;
        if let Some(v) = &v {
            self.emit(OrgEvent::Task(v.task_id.clone()));
        }
        Ok(v)
    }

    /// Votes matching `filter` with totals.
    pub fn feedback_report(&self, org_id: &Id, filter: &FeedbackFilter) -> Result<FeedbackReport> {
        let votes = self.store.feedback_votes(org_id, filter)?;
        let mut down: BTreeMap<String, usize> = BTreeMap::new();
        let mut rows = Vec::new();
        for v in votes {
            if v.vote == Vote::Down {
                *down.entry(v.agent_name.clone()).or_default() += 1;
            }
            let body = self
                .store
                .comments(&v.task_id)?
                .into_iter()
                .find(|c| c.id == v.comment_id)
                .map(|c| c.body)
                .unwrap_or_default();
            rows.push(FeedbackRow {
                excerpt: redact(&body, 200).0,
                vote: v,
            });
        }
        let mut down_by_agent: Vec<(String, usize)> = down.into_iter().collect();
        down_by_agent.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let up = rows.iter().filter(|r| r.vote.vote == Vote::Up).count();
        Ok(FeedbackReport {
            format: REPORT_FORMAT.into(),
            up,
            down: rows.len() - up,
            down_by_agent,
            rows,
        })
    }

    /// One vote's trace: the comment, its context, the agent and run, redacted.
    pub fn feedback_trace(&self, vote_id: &Id) -> Result<FeedbackTrace> {
        let vote = self.store.feedback_vote(vote_id)?;
        let comments = self.store.comments(&vote.task_id)?;
        let at = comments
            .iter()
            .position(|c| c.id == vote.comment_id)
            .ok_or_else(|| OrgError::not_found("Comment"))?;
        let mut redactions = 0;
        let mut clean = |c: &org_core::Comment, max: usize| {
            let (body, n) = redact(&c.body, max);
            redactions += n;
            TraceComment {
                author: author_name(self, &c.author),
                body,
                created_at: c.created_at,
            }
        };
        let target = clean(&comments[at], MAX_PRIMARY_CHARS);
        let context = comments[at.saturating_sub(CONTEXT_COMMENTS)..at]
            .iter()
            .map(|c| clean(c, MAX_CONTEXT_CHARS))
            .collect();
        let agent = self.store.agent(&vote.agent_id).ok();
        let run = vote
            .run_id
            .as_deref()
            .and_then(|r| self.store.run(r).ok())
            .map(|r| TraceRun {
                id: r.id,
                status: r.status.as_str().into(),
                cost_micros: r.cost.micros(),
                input_tokens: r.input_tokens,
                output_tokens: r.output_tokens,
                started_at: r.started_at,
                finished_at: r.finished_at,
            });
        Ok(FeedbackTrace {
            format: REPORT_FORMAT.into(),
            agent_model: agent.as_ref().and_then(|a| a.model.clone()),
            agent_provider: agent.map(|a| a.provider).unwrap_or_default(),
            vote,
            run,
            target,
            context,
            redactions,
        })
    }

    /// Write votes matching `filter` into a new folder `kite-feedback-<stamp>`
    /// under `out_dir`: `index.json` (the report), `votes/<id>.json`,
    /// `traces/<id>.json`. Refuses a folder that already exists. Local only.
    pub fn export_feedback(
        &self,
        actor: &Actor,
        org_id: &Id,
        filter: &FeedbackFilter,
        out_dir: &Path,
        stamp: &str,
    ) -> Result<FeedbackExport> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board exports feedback"));
        }
        let report = self.feedback_report(org_id, filter)?;
        let folder = out_dir.join(format!("kite-feedback-{stamp}"));
        if folder.exists() {
            return Err(OrgError::conflict(
                format!("{} already exists", folder.display()),
                None,
            ));
        }
        let write = |rel: &str, value: &dyn erased::Json| -> Result<()> {
            let p = folder.join(rel);
            std::fs::create_dir_all(p.parent().unwrap_or(&folder)).map_err(|e| {
                OrgError::storage(format!("Couldn't create {}: {e}", folder.display()))
            })?;
            std::fs::write(&p, value.json())
                .map_err(|e| OrgError::storage(format!("Couldn't write {rel}: {e}")))
        };
        write("index.json", &report)?;
        let mut redactions = 0;
        for row in &report.rows {
            write(&format!("votes/{}.json", row.vote.id), &row.vote)?;
            let trace = self.feedback_trace(&row.vote.id)?;
            redactions += trace.redactions;
            write(&format!("traces/{}.json", row.vote.id), &trace)?;
        }
        Ok(FeedbackExport {
            folder: folder.display().to_string(),
            votes: report.rows.len(),
            traces: report.rows.len(),
            redactions,
        })
    }
}

/// Pretty JSON for any serializable value behind one `&dyn`.
mod erased {
    /// Serialize to pretty JSON.
    pub trait Json {
        /// The value as pretty JSON.
        fn json(&self) -> String;
    }
    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> String {
            serde_json::to_string_pretty(self).unwrap_or_default()
        }
    }
}
