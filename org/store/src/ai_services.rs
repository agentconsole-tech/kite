//! Quick AI services' records, store v34 (`companies/decision-models`,
//! `companies/fast-responses`): a company's settings, and the history of
//! every call (decision or acknowledgement) with its outcome, model and time.
//! Rules are `org_core::ai_services`.
//!
//! Changing settings writes a Ledger row. A history row doesn't: it *is* the
//! record of the call, like a run's own row.

use org_core::ai_services::AiSettings;
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::{sql, OrgStore};

/// Which service made a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Service {
    Decision,
    Fast,
}

impl Service {
    fn as_str(self) -> &'static str {
        match self {
            Service::Decision => "decision",
            Service::Fast => "fast",
        }
    }
}

/// How a call ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CallStatus {
    Ok,
    Failed,
    /// Not made (off, no model, or too late to be useful).
    Skipped,
}

/// One call in the history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invocation {
    pub id: Id,
    pub org_id: Id,
    pub service: Service,
    /// The decision feature, or `conversation` / `settings.test` for fast responses.
    pub feature: String,
    pub model: Option<String>,
    pub status: CallStatus,
    /// What it decided or posted.
    pub outcome: Option<String>,
    pub error: Option<String>,
    pub task_id: Option<Id>,
    pub duration_ms: i64,
    pub created_at: Timestamp,
}

/// What recording a call takes.
pub struct NewInvocation<'a> {
    pub org_id: &'a str,
    pub service: Service,
    pub feature: &'a str,
    pub model: Option<&'a str>,
    pub status: CallStatus,
    pub outcome: Option<&'a str>,
    pub error: Option<&'a str>,
    pub task_id: Option<&'a str>,
    pub duration_ms: i64,
}

fn row_to_invocation(r: &Row<'_>) -> rusqlite::Result<Invocation> {
    let service: String = r.get("service")?;
    let status: String = r.get("status")?;
    Ok(Invocation {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        service: if service == "fast" {
            Service::Fast
        } else {
            Service::Decision
        },
        feature: r.get("feature")?,
        model: r.get("model")?,
        status: match status.as_str() {
            "ok" => CallStatus::Ok,
            "skipped" => CallStatus::Skipped,
            _ => CallStatus::Failed,
        },
        outcome: r.get("outcome")?,
        error: r.get("error")?,
        task_id: r.get("task_id")?,
        duration_ms: r.get("duration_ms")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn clean_model(m: Option<String>) -> Option<String> {
    m.map(|m| m.trim().to_string()).filter(|m| !m.is_empty())
}

impl OrgStore {
    /// A company's settings (all off when never saved).
    pub fn ai_settings(&self, org_id: &str) -> Result<AiSettings> {
        self.read(|c| {
            load_org(c, org_id)?;
            c.query_row(
                "SELECT * FROM company_ai_settings WHERE org_id = ?1",
                [org_id],
                |r| {
                    Ok(AiSettings {
                        decision_enabled: sql::get_bool(r, "decision_enabled")?,
                        decision_model: r.get("decision_model")?,
                        decision_background: sql::get_bool(r, "decision_background")?,
                        fast_enabled: sql::get_bool(r, "fast_enabled")?,
                        fast_model: r.get("fast_model")?,
                    })
                },
            )
            .optional()
            .map_err(sql::err)
            .map(Option::unwrap_or_default)
        })
    }

    /// Save a company's settings (Board only), with a Ledger row naming what's on.
    pub fn set_ai_settings(
        &self,
        actor: &Actor,
        org_id: &Id,
        settings: AiSettings,
    ) -> Result<AiSettings> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board changes AI services"));
        }
        let s = AiSettings {
            decision_model: clean_model(settings.decision_model),
            fast_model: clean_model(settings.fast_model),
            ..settings
        };
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            tx.execute(
                "INSERT INTO company_ai_settings (org_id, decision_enabled, decision_model, decision_background, fast_enabled, fast_model, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (org_id) DO UPDATE SET decision_enabled = excluded.decision_enabled, decision_model = excluded.decision_model, decision_background = excluded.decision_background,
                 fast_enabled = excluded.fast_enabled, fast_model = excluded.fast_model, updated_at = excluded.updated_at",
                params![org_id, s.decision_enabled, s.decision_model, s.decision_background, s.fast_enabled, s.fast_model, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "ai_services.configured", "org", org_id).details(json!({ "decision": s.decision_enabled, "decisionModel": s.decision_model, "background": s.decision_background, "fast": s.fast_enabled, "fastModel": s.fast_model })))?;
            Ok(s.clone())
        })
    }

    /// Record one call.
    pub fn record_invocation(&self, new: NewInvocation<'_>) -> Result<Invocation> {
        let now = self.now();
        let id = sql::new_id();
        let status = match new.status {
            CallStatus::Ok => "ok",
            CallStatus::Failed => "failed",
            CallStatus::Skipped => "skipped",
        };
        self.read(|c| {
            c.execute(
                "INSERT INTO ai_invocations (id, org_id, service, feature, model, status, outcome, error, task_id, duration_ms, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![id, new.org_id, new.service.as_str(), new.feature, new.model, status, new.outcome, new.error, new.task_id, new.duration_ms, sql::ts(now)],
            )
            .map_err(sql::err)?;
            c.query_row("SELECT * FROM ai_invocations WHERE id = ?1", [&id], row_to_invocation).map_err(sql::err)
        })
    }

    /// A service's newest 50 calls in a company.
    pub fn invocations(&self, org_id: &str, service: Service) -> Result<Vec<Invocation>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT * FROM ai_invocations WHERE org_id = ?1 AND service = ?2 ORDER BY created_at DESC, rowid DESC LIMIT 50").map_err(sql::err)?;
            let rows = stmt.query_map(params![org_id, service.as_str()], row_to_invocation).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }
}
