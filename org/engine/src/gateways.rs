//! Tool gateways, the parts with effects (`gateways-profiles/*`).
//! Records are `org_store::gateways`, rules `org_core::gateways`. A gateway
//! client holds a token of kind `gateway` (`org_core::cli::TokenKind`); in
//! `board_call` such a token can only list its gateway's tools and call one,
//! and a call runs the named action through the company's Composio connection
//! like an agent's `app_run`. Every listing and call is in the gateway's
//! activity log, and each call also lands in the connection's action history.

use std::time::Instant;

use org_core::connectors::{run_request, COMPOSIO_RUN_TOOL};
use org_core::gateways::{action_for, app_of, gateway_allows, tool_name, ActivityKind};
use org_core::{Actor, Id, OrgError, Result};
use org_store::cli::CliToken;
use org_store::gateways::{Gateway, GatewayActivity, ToolProfile};
use serde_json::{json, Value};

use crate::board_api::hash_token;
use crate::{Engine, OrgEvent};

impl Engine {
    /// Create or replace a profile.
    pub fn save_tool_profile(
        &self,
        actor: &Actor,
        org_id: &Id,
        id: Option<&Id>,
        name: &str,
        actions: &[String],
    ) -> Result<ToolProfile> {
        let p = self
            .store
            .save_tool_profile(actor, org_id, id, name, actions)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(p)
    }

    /// Create a gateway on a profile.
    pub fn create_gateway(
        &self,
        actor: &Actor,
        org_id: &Id,
        name: &str,
        profile_id: &Id,
    ) -> Result<Gateway> {
        let g = self.store.create_gateway(actor, org_id, name, profile_id)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(g)
    }

    /// Make a client token for a gateway; returns it once with its record.
    pub fn gateway_client(
        &self,
        actor: &Actor,
        gateway_id: &Id,
        name: &str,
    ) -> Result<(String, CliToken)> {
        let mut bytes = [0u8; 32];
        bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        let token = org_core::cli::token_from(&bytes);
        let row = self
            .store
            .create_gateway_token(actor, gateway_id, name, &hash_token(&token))?;
        Ok((token, row))
    }

    /// A gateway's client tokens.
    pub fn gateway_clients(&self, gateway_id: &Id) -> Result<Vec<CliToken>> {
        Ok(self
            .store
            .cli_tokens()?
            .into_iter()
            .filter(|t| t.gateway_id.as_deref() == Some(gateway_id.as_str()))
            .collect())
    }

    /// A gateway's recent activity.
    pub fn gateway_activity(&self, gateway_id: &Id) -> Result<Vec<GatewayActivity>> {
        self.store.gateway_activity(gateway_id)
    }

    fn live_gateway(&self, who: &CliToken) -> Result<Gateway> {
        let id = who
            .gateway_id
            .as_deref()
            .ok_or_else(|| OrgError::forbidden("This token isn't for a gateway"))?;
        let g = self.store.gateway(id)?;
        if !g.enabled {
            return Err(OrgError::forbidden(format!(
                "The gateway {} is turned off",
                g.name
            )));
        }
        Ok(g)
    }

    /// A gateway client's call: `gateway.tools` or `gateway.call {tool, arguments}`.
    pub(crate) async fn gateway_method(
        &self,
        who: &CliToken,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let started = Instant::now();
        let ms = |s: Instant| s.elapsed().as_millis() as i64;
        match method {
            "gateway.tools" => {
                let g = self.live_gateway(who)?;
                let tools: Vec<Value> = g.actions.iter().map(|a| json!({ "name": tool_name(a), "description": format!("{} ({}, through Kite's {} gateway)", a, app_of(a), g.name), "inputSchema": { "type": "object", "additionalProperties": true } })).collect();
                self.store.record_gateway_activity(
                    &g.id,
                    Some(&who.id),
                    ActivityKind::Discover,
                    None,
                    None,
                    ms(started),
                )?;
                Ok(json!(tools))
            }
            "gateway.call" => {
                let g = self.live_gateway(who)?;
                let tool = params.get("tool").and_then(Value::as_str).unwrap_or("");
                let conn = self.connection_of(&g.org_id)?;
                let action = match action_for(tool, &g.actions).and_then(|a| {
                    gateway_allows(&a, self.store.action_policy(&conn.id, &a)?).map(|_| a)
                }) {
                    Ok(a) => a,
                    Err(e) => {
                        self.store.record_gateway_activity(
                            &g.id,
                            Some(&who.id),
                            ActivityKind::Call,
                            Some(tool),
                            Some(&e.to_string()),
                            ms(started),
                        )?;
                        return Err(e);
                    }
                };
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let out = self
                    .composio_call(&conn, COMPOSIO_RUN_TOOL, run_request(&action, &args, None))
                    .await;
                let err = out.as_ref().err().map(|e| e.to_string());
                self.store.record_gateway_activity(
                    &g.id,
                    Some(&who.id),
                    ActivityKind::Call,
                    Some(&action),
                    err.as_deref(),
                    ms(started),
                )?;
                self.store.record_app_action(
                    &conn.id,
                    &Actor::System,
                    None,
                    &action,
                    if out.is_ok() {
                        "ran via gateway"
                    } else {
                        "failed via gateway"
                    },
                )?;
                self.emit(OrgEvent::Org(g.org_id.clone()));
                out
            }
            _ => Err(OrgError::forbidden(
                "A gateway token can only list and call its gateway's tools",
            )),
        }
    }
}
