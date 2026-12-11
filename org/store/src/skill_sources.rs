//! Git repositories as skill sources, store v41 `skill_sources` (feature
//! `skills/discovery`; rules `org_core::skills::check_git_url`). The checkout
//! itself lives under the engine's skills folder; this keeps where it came
//! from, the commit it's at, and the last check's result.

use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::{sql, OrgStore};

/// One git skill source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSource {
    pub id: Id,
    pub org_id: Id,
    pub url: String,
    /// Branch or tag; `None` = the default branch.
    pub git_ref: Option<String>,
    pub commit_sha: Option<String>,
    pub last_checked_at: Option<Timestamp>,
    /// Why the last fetch failed, worded from git's answer.
    pub last_error: Option<String>,
    pub created_at: Timestamp,
}

fn row(r: &Row<'_>) -> rusqlite::Result<SkillSource> {
    Ok(SkillSource {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        url: r.get("url")?,
        git_ref: r.get("git_ref")?,
        commit_sha: r.get("commit_sha")?,
        last_checked_at: sql::get_ts_opt(r, "last_checked_at")?,
        last_error: r.get("last_error")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn board_only(actor: &Actor) -> Result<()> {
    if matches!(actor, Actor::Board(_)) {
        Ok(())
    } else {
        Err(OrgError::forbidden(
            "Only the Board can change skill sources",
        ))
    }
}

impl OrgStore {
    /// Record a new source (before it's cloned). The same URL and ref twice is a conflict.
    pub fn add_skill_source(
        &self,
        actor: &Actor,
        org_id: &Id,
        url: &str,
        git_ref: Option<&str>,
    ) -> Result<SkillSource> {
        board_only(actor)?;
        self.write(|tx, now| {
            crate::orgs::load_org(tx, org_id)?;
            let dup: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM skill_sources WHERE org_id = ?1 AND url = ?2 AND git_ref IS ?3)", params![org_id, url, git_ref], |r| r.get(0)).map_err(sql::err)?;
            if dup {
                return Err(OrgError::conflict("This repository is already a skill source", None));
            }
            let id = sql::new_id();
            tx.execute("INSERT INTO skill_sources (id, org_id, url, git_ref, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, org_id, url, git_ref, sql::ts(now)]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "skill.source_added", "org", org_id).details(json!({ "sourceId": id, "url": url, "ref": git_ref })))?;
            tx.query_row("SELECT * FROM skill_sources WHERE id = ?1", [&id], row).map_err(sql::err)
        })
    }

    /// An org's skill sources, oldest first.
    pub fn skill_sources(&self, org_id: &Id) -> Result<Vec<SkillSource>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM skill_sources WHERE org_id = ?1 ORDER BY created_at, rowid")
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One source.
    pub fn skill_source(&self, id: &Id) -> Result<SkillSource> {
        self.read(|c| {
            c.query_row("SELECT * FROM skill_sources WHERE id = ?1", [id], row)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Skill source"))
        })
    }

    /// Save a fetch's result: the commit it reached, or why it failed (the commit stays).
    pub fn skill_source_checked(
        &self,
        id: &Id,
        commit: Option<&str>,
        error: Option<&str>,
    ) -> Result<SkillSource> {
        self.write(|tx, now| {
            tx.execute(
                "UPDATE skill_sources SET commit_sha = COALESCE(?2, commit_sha), last_error = ?3, last_checked_at = ?4 WHERE id = ?1",
                params![id, commit, error, sql::ts(now)],
            )
            .map_err(sql::err)?;
            tx.query_row("SELECT * FROM skill_sources WHERE id = ?1", [id], row).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Skill source"))
        })
    }

    /// Forget a source. Skills imported from it keep their library copies.
    pub fn remove_skill_source(&self, actor: &Actor, id: &Id) -> Result<SkillSource> {
        board_only(actor)?;
        self.write(|tx, now| {
            let s = tx
                .query_row("SELECT * FROM skill_sources WHERE id = ?1", [id], row)
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Skill source"))?;
            tx.execute("DELETE FROM skill_sources WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "skill.source_removed", "org", &s.org_id)
                    .details(json!({ "sourceId": id, "url": s.url })),
            )?;
            Ok(s)
        })
    }
}
