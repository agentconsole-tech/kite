//! Quick AI services, the calls (features `companies/decision-models`,
//! `companies/fast-responses`). Rules and prompts are `org_core::ai_services`,
//! settings and history `org_store::ai_services`; the model is the
//! `QuickModel` port (`EngineConfig::quick`).
//!
//! - `decide_route` is the decision model's first real use: the Ask bar's
//!   "ask anyone" when the person has no primary agent. Any failure falls
//!   back to the lead, so a bad answer costs a little time, never a wrong reply.
//! - `fast_ack` posts a one-line acknowledgement in a conversation. It runs
//!   beside the agent's turn (never blocks it), only with the company setting
//!   on and the `experimental.fast-responses` flag set, and is dropped if the
//!   agent's real reply landed first.

use std::time::Instant;

use org_core::ai_services::{self, admit, AiSettings, Candidate, FAST_MARK};
use org_core::{Actor, AgentStatus, Id, OrgError, Result};
use org_store::ai_services::{CallStatus, Invocation, NewInvocation, Service};

use crate::{Engine, OrgEvent};

/// The Fast responses flag.
pub const FAST_FLAG: &str = "experimental.fast-responses";

impl Engine {
    async fn quick_call(
        &self,
        model: Option<&str>,
        system: &str,
        prompt: &str,
    ) -> std::result::Result<(String, i64), (String, i64)> {
        let started = Instant::now();
        let Some(quick) = self.config.quick.clone() else {
            return Err((ai_services::Unavailable::NoModel.explain().into(), 0));
        };
        let out = quick.complete(model, system, prompt).await;
        let ms = started.elapsed().as_millis() as i64;
        out.map(|t| (t, ms)).map_err(|e| (e, ms))
    }

    #[allow(clippy::too_many_arguments)]
    fn log_call(
        &self,
        org_id: &str,
        service: Service,
        feature: &str,
        model: Option<&str>,
        status: CallStatus,
        outcome: Option<&str>,
        error: Option<&str>,
        task_id: Option<&str>,
        ms: i64,
    ) -> Result<Invocation> {
        self.store.record_invocation(NewInvocation {
            org_id,
            service,
            feature,
            model,
            status,
            outcome,
            error,
            task_id,
            duration_ms: ms,
        })
    }

    /// A company's AI services settings.
    pub fn ai_settings(&self, org_id: &Id) -> Result<AiSettings> {
        self.store.ai_settings(org_id)
    }

    /// Save AI services settings (Board only).
    pub fn set_ai_settings(
        &self,
        actor: &Actor,
        org_id: &Id,
        settings: AiSettings,
    ) -> Result<AiSettings> {
        let s = self.store.set_ai_settings(actor, org_id, settings)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(s)
    }

    /// A service's recent calls.
    pub fn ai_history(&self, org_id: &Id, service: Service) -> Result<Vec<Invocation>> {
        self.store.invocations(org_id, service)
    }

    /// Ask the decision model which agent should answer `message`. `None` when it's
    /// off, unavailable or its answer didn't parse (each recorded), so the caller
    /// keeps its own rule.
    pub(crate) async fn decide_route(&self, org_id: &Id, message: &str) -> Result<Option<Id>> {
        let settings = self.store.ai_settings(org_id)?;
        if admit(
            &settings,
            ai_services::FEATURE_ASK_ROUTE,
            self.config.quick.is_some(),
        )
        .is_err()
        {
            return Ok(None);
        }
        let agents: Vec<Candidate> = self
            .store
            .agents(org_id)?
            .into_iter()
            .filter(|a| matches!(a.status, AgentStatus::Idle | AgentStatus::Running))
            .map(|a| Candidate {
                id: a.id,
                name: a.name,
                role: a.role.as_str().into(),
                capabilities: a.capabilities,
            })
            .collect();
        if agents.len() < 2 {
            return Ok(None);
        }
        let model = settings.decision_model.as_deref();
        let (system, prompt) = ai_services::route_prompt(message, &agents);
        let feature = ai_services::FEATURE_ASK_ROUTE;
        match self.quick_call(model, &system, &prompt).await {
            Ok((reply, ms)) => match ai_services::parse_route(&reply, &agents) {
                Ok((id, reason)) => {
                    let name = agents
                        .iter()
                        .find(|a| a.id == id)
                        .map(|a| a.name.as_str())
                        .unwrap_or("");
                    self.log_call(
                        org_id,
                        Service::Decision,
                        feature,
                        model,
                        CallStatus::Ok,
                        Some(&format!("{name}: {reason}")),
                        None,
                        None,
                        ms,
                    )?;
                    Ok(Some(id))
                }
                Err(e) => {
                    self.log_call(
                        org_id,
                        Service::Decision,
                        feature,
                        model,
                        CallStatus::Failed,
                        None,
                        Some(&e.to_string()),
                        None,
                        ms,
                    )?;
                    Ok(None)
                }
            },
            Err((e, ms)) => {
                self.log_call(
                    org_id,
                    Service::Decision,
                    feature,
                    model,
                    CallStatus::Failed,
                    None,
                    Some(&e),
                    None,
                    ms,
                )?;
                Ok(None)
            }
        }
    }

    /// Run the decision model's fixed test (it must be turned on) and record it.
    pub async fn test_decision_model(&self, actor: &Actor, org_id: &Id) -> Result<Invocation> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board tests AI services"));
        }
        let settings = self.store.ai_settings(org_id)?;
        if let Err(why) = admit(
            &settings,
            ai_services::FEATURE_TEST,
            self.config.quick.is_some(),
        ) {
            return Err(OrgError::conflict(why.explain(), None));
        }
        let model = settings.decision_model.as_deref();
        let (system, prompt) = ai_services::test_prompt();
        let inv = match self.quick_call(model, &system, &prompt).await {
            Ok((reply, ms)) => match ai_services::check_test(&reply) {
                Ok(ok) => self.log_call(
                    org_id,
                    Service::Decision,
                    ai_services::FEATURE_TEST,
                    model,
                    CallStatus::Ok,
                    Some(&ok),
                    None,
                    None,
                    ms,
                )?,
                Err(e) => self.log_call(
                    org_id,
                    Service::Decision,
                    ai_services::FEATURE_TEST,
                    model,
                    CallStatus::Failed,
                    Some(reply.trim()),
                    Some(&e.to_string()),
                    None,
                    ms,
                )?,
            },
            Err((e, ms)) => self.log_call(
                org_id,
                Service::Decision,
                ai_services::FEATURE_TEST,
                model,
                CallStatus::Failed,
                None,
                Some(&e),
                None,
                ms,
            )?,
        };
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(inv)
    }

    fn fast_on(&self, org_id: &str) -> Result<Option<AiSettings>> {
        let s = self.store.ai_settings(org_id)?;
        Ok((s.fast_enabled && self.store.require_flag(FAST_FLAG).is_ok()).then_some(s))
    }

    /// Post a fast acknowledgement for `message` in the conversation `task_id`
    /// with `agent_id`, if on. Called beside the turn; returns what it recorded.
    pub async fn fast_ack(
        &self,
        org_id: &Id,
        task_id: &Id,
        agent_id: &Id,
        message: &str,
    ) -> Result<Option<Invocation>> {
        let Some(settings) = self.fast_on(org_id)? else {
            return Ok(None);
        };
        let agent = self.store.agent(agent_id)?;
        let model = settings.fast_model.as_deref();
        let asked_at = self.store.now();
        let (system, prompt) = ai_services::ack_prompt(&agent.name, agent.role.as_str(), message);
        let feature = "conversation";
        let inv = match self.quick_call(model, &system, &prompt).await {
            Ok((reply, ms)) => match ai_services::clean_ack(&reply) {
                // Too late to be useful: the agent already answered.
                _ if self.store.comments(task_id)?.iter().any(|c| {
                    c.created_at >= asked_at && c.author == Actor::Agent(agent_id.clone())
                }) =>
                {
                    self.log_call(
                        org_id,
                        Service::Fast,
                        feature,
                        model,
                        CallStatus::Skipped,
                        None,
                        Some("The agent replied first"),
                        Some(task_id),
                        ms,
                    )?
                }
                Some(text) => {
                    self.store.add_comment(
                        &Actor::System,
                        task_id,
                        &format!("{FAST_MARK}{text}"),
                        None,
                    )?;
                    self.emit(OrgEvent::Task(task_id.clone()));
                    self.log_call(
                        org_id,
                        Service::Fast,
                        feature,
                        model,
                        CallStatus::Ok,
                        Some(&text),
                        None,
                        Some(task_id),
                        ms,
                    )?
                }
                None => self.log_call(
                    org_id,
                    Service::Fast,
                    feature,
                    model,
                    CallStatus::Failed,
                    None,
                    Some("The model returned nothing usable"),
                    Some(task_id),
                    ms,
                )?,
            },
            Err((e, ms)) => self.log_call(
                org_id,
                Service::Fast,
                feature,
                model,
                CallStatus::Failed,
                None,
                Some(&e),
                Some(task_id),
                ms,
            )?,
        };
        Ok(Some(inv))
    }

    /// Try the fast-response model on a sample message (recorded; nothing is posted).
    pub async fn test_fast_response(&self, actor: &Actor, org_id: &Id) -> Result<Invocation> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board tests AI services"));
        }
        let Some(settings) = self.fast_on(org_id)? else {
            return Err(OrgError::conflict(
                "Turn on Fast responses (and its flag in Settings → Experimental) first",
                None,
            ));
        };
        let model = settings.fast_model.as_deref();
        let (system, prompt) = ai_services::ack_prompt(
            "Ada",
            "engineer",
            "Can you check why yesterday's deploy failed?",
        );
        let inv = match self.quick_call(model, &system, &prompt).await {
            Ok((reply, ms)) => match ai_services::clean_ack(&reply) {
                Some(t) => self.log_call(
                    org_id,
                    Service::Fast,
                    ai_services::FEATURE_TEST,
                    model,
                    CallStatus::Ok,
                    Some(&t),
                    None,
                    None,
                    ms,
                )?,
                None => self.log_call(
                    org_id,
                    Service::Fast,
                    ai_services::FEATURE_TEST,
                    model,
                    CallStatus::Failed,
                    None,
                    Some("The model returned nothing usable"),
                    None,
                    ms,
                )?,
            },
            Err((e, ms)) => self.log_call(
                org_id,
                Service::Fast,
                ai_services::FEATURE_TEST,
                model,
                CallStatus::Failed,
                None,
                Some(&e),
                None,
                ms,
            )?,
        };
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(inv)
    }
}
