//! Connected apps, the parts with effects (`server/src/services/composio-app-setup.ts`,
//! `server/src/services/tool-gateway.ts`; features `connection-setup/*`, `app-permissions/*`).
//! Rules are `org_core::connectors`; records are `org_store::connectors`.
//!
//! Sign-in to each app happens at Composio, through a link the Board opens, so Kite never
//! holds an app's tokens: only the Composio key, in the Keychain. Agents get `app_search` and
//! `app_run`; the key never reaches them, and every action is judged per agent and per action.
//!
//! This sends data to Composio, by the Board's choice. Decision D10's exception for connectors
//! the founder grants covers it, and nothing is sent until a connection is made and granted.

use org_core::connectors::{
    app_accounts, app_link, clean_action, clean_toolkit, decide_action, mcp_payload, run_request,
    trim_search, ActionDecision, COMPOSIO_MANAGE_TOOL, COMPOSIO_RUN_TOOL, COMPOSIO_SEARCH_TOOL,
    COMPOSIO_SECRET_NAME,
};
use org_core::secrets::SecretValue;
use org_core::{Actor, Agent, Id, OrgError, Result};
use org_store::connectors::AppConnection;
use serde::Serialize;
use serde_json::{json, Value};

use crate::ports::AppGateway;
use crate::tools::RunContext;
use crate::{Engine, OrgEvent};

/// What asking for an app's sign-in found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "status", content = "url")]
pub enum AppSetup {
    /// It already has a working account.
    Connected,
    /// Open this to sign in. Not stored or logged: it can be sensitive.
    SignIn(String),
}

fn keyless(e: String) -> OrgError {
    OrgError::conflict(e, None)
}

impl Engine {
    fn apps(&self) -> Result<&std::sync::Arc<dyn AppGateway>> {
        self.config
            .apps
            .as_ref()
            .ok_or_else(|| OrgError::invalid("Connected apps aren't available here"))
    }

    /// Check a key against Composio, and only then keep it. A bad key leaves nothing behind.
    pub async fn connect_composio(
        &self,
        actor: &Actor,
        org_id: &Id,
        key: SecretValue,
    ) -> Result<AppConnection> {
        let tools = self.apps()?.list_tools(&key).await.map_err(keyless)?;
        if !tools.iter().any(|t| t == COMPOSIO_RUN_TOOL) {
            return Err(OrgError::conflict("That key works, but this isn't a Composio connection Kite can use: its tools are missing.", None));
        }
        let existing = self
            .store
            .secrets(org_id)?
            .into_iter()
            .find(|s| s.name == COMPOSIO_SECRET_NAME);
        let secret = match existing {
            Some(s) => self.rotate_secret(actor, &s.id, key)?,
            None => self.create_secret(
                actor,
                org_id,
                COMPOSIO_SECRET_NAME,
                Some("Composio key for connected apps"),
                key,
            )?,
        };
        let c = self.store.save_app_connection(actor, org_id, &secret.id)?;
        self.apply_template_policies(actor, org_id)?;

        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(c)
    }

    /// Remove the connection and its key from Kite. Accounts stay in Composio.
    pub fn disconnect_composio(&self, actor: &Actor, connection_id: &Id) -> Result<()> {
        let c = self.store.remove_app_connection(actor, connection_id)?;
        self.delete_secret(actor, &c)
    }

    /// Call one Composio tool with the connection's key; records the connection's health.
    pub(crate) async fn composio_call(
        &self,
        conn: &AppConnection,
        tool: &str,
        args: Value,
    ) -> Result<Value> {
        let secret = self.store.secret(&conn.secret_id)?;
        let key = self
            .read_secret_value(&secret.id, secret.latest_version)
            .await?;
        match self.apps()?.call_tool(&key, tool, args).await {
            Ok(result) => {
                if conn.status != org_core::connectors::ConnectionStatus::Active {
                    self.store.set_connection_health(&conn.id, None)?;
                }
                mcp_payload(&result).map_err(keyless)
            }
            Err(e) => {
                self.store.set_connection_health(&conn.id, Some(&e))?;
                self.emit(OrgEvent::Org(conn.org_id.clone()));
                Err(keyless(e))
            }
        }
    }

    /// The org's Composio connection, or a conflict saying to connect it first.
    pub(crate) fn connection_of(&self, org_id: &str) -> Result<AppConnection> {
        self.store
            .app_connection(org_id)?
            .ok_or_else(|| OrgError::conflict("This company hasn't connected Composio yet", None))
    }

    /// Check an app's accounts. A failure keeps what was last seen, marked as out of date.
    pub async fn check_app(&self, org_id: &Id, toolkit: &str) -> Result<()> {
        let toolkit = clean_toolkit(toolkit)?;
        let conn = self.connection_of(org_id)?;
        let args = json!({ "toolkits": [{ "name": toolkit, "action": "list" }] });
        match self.composio_call(&conn, COMPOSIO_MANAGE_TOOL, args).await {
            Ok(body) => {
                self.store
                    .record_app_check(&conn.id, &toolkit, &app_accounts(&body, &toolkit))?
            }
            Err(e) => {
                self.store.record_app_check_failed(&conn.id, &toolkit)?;
                self.emit(OrgEvent::Org(org_id.clone()));
                return Err(e);
            }
        }
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(())
    }

    /// Start connecting an app: nothing if it has a working account, else a sign-in link.
    pub async fn set_up_app(&self, org_id: &Id, toolkit: &str) -> Result<AppSetup> {
        let toolkit = clean_toolkit(toolkit)?;
        self.check_app(org_id, &toolkit).await?;
        let conn = self.connection_of(org_id)?;
        let view = self.store.connectors_view(org_id)?;
        if view.apps.iter().any(|a| a.toolkit == toolkit && a.active) {
            return Ok(AppSetup::Connected);
        }
        let body = self
            .composio_call(
                &conn,
                COMPOSIO_MANAGE_TOOL,
                json!({ "toolkits": [{ "name": toolkit, "action": "add" }] }),
            )
            .await?;
        app_link(&body, &toolkit)
            .map(AppSetup::SignIn)
            .ok_or_else(|| {
                OrgError::conflict(
                    "Composio didn't return a sign-in link. Check the app in Composio.",
                    None,
                )
            })
    }

    /// Run one action as the Board, to see that it works. Its result comes back and is
    /// not kept. This is a real action: whatever it does, it does.
    pub async fn test_app_action(
        &self,
        actor: &Actor,
        org_id: &Id,
        action: &str,
        arguments: Value,
    ) -> Result<Value> {
        let action = clean_action(action)?;
        if action.starts_with("COMPOSIO_") {
            return Err(OrgError::invalid(
                "Test an app's action, like GMAIL_LIST_EMAILS",
            ));
        }
        let conn = self.connection_of(org_id)?;
        let out = self
            .composio_call(
                &conn,
                COMPOSIO_RUN_TOOL,
                run_request(&action, &arguments, None),
            )
            .await;
        self.store.record_app_action(
            &conn.id,
            actor,
            None,
            &action,
            if out.is_ok() { "tested" } else { "test failed" },
        )?;
        self.emit(OrgEvent::Org(org_id.clone()));
        out
    }

    /// `app_search`: find actions for a use case, among the apps this agent has.
    pub(crate) async fn tool_app_search(&self, ctx: &RunContext, params: &Value) -> Result<Value> {
        let use_case = params
            .get("useCase")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| OrgError::invalid("`useCase` is required"))?;
        let granted = self.store.agent_app_grants(&ctx.agent_id)?;
        if granted.is_empty() {
            return Err(OrgError::forbidden(
                "You have no connected apps. Ask the Board for access if you need one.",
            ));
        }
        let conn = self.connection_of(&ctx.org_id)?;
        let body = self.composio_call(&conn, COMPOSIO_SEARCH_TOOL, json!({ "queries": [{ "use_case": use_case }], "session": { "generate_id": true } })).await?;
        Ok(trim_search(&body, &granted))
    }

    /// `app_run`: run one named action, once it passes the agent's grants and the
    /// Board's policy. Refusals and outcomes are in the Ledger; arguments and results aren't.
    pub(crate) async fn tool_app_run(
        &self,
        ctx: &RunContext,
        agent: &Agent,
        params: &Value,
    ) -> Result<Value> {
        let action = clean_action(params.get("action").and_then(Value::as_str).unwrap_or(""))?;
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return Err(OrgError::invalid("`arguments` must be an object"));
        }
        let conn = self.connection_of(&ctx.org_id)?;
        let me = Actor::Agent(agent.id.clone());
        let granted = self.store.agent_app_grants(&agent.id)?;
        let policy = self.store.action_policy(&conn.id, &action)?;
        let always = self
            .store
            .gate_rules(&agent.id)?
            .iter()
            .any(|r| r.tool == action);
        match decide_action(agent.autonomy, &action, &granted, policy, always) {
            ActionDecision::Allow => {}
            ActionDecision::Deny { reason } => {
                self.store.record_app_action(
                    &conn.id,
                    &me,
                    Some(&ctx.run_id),
                    &action,
                    "refused",
                )?;
                return Err(OrgError::forbidden(reason));
            }
            // The Board already approved exactly this action while the task was parked on it.
            ActionDecision::Ask { .. }
                if ctx.task_id.as_deref().map_or(Ok(false), |t| {
                    self.store.take_approved_call(t, &agent.id, &action, &arguments)
                })? => {}
            ActionDecision::Ask { reason } => {
                if let Err(why) = self
                    .wait_for_board(ctx, agent, &action, &arguments, &action, &reason)
                    .await?
                {
                    self.store.record_app_action(
                        &conn.id,
                        &me,
                        Some(&ctx.run_id),
                        &action,
                        "declined",
                    )?;
                    return Err(OrgError::forbidden(why));
                }
            }
        }
        let session = params.get("sessionId").and_then(Value::as_str);
        let out = self
            .composio_call(
                &conn,
                COMPOSIO_RUN_TOOL,
                run_request(&action, &arguments, session),
            )
            .await;
        self.store.record_app_action(
            &conn.id,
            &me,
            Some(&ctx.run_id),
            &action,
            if out.is_ok() { "succeeded" } else { "failed" },
        )?;
        self.emit(OrgEvent::Org(ctx.org_id.clone()));
        // What an app returns is outside text: the prompt-injection guard reads it first.
        let value = out?;
        let g = self
            .guard_incoming(
                &ctx.org_id,
                &action,
                &value.to_string(),
                Some(&ctx.agent_id),
                ctx.task_id.as_deref(),
            )
            .await?;
        Ok(match (g.blocked, g.findings.is_empty()) {
            (true, _) => serde_json::json!({ "withheld": g.text }),
            (false, false) => {
                serde_json::json!({ "warning": g.text.lines().next().unwrap_or(""), "result": value })
            }
            _ => value,
        })
    }

    /// A line for a run's prompt about the apps its agent has.
    pub(crate) fn apps_context(&self, agent_id: &str) -> Result<Option<String>> {
        let granted = self.store.agent_app_grants(agent_id)?;
        Ok((!granted.is_empty()).then(|| format!("- Connected apps you can use: {}. Find actions with app_search, run one with app_run. The Board may need to approve it, so say what you're doing.", granted.join(", "))))
    }
}
