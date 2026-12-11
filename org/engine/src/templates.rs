//! Installing org templates (plan/v2 01-product §1.5; features `teams/preview`,
//! `teams/install`, `teams/configuration`). The catalog and rules
//! are `org_core::templates`; install records are `org_store::templates`.
//!
//! Installing spends nothing and grants nothing: the agent starts paused, schedules start off
//! and no app is granted. Each of those stays a separate Board act, listed as a setup step.
//! Actions a template names are set to ask, but a setting the Board already chose is kept.
//!
//! Retrying a stopped install continues with the same agent, and reuses routines it made.

use org_core::connectors::ActionPolicy;
use org_core::routines::{CatchUpPolicy, ConcurrencyPolicy, RoutineStatus};
use org_core::templates::{
    catalog, is_ready, setup_steps, template, validate_choice, OrgTemplate, SetupFacts, SetupStep,
    TemplateChoice,
};
use org_core::{Actor, AgentRole, AgentStatus, BudgetScope, Id, OrgError, Result, TaskPriority};
use org_store::agents::NewAgent;
use org_store::budgets::BudgetInput;
use org_store::routines::RoutineDef;
use org_store::templates::TemplateInstall;
use serde::Serialize;

use crate::{Engine, OrgEvent};

/// A company's use of a template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledTemplate {
    pub agent_id: Id,
    pub agent_name: String,
    /// `false` when an install stopped partway. Installing again continues it.
    pub finished: bool,
    pub steps: Vec<SetupStep>,
    /// Every required step is done.
    pub ready: bool,
}

/// A catalog entry and where this company stands with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateView {
    #[serde(flatten)]
    pub template: OrgTemplate,
    /// `None` when it's not installed, or its agent was terminated.
    pub install: Option<InstalledTemplate>,
}

impl Engine {
    /// The catalog with what this company has done with each template.
    pub fn org_templates(&self, org_id: &Id) -> Result<Vec<TemplateView>> {
        self.store.org(org_id)?;
        let installs = self.store.template_installs(org_id)?;
        catalog()
            .into_iter()
            .map(|t| {
                let install = installs
                    .iter()
                    .find(|i| i.template_id == t.id)
                    .map(|i| self.installed(org_id, &t, i))
                    .transpose()?
                    .flatten();
                Ok(TemplateView {
                    template: t,
                    install,
                })
            })
            .collect()
    }

    fn installed(
        &self,
        org_id: &Id,
        t: &OrgTemplate,
        install: &TemplateInstall,
    ) -> Result<Option<InstalledTemplate>> {
        let agent = self.store.agent(&install.agent_id)?;
        if agent.status == AgentStatus::Terminated {
            return Ok(None);
        }
        let apps = self.store.connectors_view(org_id)?.apps;
        let scheduled = self.store.routines(org_id, false)?.iter().any(|r| {
            r.def.assignee_agent_id.as_deref() == Some(agent.id.as_str())
                && r.status == RoutineStatus::Active
                && t.routines.iter().any(|tr| tr.title == r.def.title)
                && r.triggers.iter().any(|tg| tg.enabled)
        });
        let facts = SetupFacts {
            active_apps: apps
                .iter()
                .filter(|a| a.active)
                .map(|a| a.toolkit.clone())
                .collect(),
            granted_apps: self.store.agent_app_grants(&agent.id)?,
            scheduled,
            resumed: agent.status != AgentStatus::Paused,
        };
        let steps = setup_steps(t, &agent.name, &facts);
        Ok(Some(InstalledTemplate {
            agent_id: agent.id,
            agent_name: agent.name,
            finished: install.finished_at.is_some(),
            ready: is_ready(&steps),
            steps,
        }))
    }

    /// Install a template as the Board edited it: a paused agent reporting to the CEO if there is one, else the Board, a
    /// budget, routines with schedules off, and its outbound actions set to ask. A name
    /// already in use is refused, so a template never takes over someone else's agent.
    pub fn install_template(
        &self,
        actor: &Actor,
        org_id: &Id,
        template_id: &str,
        choice: &TemplateChoice,
    ) -> Result<TemplateView> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board installs templates"));
        }
        let t = template(template_id)?;
        validate_choice(&t, choice)?;
        let agents = self.store.agents(org_id)?;
        let current = self
            .store
            .template_installs(org_id)?
            .into_iter()
            .find(|i| i.template_id == t.id)
            .filter(|i| {
                agents
                    .iter()
                    .any(|a| a.id == i.agent_id && a.status != AgentStatus::Terminated)
            });
        let agent_id = match current {
            Some(i) if i.finished_at.is_some() => {
                return Err(OrgError::conflict(
                    format!("{} is already installed", t.name),
                    None,
                ))
            }
            Some(i) => i.agent_id,
            None => {
                let name = choice.agent_name.trim();
                if agents.iter().any(|a| {
                    a.status != AgentStatus::Terminated && a.name.eq_ignore_ascii_case(name)
                }) {
                    return Err(OrgError::conflict(
                        format!("You already have an agent named {name}. Choose another name."),
                        None,
                    ));
                }
                let reports_to = agents
                    .iter()
                    .find(|a| {
                        a.role == AgentRole::Ceo
                            && !matches!(
                                a.status,
                                AgentStatus::Terminated | AgentStatus::PendingApproval
                            )
                    })
                    .map(|a| a.id.clone());
                let id = self
                    .store
                    .hire_agent(
                        actor,
                        NewAgent {
                            org_id: org_id.clone(),
                            name: name.to_string(),
                            role: t.role,
                            title: Some(t.agent_name.clone()),
                            icon: None,
                            reports_to,
                            capabilities: None,
                            provider: "claude".into(),
                            account_id: None,
                            model: None,
                            effort: None,
                            instructions: choice.instructions.clone(),
                            autonomy: Some(1),
                            built_in: false,
                        },
                    )?
                    .agent
                    .id;
                self.store
                    .begin_template_install(actor, org_id, &t.id, &id)?;
                id
            }
        };
        self.store.set_budget(
            actor,
            org_id,
            BudgetScope::Agent,
            &agent_id,
            BudgetInput {
                amount: choice.monthly_budget,
                warn_percent: None,
                hard_stop: None,
            },
        )?;
        self.create_template_routines(actor, org_id, &t, &agent_id)?;
        self.apply_template_policies(actor, org_id)?;
        self.store
            .finish_template_install(actor, org_id, &t.id, &agent_id)?;
        self.emit(OrgEvent::Agent(agent_id));
        self.emit(OrgEvent::Org(org_id.clone()));
        let view = self.org_templates(org_id)?;
        view.into_iter()
            .find(|v| v.template.id == t.id)
            .ok_or_else(|| OrgError::not_found("Template"))
    }

    fn create_template_routines(
        &self,
        actor: &Actor,
        org_id: &Id,
        t: &OrgTemplate,
        agent_id: &Id,
    ) -> Result<()> {
        let existing = self.store.routines(org_id, true)?;
        for r in &t.routines {
            let made = existing.iter().find(|e| {
                e.def.title == r.title
                    && e.def.assignee_agent_id.as_deref() == Some(agent_id.as_str())
            });
            let routine = match made {
                Some(found) => found.clone(),
                None => self.store.create_routine(
                    actor,
                    org_id,
                    RoutineDef {
                        title: r.title.clone(),
                        description: Some(r.description.clone()),
                        assignee_agent_id: Some(agent_id.clone()),
                        project_id: None,
                        goal_id: None,
                        priority: TaskPriority::Medium,
                        concurrency_policy: ConcurrencyPolicy::CoalesceIfActive,
                        catch_up_policy: CatchUpPolicy::SkipMissed,
                        variables: Vec::new(),
                        folder: Some(t.name.clone()),
                    },
                )?,
            };
            if routine.triggers.is_empty() {
                let added = self.store.add_routine_trigger(
                    actor,
                    &routine.id,
                    r.recurrence.clone(),
                    Some(&r.schedule),
                )?;
                for trigger in added.triggers.iter().filter(|tg| tg.enabled) {
                    self.store
                        .update_routine_trigger(actor, &trigger.id, Some(false), None)?;
                }
            }
        }
        Ok(())
    }

    /// Set the outbound actions of installed templates to ask, once a connection exists.
    /// Actions the Board already set are left alone. Nothing happens with no connection, so
    /// connecting calls this too.
    pub(crate) fn apply_template_policies(&self, actor: &Actor, org_id: &Id) -> Result<()> {
        let Some(conn) = self.store.app_connection(org_id)? else {
            return Ok(());
        };
        for install in self.store.template_installs(org_id)? {
            let Ok(t) = template(&install.template_id) else {
                continue;
            };
            for action in &t.ask_actions {
                if self.store.action_policy(&conn.id, action)?.is_none() {
                    self.store.set_action_policy(
                        actor,
                        &conn.id,
                        action,
                        Some(ActionPolicy::Ask),
                    )?;
                }
            }
        }
        Ok(())
    }
}
