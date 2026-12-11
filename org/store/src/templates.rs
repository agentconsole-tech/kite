//! Which org templates a company has installed (`server/src/services/teams-catalog`;
//! feature `teams/install`). The catalog itself is code, in `org_core::templates`.
//!
//! An install is several writes, so its row exists from just after the hire with `finished_at`
//! empty. A retry can then tell its own half-made agent from someone else's with that name.

use org_core::{Actor, Id, Result, Timestamp};
use rusqlite::{params, Row};
use serde::Serialize;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

/// One template in one company.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInstall {
    pub org_id: Id,
    pub template_id: String,
    pub agent_id: Id,
    /// `None` while an install is under way, or if it stopped partway.
    pub finished_at: Option<Timestamp>,
}

fn row_to_install(r: &Row<'_>) -> rusqlite::Result<TemplateInstall> {
    Ok(TemplateInstall {
        org_id: r.get("org_id")?,
        template_id: r.get("template_id")?,
        agent_id: r.get("agent_id")?,
        finished_at: sql::get_ts_opt(r, "finished_at")?,
    })
}

impl OrgStore {
    /// The company's installs, including any that stopped partway.
    pub fn template_installs(&self, org_id: &str) -> Result<Vec<TemplateInstall>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT * FROM org_template_installs WHERE org_id = ?1 ORDER BY template_id",
                )
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_install).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)
        })
    }

    /// Start an install with its newly hired agent. Replaces an earlier install of this
    /// template, whose agent the engine has checked is terminated.
    pub fn begin_template_install(
        &self,
        actor: &Actor,
        org_id: &Id,
        template_id: &str,
        agent_id: &Id,
    ) -> Result<()> {
        self.write(|tx, now| {
            tx.execute(
                "INSERT INTO org_template_installs (org_id, template_id, agent_id, finished_at, created_at) VALUES (?1, ?2, ?3, NULL, ?4)
                 ON CONFLICT (org_id, template_id) DO UPDATE SET agent_id = excluded.agent_id, finished_at = NULL, created_at = excluded.created_at",
                params![org_id, template_id, agent_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "template.install_started", "agent", agent_id).agent(agent_id).details(serde_json::json!({ "template": template_id })))?;
            Ok(())
        })
    }

    /// Mark an install complete.
    pub fn finish_template_install(
        &self,
        actor: &Actor,
        org_id: &Id,
        template_id: &str,
        agent_id: &Id,
    ) -> Result<()> {
        self.write(|tx, now| {
            tx.execute("UPDATE org_template_installs SET finished_at = ?1 WHERE org_id = ?2 AND template_id = ?3 AND agent_id = ?4", params![sql::ts(now), org_id, template_id, agent_id]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "template.installed", "agent", agent_id).agent(agent_id).details(serde_json::json!({ "template": template_id })))?;
            Ok(())
        })
    }

    /// Record that a team package was installed (`teams/install`): one Ledger
    /// entry naming the team and its manager. The agents, projects and routines it made
    /// each have their own entries already.
    pub fn record_team_install(
        &self,
        actor: &Actor,
        org_id: &Id,
        slug: &str,
        manager_id: &Id,
        agents: usize,
    ) -> Result<()> {
        self.write(|tx, now| {
            ledger::record(
                tx,
                now,
                Entry::new(org_id, actor, "team.installed", "agent", manager_id)
                    .agent(manager_id)
                    .details(serde_json::json!({ "team": slug, "agents": agents })),
            )
        })
    }
}
