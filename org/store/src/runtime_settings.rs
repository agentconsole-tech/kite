//! Per-company runtime settings, store v40 (+ v48 sandbox): agent observability
//! (`companies/agent-observability`) and the prompt-injection guard
//! (`companies/prompt-injection-prevention`), plus the guard's detections.
//! Rules are `org_core::observability` and `org_core::injection`. Settings
//! changes write a Ledger row; a detection is its own record (what matched,
//! from where, what was done; never the text itself).

use org_core::injection::GuardSettings;
use org_core::observability::{check, ObservabilitySettings};
use org_core::sandbox::SandboxSettings;
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::{sql, OrgStore};

/// One guard detection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardEvent {
    pub id: Id,
    pub source: String,
    pub findings: Vec<String>,
    /// `warned`, `blocked`, or `cleared` (the classifier said it was fine).
    pub action: String,
    pub agent_id: Option<Id>,
    pub task_id: Option<Id>,
    pub created_at: Timestamp,
}

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden("Only the Board changes these settings"))
    }
}

impl OrgStore {
    fn runtime_json(&self, org_id: &str, col: &str) -> Result<String> {
        self.read(|c| {
            load_org(c, org_id)?;
            c.query_row(
                &format!("SELECT {col} FROM company_runtime_settings WHERE org_id = ?1"),
                [org_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(sql::err)
            .map(|v| v.flatten().unwrap_or_else(|| "{}".into()))
        })
    }

    fn save_runtime_json(
        &self,
        actor: &Actor,
        org_id: &Id,
        col: &str,
        value: String,
        action: &str,
        details: serde_json::Value,
    ) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            tx.execute(
                &format!("INSERT INTO company_runtime_settings (org_id, {col}, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT (org_id) DO UPDATE SET {col} = excluded.{col}, updated_at = excluded.updated_at"),
                params![org_id, value, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, action, "org", org_id).details(details))
        })
    }

    /// A company's observability destination (off when never saved).
    pub fn observability(&self, org_id: &str) -> Result<ObservabilitySettings> {
        Ok(serde_json::from_str(&self.runtime_json(org_id, "observability")?).unwrap_or_default())
    }

    /// Save it (checked; a headers secret must exist in the company).
    pub fn set_observability(
        &self,
        actor: &Actor,
        org_id: &Id,
        s: &ObservabilitySettings,
    ) -> Result<ObservabilitySettings> {
        let s = check(s)?;
        if let Some(name) = &s.headers_secret {
            if !self
                .secrets(org_id)?
                .iter()
                .any(|x| x.name.eq_ignore_ascii_case(name))
            {
                return Err(OrgError::invalid(format!(
                    "There's no company secret called {name}"
                )));
            }
        }
        self.save_runtime_json(
            actor,
            org_id,
            "observability",
            json!(s).to_string(),
            "observability.configured",
            json!({ "enabled": s.enabled, "endpoint": s.endpoint, "prompts": s.include_prompts }),
        )?;
        Ok(s)
    }

    /// A company's guard settings (`warn` when never saved).
    pub fn guard_settings(&self, org_id: &str) -> Result<GuardSettings> {
        Ok(serde_json::from_str(&self.runtime_json(org_id, "guard")?).unwrap_or_default())
    }

    /// Save the guard settings.
    pub fn set_guard_settings(
        &self,
        actor: &Actor,
        org_id: &Id,
        s: &GuardSettings,
    ) -> Result<GuardSettings> {
        self.save_runtime_json(
            actor,
            org_id,
            "guard",
            json!(s).to_string(),
            "guard.configured",
            json!({ "mode": s.mode, "classifier": s.use_classifier }),
        )?;
        Ok(s.clone())
    }

    /// A company's sandbox setting (off when never saved).
    pub fn sandbox_settings(&self, org_id: &str) -> Result<SandboxSettings> {
        Ok(serde_json::from_str(&self.runtime_json(org_id, "sandbox")?).unwrap_or_default())
    }

    /// Turn the OS sandbox on or off for a company's runs (Board only).
    pub fn set_sandbox_settings(
        &self,
        actor: &Actor,
        org_id: &Id,
        s: &SandboxSettings,
    ) -> Result<SandboxSettings> {
        self.save_runtime_json(
            actor,
            org_id,
            "sandbox",
            json!(s).to_string(),
            "sandbox.configured",
            json!({ "enabled": s.enabled }),
        )?;
        Ok(s.clone())
    }

    /// A company's automation switch (off when never saved).
    pub fn automation_settings(&self, org_id: &str) -> Result<org_core::automation::AutomationSettings> {
        Ok(serde_json::from_str(&self.runtime_json(org_id, "automation")?).unwrap_or_default())
    }

    /// Save the automation switch (Board only). Turning it on doesn't accept
    /// anything by itself: the orchestrator picks up review work on its next pass.
    pub fn set_automation_settings(
        &self,
        actor: &Actor,
        org_id: &Id,
        s: &org_core::automation::AutomationSettings,
    ) -> Result<org_core::automation::AutomationSettings> {
        self.save_runtime_json(
            actor,
            org_id,
            "automation",
            json!(s).to_string(),
            "automation.configured",
            org_core::automation::ledger_details(s),
        )?;
        Ok(*s)
    }

    /// A company's morning brief settings (on at 8 when never saved).
    pub fn brief_settings(&self, org_id: &str) -> Result<org_core::plans::BriefSettings> {
        Ok(serde_json::from_str(&self.runtime_json(org_id, "brief")?).unwrap_or_default())
    }

    /// Save the morning brief settings (Board only; the hour must be 0–23).
    pub fn set_brief_settings(
        &self,
        actor: &Actor,
        org_id: &Id,
        s: &org_core::plans::BriefSettings,
    ) -> Result<org_core::plans::BriefSettings> {
        s.validate()?;
        self.save_runtime_json(
            actor,
            org_id,
            "brief",
            json!(s).to_string(),
            "brief.configured",
            json!({ "enabled": s.enabled, "hour": s.hour }),
        )?;
        Ok(*s)
    }

    /// Record a detection.
    pub fn record_guard_event(
        &self,
        org_id: &str,
        source: &str,
        findings: &[&str],
        action: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> Result<()> {
        let now = sql::ts(self.now());
        self.read(|c| {
            c.execute(
                "INSERT INTO guard_events (id, org_id, source, findings, action, agent_id, task_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![sql::new_id(), org_id, source, json!(findings).to_string(), action, agent_id, task_id, now],
            )
            .map(|_| ())
            .map_err(sql::err)
        })
    }

    /// A company's newest 100 detections.
    pub fn guard_events(&self, org_id: &str) -> Result<Vec<GuardEvent>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT * FROM guard_events WHERE org_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT 100").map_err(sql::err)?;
            let rows = stmt
                .query_map([org_id], |r| {
                    let f: String = r.get("findings")?;
                    Ok(GuardEvent { id: r.get("id")?, source: r.get("source")?, findings: serde_json::from_str(&f).unwrap_or_default(), action: r.get("action")?, agent_id: r.get("agent_id")?, task_id: r.get("task_id")?, created_at: sql::get_ts(r, "created_at")? })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
