//! M8 runtime operations, the parts with effects:
//!
//! - **Execution environments** (`execution-environments/*`): save
//!   SSH targets, probe them (or this Mac) with a bounded command, and bind
//!   agents and projects. Runs on an SSH target are `org_engine::remote`.
//! - **Agent observability** (`companies/agent-observability`): the OTLP
//!   variables added to each run's environment, headers from a company secret,
//!   and a test event sent through the flows HTTP port.
//! - **Prompt-injection guard** (`companies/prompt-injection-prevention`):
//!   `guard_incoming` over text from outside (app results, channel messages),
//!   optionally confirmed by the decision model, recorded as detections.
//! - **Vault references** (`secrets/vault-import`): secrets read with an
//!   outside vault's CLI when used, never stored.
//! - **Workspace services** (`workspaces/services`): commands in a task's
//!   worktree through the supervised `ServiceRunner`, watched for exit and URL.
//! - **Runtime setup** (`instance-operations/runtime-setup`): each harness's
//!   install state, version check and install hints.
//!
//! Rules live in `org_core::{environments, observability, injection, vault_refs,
//! services, runtime_setup}`; records in `org_store::{environments,
//! runtime_settings, services, secrets}`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use org_core::environments::{
    capabilities, parse_probe, ssh_args, Capabilities, EnvKind, ProbeResult, SshTarget,
    PROBE_SCRIPT,
};
use org_core::injection::{self, GuardMode, GuardSettings};
use org_core::observability::{self, ObservabilitySettings};
use org_core::secrets::SecretValue;
use org_core::services::{find_url, ServiceStatus};
use org_core::{Actor, Agent, Id, OrgError, Result, Task};
use org_store::environments::{BindTarget, Environment};
use org_store::runtime_settings::GuardEvent;
use org_store::secrets::Secret;
use org_store::services::WorkspaceService;
use serde::Serialize;

use crate::ports::{CommandOutput, CommandRunner, FlowRequest};
use crate::{Engine, OrgEvent};

/// Time a probe or vault read may take.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

/// The system's commands, run with the user's login-shell PATH (a GUI app's is minimal).
#[derive(Debug, Default)]
pub struct SystemCommands;

#[async_trait]
impl CommandRunner for SystemCommands {
    async fn run(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
    ) -> std::result::Result<CommandOutput, String> {
        let path = tokio::task::spawn_blocking(agent_providers::env::login_shell_path)
            .await
            .ok()
            .flatten();
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        if let Some(p) = path {
            cmd.env("PATH", p);
        }
        let out = tokio::time::timeout(timeout, cmd.output())
            .await
            .map_err(|_| format!("{program} took longer than {} s", timeout.as_secs()))?
            .map_err(|e| format!("Couldn't run {program}: {e}"))?;
        Ok(CommandOutput {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into(),
            stderr: String::from_utf8_lossy(&out.stderr).into(),
        })
    }
}

/// The local environment plus saved ones, with what each can do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentView {
    /// `None` for this Mac.
    pub environment: Option<Environment>,
    pub name: String,
    pub kind: EnvKind,
    pub capabilities: Capabilities,
}

/// One harness on this Mac.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    pub provider: String,
    pub name: String,
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    /// At or above the version Kite was verified with (`None` = unknown).
    pub verified: Option<bool>,
    pub install: Option<String>,
    pub sign_in: Option<String>,
    pub min_version: Option<String>,
    pub docs: Option<String>,
    /// Kite's adapter for it has been run against the real CLI.
    pub adapter_verified: bool,
}

/// What a vault read showed (never the value).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultCheck {
    pub ok: bool,
    /// Characters read, so the Board can tell something came back.
    pub length: usize,
    pub error: Option<String>,
}

impl Engine {
    pub(crate) fn commands(&self) -> Arc<dyn CommandRunner> {
        self.config
            .commands
            .clone()
            .unwrap_or_else(|| Arc::new(SystemCommands))
    }

    // ─── Environments ───────────────────────────────────────────────────

    /// This Mac plus a company's saved environments.
    pub fn environment_views(&self, org_id: &Id) -> Result<Vec<EnvironmentView>> {
        let mut out = vec![EnvironmentView {
            environment: None,
            name: "This Mac".into(),
            kind: EnvKind::Local,
            capabilities: capabilities(EnvKind::Local),
        }];
        out.extend(
            self.store
                .environments(org_id)?
                .into_iter()
                .map(|e| EnvironmentView {
                    name: e.name.clone(),
                    kind: e.kind,
                    capabilities: capabilities(e.kind),
                    environment: Some(e),
                }),
        );
        Ok(out)
    }

    /// Probe an environment (`None` = this Mac) and keep the result.
    pub async fn probe_environment(&self, environment_id: Option<&Id>) -> Result<ProbeResult> {
        let target = environment_id
            .map(|id| self.store.environment(id))
            .transpose()?;
        let (program, args): (String, Vec<String>) = match &target {
            None => ("/bin/sh".into(), vec!["-c".into(), PROBE_SCRIPT.into()]),
            Some(e) if e.kind == EnvKind::Sandbox => {
                let image = e.target.image.clone().unwrap_or_default();
                (
                    "docker".into(),
                    vec![
                        "image".into(),
                        "inspect".into(),
                        image,
                        "--format".into(),
                        "{{.Os}}|{{.Architecture}}|{{index .RepoDigests 0}}".into(),
                    ],
                )
            }
            Some(e) => ("ssh".into(), ssh_args(&e.target, PROBE_SCRIPT)),
        };
        let result = match self.commands().run(&program, &args, COMMAND_TIMEOUT).await {
            Ok(o) if target.as_ref().is_some_and(|e| e.kind == EnvKind::Sandbox) => {
                let mut parts = o.stdout.trim().split('|');
                let os = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
                let arch = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
                let digest = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
                let mut problems = Vec::new();
                if !o.ok {
                    problems.push(format!(
                        "Docker couldn't inspect the image: {}",
                        o.stderr.lines().next().unwrap_or("no reason").trim()
                    ));
                }
                if digest.is_none() {
                    problems.push("The image has no repo digest; pin it with @sha256 for an immutable identity".into());
                }
                ProbeResult {
                    reachable: o.ok,
                    os,
                    arch,
                    git: None,
                    agent_cli: None,
                    image_digest: digest,
                    problems,
                }
            }
            Ok(o) => parse_probe(o.ok, &o.stdout, &o.stderr),
            Err(e) => ProbeResult {
                reachable: false,
                problems: vec![e],
                ..Default::default()
            },
        };
        if let Some(e) = &target {
            self.store.record_probe(&e.id, &result)?;
            self.emit(OrgEvent::Org(e.org_id.clone()));
        }
        Ok(result)
    }

    /// Save an SSH or sandbox environment.
    pub fn save_environment(
        &self,
        actor: &Actor,
        org_id: &Id,
        id: Option<&Id>,
        name: &str,
        kind: EnvKind,
        target: &SshTarget,
    ) -> Result<Environment> {
        let e = self
            .store
            .save_environment(actor, org_id, id, name, kind, target)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(e)
    }

    /// Bind an agent or project to an environment, or back to this Mac.
    pub fn assign_environment(
        &self,
        actor: &Actor,
        target: BindTarget,
        target_id: &Id,
        environment_id: Option<&Id>,
    ) -> Result<()> {
        if let Some(id) = environment_id {
            let e = self.store.environment(id)?;
            if !capabilities(e.kind).runs_agents {
                return Err(OrgError::invalid(
                    "This environment can't run agents yet: its image is prepared and probed only",
                ));
            }
        }
        self.store
            .bind_environment(actor, target, target_id, environment_id)?;
        self.poke();
        Ok(())
    }

    // ─── Observability ──────────────────────────────────────────────────

    /// The OTLP variables for a run (empty when off). The headers come from the named secret.
    pub(crate) async fn observability_env(
        &self,
        agent: &Agent,
        task: &Task,
    ) -> Result<Vec<(String, SecretValue)>> {
        let s = self.store.observability(&task.org_id)?;
        let mut env: Vec<(String, SecretValue)> =
            observability::run_env(&s, &task.org_id, &agent.id, &task.identifier)
                .into_iter()
                .filter_map(|(k, v)| SecretValue::new(v).ok().map(|v| (k, v)))
                .collect();
        if let (true, Some(name)) = (s.enabled, &s.headers_secret) {
            if let Some(secret) = self
                .store
                .secrets(&task.org_id)?
                .into_iter()
                .find(|x| x.name.eq_ignore_ascii_case(name))
            {
                env.push((
                    "OTEL_EXPORTER_OTLP_HEADERS".into(),
                    self.secret_value(&secret).await?,
                ));
            }
        }
        Ok(env)
    }

    /// Save observability settings.
    pub fn set_observability(
        &self,
        actor: &Actor,
        org_id: &Id,
        s: &ObservabilitySettings,
    ) -> Result<ObservabilitySettings> {
        let s = self.store.set_observability(actor, org_id, s)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(s)
    }

    /// Send one test event (OTLP/JSON) to the saved destination; returns the HTTP status.
    pub async fn test_observability(&self, org_id: &Id) -> Result<u16> {
        let s = self.store.observability(org_id)?;
        if !s.enabled {
            return Err(OrgError::conflict(
                "Turn observability on and save first",
                None,
            ));
        }
        let http = self
            .config
            .http
            .clone()
            .ok_or_else(|| OrgError::invalid("Sending isn't available here"))?;
        let marker = uuid::Uuid::new_v4().simple().to_string();
        let (path, body) = observability::test_event(org_id, &marker[..8]);
        let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        if let Some(name) = &s.headers_secret {
            if let Some(secret) = self
                .store
                .secrets(org_id)?
                .into_iter()
                .find(|x| x.name.eq_ignore_ascii_case(name))
            {
                let v = self.secret_value(&secret).await?;
                for pair in v.expose().split(',') {
                    if let Some((k, val)) = pair.split_once('=') {
                        headers.push((k.trim().to_string(), val.trim().to_string()));
                    }
                }
            }
        }
        let res = http
            .send(FlowRequest {
                method: "POST".into(),
                url: format!("{}{path}", s.endpoint),
                headers,
                body: Some(body.to_string()),
                timeout_ms: 10_000,
            })
            .await
            .map_err(|e| OrgError::conflict(format!("The collector didn't answer: {e}"), None))?;
        if !(200..300).contains(&res.status) {
            return Err(OrgError::conflict(
                format!("The collector answered {}", res.status),
                None,
            ));
        }
        Ok(res.status)
    }

    // ─── Prompt-injection guard ─────────────────────────────────────────

    /// Save guard settings.
    pub fn set_guard_settings(
        &self,
        actor: &Actor,
        org_id: &Id,
        s: &GuardSettings,
    ) -> Result<GuardSettings> {
        let s = self.store.set_guard_settings(actor, org_id, s)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(s)
    }

    /// Guard text from outside before an agent sees it. Records any detection.
    /// (Also used directly by tests and future sources.)
    pub async fn guard_incoming(
        &self,
        org_id: &str,
        source: &str,
        text: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> Result<injection::Guarded> {
        let s = self.store.guard_settings(org_id)?;
        let findings = injection::scan(text);
        if findings.is_empty() || s.mode == GuardMode::Off {
            return Ok(injection::guard(GuardMode::Off, source, text, Vec::new()));
        }
        if s.use_classifier {
            let ai = self.store.ai_settings(org_id)?;
            if let (true, Some(quick)) = (ai.decision_enabled, self.config.quick.clone()) {
                let (system, prompt) = injection::classifier_prompt(text);
                if let Ok(reply) = quick
                    .complete(ai.decision_model.as_deref(), &system, &prompt)
                    .await
                {
                    if injection::parse_classifier(&reply) == Some(false) {
                        self.store.record_guard_event(
                            org_id, source, &findings, "cleared", agent_id, task_id,
                        )?;
                        return Ok(injection::guard(GuardMode::Off, source, text, Vec::new()));
                    }
                }
            }
        }
        let g = injection::guard(s.mode, source, text, findings.clone());
        self.store.record_guard_event(
            org_id,
            source,
            &findings,
            if g.blocked { "blocked" } else { "warned" },
            agent_id,
            task_id,
        )?;
        Ok(g)
    }

    /// The pattern-only guard (no classifier), for places that can't wait on a model.
    pub(crate) fn guard_incoming_now(
        &self,
        org_id: &str,
        source: &str,
        text: &str,
        task_id: Option<&str>,
    ) -> Result<String> {
        let s = self.store.guard_settings(org_id)?;
        let findings = injection::scan(text);
        if findings.is_empty() || s.mode == GuardMode::Off {
            return Ok(text.to_string());
        }
        let g = injection::guard(s.mode, source, text, findings.clone());
        self.store.record_guard_event(
            org_id,
            source,
            &findings,
            if g.blocked { "blocked" } else { "warned" },
            None,
            task_id,
        )?;
        Ok(g.text)
    }

    /// Run the fixed samples through the detector: (label, matched, expected).
    pub fn test_guard(&self) -> Vec<(String, Vec<&'static str>, bool)> {
        injection::samples()
            .into_iter()
            .map(|(label, text, expect)| (label.to_string(), injection::scan(text), expect))
            .collect()
    }

    /// A company's recent detections.
    pub fn guard_events(&self, org_id: &Id) -> Result<Vec<GuardEvent>> {
        self.store.guard_events(org_id)
    }

    // ─── Vault references ───────────────────────────────────────────────

    /// A secret's value: from the Keychain, or read from its outside vault.
    pub(crate) async fn secret_value(&self, s: &Secret) -> Result<SecretValue> {
        match &s.external_ref {
            Some(r) => self.read_vault(r).await,
            None => self.read_secret_value(&s.id, s.latest_version).await,
        }
    }

    /// Read a vault reference with its CLI. Errors never contain output that could be the value.
    pub(crate) async fn read_vault(&self, reference: &str) -> Result<SecretValue> {
        let r = org_core::vault_refs::parse_ref(reference)?;
        let out = self
            .commands()
            .run(&r.program, &r.args, COMMAND_TIMEOUT)
            .await
            .map_err(|e| OrgError::conflict(format!("Couldn't read {}: {e}", r.reference), None))?;
        if !out.ok {
            let why = out
                .stderr
                .lines()
                .next()
                .unwrap_or("it failed")
                .chars()
                .take(200)
                .collect::<String>();
            return Err(OrgError::conflict(
                format!("{} couldn't read {}: {why}", r.program, r.reference),
                None,
            ));
        }
        let value = out.stdout.trim_end_matches(['\n', '\r']).to_string();
        SecretValue::new(value).map_err(|_| {
            OrgError::conflict(
                format!("{} returned nothing for {}", r.program, r.reference),
                None,
            )
        })
    }

    /// Import `NAME=reference` lines as company secrets (Board only). Values are never read here.
    pub fn import_vault_secrets(
        &self,
        actor: &Actor,
        org_id: &Id,
        text: &str,
    ) -> Result<Vec<Secret>> {
        let lines = org_core::vault_refs::parse_import(text)?;
        let mut out = Vec::new();
        for l in lines {
            out.push(self.store.create_external_secret(
                actor,
                &uuid::Uuid::new_v4().to_string(),
                org_id,
                &l.name,
                &l.reference.reference,
            )?);
        }
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(out)
    }

    /// Try reading a vault secret now; reports only success and length.
    pub async fn test_vault_secret(&self, secret_id: &Id) -> Result<VaultCheck> {
        let s = self.store.secret(secret_id)?;
        let reference = s.external_ref.ok_or_else(|| {
            OrgError::invalid("That secret is kept in the Keychain, not an outside vault")
        })?;
        Ok(match self.read_vault(&reference).await {
            Ok(v) => VaultCheck {
                ok: true,
                length: v.expose().chars().count(),
                error: None,
            },
            Err(e) => VaultCheck {
                ok: false,
                length: 0,
                error: Some(e.to_string()),
            },
        })
    }

    // ─── Workspace services ─────────────────────────────────────────────

    /// Start a service in the task's worktree (Board only). Watched until it ends.
    pub async fn start_service(
        &self,
        actor: &Actor,
        task_id: &Id,
        name: &str,
        command: &str,
    ) -> Result<WorkspaceService> {
        let runner = self
            .config
            .services
            .clone()
            .ok_or_else(|| OrgError::invalid("Workspace services aren't available here"))?;
        let task = self.store.task(task_id)?;
        let dir = task.worktree_path.clone().ok_or_else(|| {
            OrgError::conflict(
                "This task has no worktree yet: it gets one when an agent first works on it",
                None,
            )
        })?;
        let (name, command) = org_core::services::check_service(name, command)?;
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board starts workspace services",
            ));
        }
        let handle = runner
            .start(
                &format!("{} · {name}", task.identifier),
                "/bin/sh",
                &["-lc".into(), command.clone()],
                Path::new(&dir),
            )
            .await
            .map_err(|e| OrgError::conflict(e, None))?;
        let row = self
            .store
            .start_service_row(actor, task_id, &name, &command, &handle)?;
        if let (Some(me), Ok(rt)) = (self.me.upgrade(), tokio::runtime::Handle::try_current()) {
            let (id, handle) = (row.id.clone(), handle.clone());
            rt.spawn(async move { me.watch_service(&id, &handle).await });
        }
        self.emit(OrgEvent::Task(task_id.clone()));
        Ok(row)
    }

    async fn watch_service(&self, id: &str, handle: &str) {
        let Some(runner) = self.config.services.clone() else {
            return;
        };
        loop {
            if self
                .store
                .service(id)
                .map(|s| s.status != ServiceStatus::Running)
                .unwrap_or(true)
            {
                return;
            }
            if let Some(url) = runner.output(handle).iter().find_map(|l| find_url(l)) {
                let _ = self.store.set_service_url(id, &url);
            }
            if let Some(how) = runner.exited(handle) {
                let status = if how.contains("code 0") {
                    ServiceStatus::Exited
                } else {
                    ServiceStatus::Failed
                };
                if let Ok(s) = self.store.end_service(id, status, Some(&how)) {
                    self.emit(OrgEvent::Task(s.task_id));
                }
                return;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Stop a running service.
    pub async fn stop_service(&self, actor: &Actor, id: &Id) -> Result<WorkspaceService> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board stops workspace services",
            ));
        }
        let s = self.store.service(id)?;
        if let (Some(runner), Some(h)) = (self.config.services.clone(), s.handle.as_deref()) {
            runner.stop(h).await;
        }
        let s = self
            .store
            .end_service(id, ServiceStatus::Stopped, Some("Stopped by the Board"))?;
        self.emit(OrgEvent::Task(s.task_id.clone()));
        Ok(s)
    }

    /// A service's newest output lines (empty once its process is gone).
    pub fn service_logs(&self, id: &Id) -> Result<Vec<String>> {
        let s = self.store.service(id)?;
        Ok(match (self.config.services.clone(), s.handle.as_deref()) {
            (Some(r), Some(h)) => r.output(h),
            _ => Vec::new(),
        })
    }

    /// After a restart no service survives: mark what was running as exited.
    pub fn reconcile_services(&self) -> Result<usize> {
        let stale = self.store.running_services()?;
        for s in &stale {
            self.store
                .end_service(&s.id, ServiceStatus::Exited, Some("Kite closed"))?;
        }
        Ok(stale.len())
    }

    // ─── Runtime setup ──────────────────────────────────────────────────

    /// Each harness Kite knows: installed, version, verified, how to install and sign in. Blocking (runs `--version`).
    pub fn runtime_setup(&self) -> Vec<RuntimeStatus> {
        agent_providers::registry()
            .into_iter()
            .map(|p| {
                let (status, _) = p.detect();
                let hint = org_core::runtime_setup::hint(p.id());
                RuntimeStatus {
                    provider: p.id().into(),
                    name: p.name().into(),
                    installed: status.installed,
                    path: status.path,
                    verified: match (&status.version, &hint) {
                        (Some(v), Some(h)) => org_core::runtime_setup::at_least(v, &h.min_version),
                        _ => None,
                    },
                    version: status.version,
                    install: hint.as_ref().map(|h| h.install.clone()),
                    sign_in: hint.as_ref().map(|h| h.sign_in.clone()),
                    min_version: hint.as_ref().map(|h| h.min_version.clone()),
                    docs: hint.map(|h| h.docs),
                    adapter_verified: p.verified(),
                }
            })
            .collect()
    }
}
