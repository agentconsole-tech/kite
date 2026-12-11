//! Running flows (plan/v2 03-architecture "flow runner over edges", 04-roadmap M4). Rules are
//! `org_core::flows`; records are `org_store::flows`.
//!
//! Requests go out through a port, which the app fills with Kite's HTTP engine. Steps run in
//! order and stop at the first failure, since later steps depend on earlier ones. Redirects
//! aren't followed, so a sign-in header can't travel to another host. Secret values are
//! read per run, sent only in that step's sign-in, and scrubbed from anything kept.

use std::collections::HashMap;
use std::time::Instant;

use org_core::flows::{
    check_contract, extract_vars, interpolate, vendor_status_step, FlowAuth, FlowKind, FlowStep,
    FlowTrigger, StepResult, STEP_TIMEOUT_MS,
};
use org_core::secrets::redact;
use org_core::{Actor, Id, OrgError, Result};
use org_store::flows::{Flow, FlowInput};

use crate::ports::{FlowRequest, HttpSender};
use crate::{Engine, OrgEvent};

fn base64(input: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(input)
}

impl Engine {
    fn http(&self) -> Result<&std::sync::Arc<dyn HttpSender>> {
        self.config
            .http
            .as_ref()
            .ok_or_else(|| OrgError::invalid("Flows aren't available here"))
    }

    /// Run a flow now, as the Board or the schedule. Failing is a normal result, not an error.
    pub async fn run_flow(&self, id: &Id, trigger: FlowTrigger) -> Result<Flow> {
        self.http()?;
        let flow = self.store.claim_flow(id)?;
        let mut vars: HashMap<String, String> = HashMap::new();
        let mut results = Vec::new();
        for step in &flow.steps {
            let r = self.run_step(&flow.org_id, step, &mut vars).await;
            let failed = !r.failures.is_empty();
            results.push(r);
            if failed {
                break;
            }
        }
        let done = self.store.finish_flow_run(id, trigger, &results)?;
        self.emit(OrgEvent::Org(flow.org_id.clone()));
        if let Some(t) = &done.open_task_id {
            self.emit(OrgEvent::Task(t.clone()));
        }
        self.poke();
        Ok(done)
    }

    async fn run_step(
        &self,
        org_id: &str,
        step: &FlowStep,
        vars: &mut HashMap<String, String>,
    ) -> StepResult {
        let mut out = StepResult {
            name: step.name.clone(),
            status: None,
            ms: 0,
            failures: Vec::new(),
        };
        let mut scrub: Vec<String> = Vec::new();
        match self.send_step(org_id, step, vars, &mut scrub).await {
            Err(e) => out.failures.push(e),
            Ok((status, body, ms)) => {
                out.status = Some(status);
                out.ms = ms;
                out.failures = check_contract(&step.expect, status, &body, ms);
                if out.failures.is_empty() {
                    out.failures = extract_vars(&step.extract, &body, vars);
                }
            }
        }
        out.failures = out.failures.iter().map(|f| redact(f, &scrub)).collect();
        out
    }

    async fn send_step(
        &self,
        org_id: &str,
        step: &FlowStep,
        vars: &HashMap<String, String>,
        scrub: &mut Vec<String>,
    ) -> std::result::Result<(u16, String, u64), String> {
        let url = interpolate(&step.url, vars)?;
        let body = step
            .body
            .as_deref()
            .map(|b| interpolate(b, vars))
            .transpose()?;
        let mut headers = Vec::with_capacity(step.headers.len() + 1);
        for (k, v) in &step.headers {
            headers.push((k.clone(), interpolate(v, vars)?));
        }
        if let Some(name) = step.auth.secret_name() {
            let secret = self
                .store
                .secrets(org_id)
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|s| s.name == name)
                .ok_or_else(|| format!("There's no secret called {name}"))?;
            let value = self
                .read_secret_value(&secret.id, secret.latest_version)
                .await
                .map_err(|e| e.to_string())?;
            scrub.push(value.expose().to_string());
            headers.push(match &step.auth {
                FlowAuth::Bearer { .. } => (
                    "authorization".to_string(),
                    format!("Bearer {}", value.expose()),
                ),
                FlowAuth::Basic { username, .. } => (
                    "authorization".to_string(),
                    format!(
                        "Basic {}",
                        base64(&format!("{username}:{}", value.expose()))
                    ),
                ),
                FlowAuth::ApiKey { header, .. } => (header.clone(), value.expose().to_string()),
                FlowAuth::None => unreachable!("no secret name"),
            });
        }
        let started = Instant::now();
        let res = self
            .http()
            .map_err(|e| e.to_string())?
            .send(FlowRequest {
                method: step.method.clone(),
                url,
                headers,
                body,
                timeout_ms: STEP_TIMEOUT_MS,
            })
            .await?;
        Ok((res.status, res.body, started.elapsed().as_millis() as u64))
    }

    /// Save an hourly status check for a vendor on the Map, if Kite knows its status page.
    pub fn add_vendor_check(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo_path: &str,
        node_id: &str,
        label: &str,
    ) -> Result<Flow> {
        let step = vendor_status_step(label).ok_or_else(|| {
            OrgError::invalid(format!("Kite doesn't know {label}'s status page yet"))
        })?;
        let f = self.store.create_flow(
            actor,
            org_id,
            FlowInput {
                name: format!("{} status", label.trim()),
                kind: FlowKind::Vendor,
                repo_path: Some(repo_path.to_string()),
                from_node: None,
                to_node: Some(node_id.to_string()),
                steps: vec![step],
                recurrence: Some(agent_core::Recurrence::EveryHours { hours: 1 }),
                allow_writes: false,
            },
        )?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(f)
    }

    /// Run the flows whose time has come, one after another, beside the orchestrator: a
    /// slow API shouldn't hold up agents. One that's still going is left for its next time.
    pub async fn run_due_flows(&self) -> Result<usize> {
        if self.config.http.is_none() {
            return Ok(0);
        }
        let mut ran = 0;
        for id in self.store.take_due_flows()? {
            match self.run_flow(&id, FlowTrigger::Schedule).await {
                Ok(_) => ran += 1,
                Err(e) => tracing::warn!(target: "kite::org", "a scheduled flow didn't run: {e}"),
            }
        }
        Ok(ran)
    }
}
