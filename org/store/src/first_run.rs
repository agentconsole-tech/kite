//! Where the first run is, so it survives quitting
//! (`company_onboarding_seeds`; feature `onboarding/resume`). One row: this is one person's
//! Mac. It holds only the wizard's position, so it writes no Ledger entries; what the
//! steps actually do (hiring, goals) is recorded by those actions.

use org_core::first_run::{FirstRunStep, StarterAgent};
use org_core::{Id, Result};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;

use crate::sql;
use crate::OrgStore;

/// The wizard's position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstRunState {
    pub step: FirstRunStep,
    /// Set once the company exists.
    pub org_id: Option<Id>,
    pub repo_path: Option<String>,
    /// The team was hired, so going back can't hire it twice.
    pub hired: bool,
    /// The team as edited in the wizard (harness, model, account, environment),
    /// so a reload resumes the Board's choices rather than the proposal.
    #[serde(default)]
    pub team: Vec<StarterAgent>,
}

impl OrgStore {
    /// The wizard's saved position, if a run was ever started.
    pub fn first_run(&self) -> Result<Option<FirstRunState>> {
        self.read(|c| {
            c.query_row(
                "SELECT step, org_id, repo_path, hired, team_json FROM first_run WHERE id = 1",
                [],
                |r| {
                    let team: String = r.get("team_json")?;
                    Ok(FirstRunState {
                        step: sql::get_enum(r, "step", FirstRunStep::parse)?,
                        org_id: r.get("org_id")?,
                        repo_path: r.get("repo_path")?,
                        hired: sql::get_bool(r, "hired")?,
                        team: serde_json::from_str(&team).unwrap_or_default(),
                    })
                },
            )
            .optional()
            .map_err(sql::err)
        })
    }

    /// Save the wizard's position.
    pub fn save_first_run(&self, s: &FirstRunState) -> Result<()> {
        self.write(|tx, now| {
            tx.execute(
                "INSERT INTO first_run (id, step, org_id, repo_path, hired, team_json, updated_at) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (id) DO UPDATE SET step = excluded.step, org_id = excluded.org_id, repo_path = excluded.repo_path, hired = excluded.hired, team_json = excluded.team_json, updated_at = excluded.updated_at",
                params![s.step.as_str(), s.org_id, s.repo_path, s.hired, serde_json::to_string(&s.team).unwrap_or_else(|_| "[]".into()), sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }
}
