//! The Map's stored side (plan/v2 03-architecture §3.7, 01-product "Map"): the latest
//! scan of each repo, as JSON from `agent-map`, and who owns which part. Reading and
//! laying them out together is `org_engine::map`.
//!
//! Ownership is keyed by the node's stable id, so it survives rescans. A node that
//! disappears keeps its row, so an owner comes back if the part does.

use org_core::plans::MapChange;
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::params;
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::OrgStore;

/// A repo's latest scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapSnapshot {
    pub repo_path: String,
    /// `agent_map::RepoMap` as JSON.
    pub map: String,
    pub scanned_at: Timestamp,
    /// When Guard last looked at this repo. `None`: rings stay "not checked".
    pub guard_checked_at: Option<Timestamp>,
    /// The scan the Board last reviewed. Drift is what differs from it.
    pub baseline: Option<String>,
    /// The commit this scan saw.
    pub head: Option<String>,
}

/// What Build this proposed, while its goal is in play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapProposal {
    pub goal_id: Id,
    pub repo_path: String,
    pub change: MapChange,
}

/// One part of a repo's map and who owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapOwner {
    pub repo_path: String,
    pub node_id: String,
    pub agent_id: Id,
}

impl OrgStore {
    /// Keep a repo's latest scan.
    #[allow(clippy::too_many_arguments)]
    pub fn save_map_snapshot(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo_path: &str,
        map: &str,
        head: Option<&str>,
        nodes: usize,
        edges: usize,
    ) -> Result<()> {
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            tx.execute(
                // The first scan is its own baseline: nothing has drifted yet.
                "INSERT INTO map_snapshots (org_id, repo_path, map, scanned_at, baseline, head) VALUES (?1, ?2, ?3, ?4, ?3, ?5)
                 ON CONFLICT (org_id, repo_path) DO UPDATE SET map = excluded.map, scanned_at = excluded.scanned_at, head = excluded.head",
                params![org_id, repo_path, map, sql::ts(now), head],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "map.scanned", "org", org_id).details(json!({ "repo": repo_path, "nodes": nodes, "edges": edges })))
        })
    }

    /// The org's latest scans.
    pub fn map_snapshots(&self, org_id: &str) -> Result<Vec<MapSnapshot>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT repo_path, map, scanned_at, guard_checked_at, baseline, head FROM map_snapshots WHERE org_id = ?1 ORDER BY repo_path").map_err(sql::err)?;
            let rows = stmt.query_map([org_id], |r| Ok(MapSnapshot { repo_path: r.get(0)?, map: r.get(1)?, scanned_at: sql::get_ts(r, "scanned_at")?, guard_checked_at: sql::get_ts_opt(r, "guard_checked_at")?, baseline: r.get("baseline")?, head: r.get("head")? })).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// The Board has looked at the changes: the current scan becomes the baseline.
    pub fn review_map(&self, actor: &Actor, org_id: &Id, repo_path: &str) -> Result<()> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board reviews the Map"));
        }
        self.write(|tx, now| {
            let changed = tx
                .execute(
                    "UPDATE map_snapshots SET baseline = map WHERE org_id = ?1 AND repo_path = ?2",
                    params![org_id, repo_path],
                )
                .map_err(sql::err)?;
            if changed == 0 {
                return Err(OrgError::not_found("Scan"));
            }
            ledger::record(
                tx,
                now,
                Entry::new(org_id, actor, "map.reviewed", "org", org_id)
                    .details(json!({ "repo": repo_path })),
            )
        })
    }

    /// Record that a repo changed since the Board's last review.
    pub fn record_map_drift(
        &self,
        org_id: &Id,
        repo_path: &str,
        summary: serde_json::Value,
    ) -> Result<()> {
        self.write(|tx, now| {
            ledger::record(
                tx,
                now,
                Entry::new(org_id, &Actor::System, "map.drifted", "org", org_id)
                    .details(json!({ "repo": repo_path, "changes": summary })),
            )
        })
    }

    /// Keep what Build this proposed, for the goal planning it.
    pub fn save_map_proposal(
        &self,
        actor: &Actor,
        goal_id: &Id,
        org_id: &Id,
        repo_path: &str,
        change: &MapChange,
    ) -> Result<()> {
        self.write(|tx, now| {
            let text = serde_json::to_string(change).map_err(|e| OrgError::storage(e.to_string()))?;
            tx.execute("INSERT INTO map_proposals (goal_id, org_id, repo_path, change, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![goal_id, org_id, repo_path, text, sql::ts(now)]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "map.proposed", "goal", goal_id).details(json!({ "repo": repo_path })))
        })
    }

    /// Proposals still in play: their goal is neither achieved nor cancelled.
    pub fn map_proposals(&self, org_id: &str) -> Result<Vec<MapProposal>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT p.goal_id, p.repo_path, p.change FROM map_proposals p JOIN goals g ON g.id = p.goal_id WHERE p.org_id = ?1 AND g.status IN ('planned', 'active') ORDER BY p.created_at")
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).map_err(sql::err)?;
            let rows: Vec<(String, String, String)> = rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            Ok(rows.into_iter().filter_map(|(goal_id, repo_path, text)| Some(MapProposal { goal_id, repo_path, change: serde_json::from_str(&text).ok()? })).collect())
        })
    }

    /// Who owns what in this org.
    pub fn map_owners(&self, org_id: &str) -> Result<Vec<MapOwner>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT repo_path, node_id, agent_id FROM map_owners WHERE org_id = ?1")
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([org_id], |r| {
                    Ok(MapOwner {
                        repo_path: r.get(0)?,
                        node_id: r.get(1)?,
                        agent_id: r.get(2)?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Give a part of the map to an agent in this org, or clear it with `None`.
    pub fn set_map_owner(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo_path: &str,
        node_id: &str,
        agent_id: Option<&Id>,
    ) -> Result<()> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board decides who owns what"));
        }
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            match agent_id {
                Some(a) => {
                    if load_agent(tx, a)?.org_id != *org_id {
                        return Err(OrgError::invalid("That agent belongs to another org"));
                    }
                    tx.execute(
                        "INSERT INTO map_owners (org_id, repo_path, node_id, agent_id, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT (org_id, repo_path, node_id) DO UPDATE SET agent_id = excluded.agent_id, updated_at = excluded.updated_at",
                        params![org_id, repo_path, node_id, a, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                }
                None => {
                    tx.execute("DELETE FROM map_owners WHERE org_id = ?1 AND repo_path = ?2 AND node_id = ?3", params![org_id, repo_path, node_id]).map_err(sql::err)?;
                }
            }
            ledger::record(tx, now, Entry::new(org_id, actor, "map.owner_set", "org", org_id).agent_opt(agent_id.map(String::as_str)).details(json!({ "repo": repo_path, "node": node_id, "agentId": agent_id })))
        })
    }

    /// Remove every Map row for repos that no longer belong to a project.
    pub fn delete_map_repos(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo_paths: &[String],
    ) -> Result<()> {
        if repo_paths.is_empty() {
            return Ok(());
        }
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            for repo in repo_paths {
                tx.execute(
                    "DELETE FROM flows WHERE org_id = ?1 AND repo_path = ?2",
                    params![org_id, repo],
                )
                .map_err(sql::err)?;
                tx.execute(
                    "DELETE FROM findings WHERE org_id = ?1 AND repo_path = ?2",
                    params![org_id, repo],
                )
                .map_err(sql::err)?;
                tx.execute(
                    "DELETE FROM map_owners WHERE org_id = ?1 AND repo_path = ?2",
                    params![org_id, repo],
                )
                .map_err(sql::err)?;
                tx.execute(
                    "DELETE FROM map_snapshots WHERE org_id = ?1 AND repo_path = ?2",
                    params![org_id, repo],
                )
                .map_err(sql::err)?;
            }
            ledger::record(
                tx,
                now,
                Entry::new(org_id, actor, "map.repos_deleted", "org", org_id)
                    .details(json!({ "repos": repo_paths })),
            )
        })
    }
}
