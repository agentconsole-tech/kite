//! Team packages, the parts with effects (`teams/discovery`,
//! `preview`, `install`, `configuration`; `cli/src/commands/client/teams.ts`,
//! `server/src/services/teams-catalog*`). The catalog and install choices are
//! `org_core::teams`; a team installs through the company import
//! (`crate::portability`) into the current company, clashing names getting
//! a copy ("Engineer (2)"), so preview and install agree. After the import the
//! team's manager is put under the chosen existing agent. Configuration is
//! the agent setup check (CLI, sign-in, model) for each installed agent.

use org_core::portability::{ImportPlan, OnConflict};
use org_core::teams::{self, summarize, TeamOptions, TeamSummary};
use org_core::{Actor, AgentStatus, Id, OrgError, Result};
use org_store::agents::AgentPatch;
use serde::Serialize;

use crate::portability::{ImportReport, ImportTarget};
use crate::ports::AgentCheck;
use crate::{Engine, OrgEvent};

/// One agent of a team, as the detail view shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamAgentView {
    pub key: String,
    pub name: String,
    pub role: String,
    pub title: Option<String>,
    /// The teammate it reports to, by name; `None` = the team's manager.
    pub reports_to: Option<String>,
    pub provider: String,
    pub model: Option<String>,
    pub capabilities: Option<String>,
    pub instructions: String,
}

/// What a team holds, for inspecting before a preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamDetail {
    #[serde(flatten)]
    pub summary: TeamSummary,
    pub manager: String,
    /// Every agent in full, manager first (the summary's `agents` is the one-line list).
    pub members: Vec<TeamAgentView>,
}

/// What installing would do in this company.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamPreview {
    pub plan: ImportPlan,
    /// Who the manager will report to, by name; `None` = the Board.
    pub reports_to: Option<String>,
}

/// One installed agent's setup check.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentReadiness {
    pub agent_id: Id,
    pub name: String,
    pub check: AgentCheck,
}

/// What an install did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInstall {
    pub report: ImportReport,
    /// The installed agents, manager first.
    pub agent_ids: Vec<Id>,
}

impl Engine {
    /// The team catalog (Kite's built-in teams).
    pub fn team_catalog(&self) -> Vec<TeamSummary> {
        teams::catalog().iter().map(summarize).collect()
    }

    /// One team's contents: agents with their roles, instructions and harness.
    pub fn team_detail(&self, slug: &str) -> Result<TeamDetail> {
        let t = teams::team(slug)?;
        let name_of = |k: &str| {
            t.package
                .agents
                .iter()
                .find(|a| a.key == k)
                .map(|a| a.name.clone())
        };
        let mut members: Vec<TeamAgentView> = t
            .package
            .agents
            .iter()
            .map(|a| TeamAgentView {
                key: a.key.clone(),
                name: a.name.clone(),
                role: a.role.as_str().into(),
                title: a.title.clone(),
                reports_to: a.reports_to.as_deref().and_then(name_of),
                provider: a.provider.clone(),
                model: a.model.clone(),
                capabilities: a.capabilities.clone(),
                instructions: a.instructions.clone(),
            })
            .collect();
        members.sort_by_key(|a| a.key != t.manager);
        Ok(TeamDetail {
            summary: summarize(&t),
            manager: t.manager.clone(),
            members,
        })
    }

    fn manager_target(
        &self,
        org_id: &Id,
        options: &TeamOptions,
    ) -> Result<Option<org_core::Agent>> {
        options
            .reports_to
            .as_ref()
            .map(|id| {
                let a = self.store.agent(id)?;
                if a.org_id != *org_id
                    || matches!(
                        a.status,
                        AgentStatus::Terminated | AgentStatus::PendingApproval
                    )
                {
                    return Err(OrgError::invalid(
                        "The team can only report to an active agent in this company",
                    ));
                }
                Ok(a)
            })
            .transpose()
    }

    /// What installing `slug` into `org_id` with `options` would create; writes nothing.
    pub fn preview_team(
        &self,
        org_id: &Id,
        slug: &str,
        options: &TeamOptions,
    ) -> Result<TeamPreview> {
        let t = teams::team(slug)?;
        let pkg = teams::with_options(&t, options)?;
        let manager = self.manager_target(org_id, options)?;
        let mut plan = self.preview_import(
            &pkg,
            &ImportTarget::Existing {
                org_id: org_id.clone(),
                on_conflict: OnConflict::Rename,
            },
        )?;
        plan.company_name = t.name.clone();
        Ok(TeamPreview {
            plan,
            reports_to: manager.map(|m| m.name),
        })
    }

    /// Install `slug` into `org_id` as previewed (Board only). Agents start paused and schedules off.
    pub fn install_team(
        &self,
        actor: &Actor,
        org_id: &Id,
        slug: &str,
        options: &TeamOptions,
    ) -> Result<TeamInstall> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board installs a team"));
        }
        let t = teams::team(slug)?;
        let pkg = teams::with_options(&t, options)?;
        let manager = self.manager_target(org_id, options)?;
        let report = self.import_company(
            actor,
            &pkg,
            &ImportTarget::Existing {
                org_id: org_id.clone(),
                on_conflict: OnConflict::Rename,
            },
        )?;
        let root = report
            .agent_ids
            .get(&t.manager)
            .cloned()
            .ok_or_else(|| OrgError::storage("The team's manager wasn't created"))?;
        if let Some(m) = &manager {
            self.store.update_agent(
                actor,
                &root,
                AgentPatch {
                    reports_to: Some(Some(m.id.clone())),
                    ..Default::default()
                },
            )?;
        }
        let mut agent_ids: Vec<Id> = report.agent_ids.values().cloned().collect();
        agent_ids.sort_by_key(|id| *id != root);
        self.store
            .record_team_install(actor, org_id, &t.slug, &root, agent_ids.len())?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(TeamInstall { report, agent_ids })
    }

    /// Can each of these agents run? (`teams/configuration`): the harness, sign-in and model.
    pub async fn team_setup(&self, agent_ids: &[Id]) -> Result<Vec<AgentReadiness>> {
        let mut out = Vec::new();
        for id in agent_ids {
            let agent = self.store.agent(id)?;
            out.push(AgentReadiness {
                agent_id: agent.id.clone(),
                name: agent.name.clone(),
                check: self.check_agent(id).await?,
            });
        }
        Ok(out)
    }
}
