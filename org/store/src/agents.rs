//! Agents (`agents`, `agent_config_revisions`; features
//! `agents/hire`, `agents/instructions`, `agents/organization`,
//! `agents/lifecycle`, `agents/built-in`; `doc/AGENT-LIFECYCLE.md`).
//!
//! - **Hire.** The Board's hires start `paused` (Kite D3). A hire requested
//!   by an agent, or any hire in an org that requires approval, starts
//!   `pending_approval` with a `hire_agent` approval in the same
//!   transaction; approving it moves the agent to `paused`, rejecting it
//!   terminates it (see `approvals`).
//! - **Config changes** write a revision with before/after snapshots and
//!   the changed keys; any revision can be restored. Agents may edit only
//!   their own instructions and capabilities; autonomy, reporting line and
//!   runtime are Board-only, so an agent can't widen its own permissions.
//! - **Status** goes through `org_core::agent_rules`. Pausing a running
//!   agent returns [`PauseEffect::CancelRunThenPause`](org_core::agent_rules::PauseEffect::CancelRunThenPause) so the engine stops
//!   the process; the row is already `paused`, so nothing new starts.

use org_core::agent_rules::{self, PauseEffect};
use org_core::org_tree::{self, OrgNode, TreeNode};
use org_core::{
    Actor, Agent, AgentRole, AgentStatus, ApprovalType, Id, OrgError, Result, Timestamp,
};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::approvals::insert_approval;
use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::OrgStore;

/// What hiring an agent takes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewAgent {
    pub org_id: Id,
    pub name: String,
    pub role: AgentRole,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub reports_to: Option<Id>,
    #[serde(default)]
    pub capabilities: Option<String>,
    pub provider: String,
    #[serde(default)]
    pub account_id: Option<Id>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub autonomy: Option<u8>,
    #[serde(default)]
    pub built_in: bool,
}

/// `Some(None)` clears a nullable field; `None` leaves it alone.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentPatch {
    pub name: Option<String>,
    pub role: Option<AgentRole>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub title: Option<Option<String>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub icon: Option<Option<String>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub reports_to: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub capabilities: Option<Option<String>>,
    pub provider: Option<String>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub account_id: Option<Option<Id>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub model: Option<Option<String>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub effort: Option<Option<String>>,
    pub instructions: Option<String>,
    pub autonomy: Option<u8>,
}

/// One saved configuration change.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRevision {
    pub id: Id,
    pub agent_id: Id,
    pub actor: Actor,
    /// `patch` or `rollback`.
    pub source: String,
    pub rolled_back_from: Option<Id>,
    pub changed_keys: Vec<String>,
    pub before: Value,
    pub after: Value,
    pub created_at: Timestamp,
}

/// Result of a hire: the agent, and the approval it waits on, if any.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hired {
    pub agent: Agent,
    pub approval_id: Option<Id>,
}

/// Autonomy for new agents: may work in its worktree, asks before anything outside it.
pub const DEFAULT_AUTONOMY: u8 = 1;

pub(crate) fn row_to_agent(r: &Row<'_>) -> rusqlite::Result<Agent> {
    Ok(Agent {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        name: r.get("name")?,
        role: sql::get_enum(r, "role", AgentRole::parse)?,
        title: r.get("title")?,
        icon: r.get("icon")?,
        status: sql::get_enum(r, "status", AgentStatus::parse)?,
        reports_to: r.get("reports_to")?,
        capabilities: r.get("capabilities")?,
        provider: r.get("provider")?,
        account_id: r.get("account_id")?,
        model: r.get("model")?,
        effort: r.get("effort")?,
        instructions: r.get("instructions")?,
        autonomy: r.get::<_, i64>("autonomy")? as u8,
        built_in: sql::get_bool(r, "built_in")?,
        pause_reason: r.get("pause_reason")?,
        paused_at: sql::get_ts_opt(r, "paused_at")?,
        error_reason: r.get("error_reason")?,
        last_run_at: sql::get_ts_opt(r, "last_run_at")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

pub(crate) fn load_agent(conn: &Connection, id: &str) -> Result<Agent> {
    conn.query_row("SELECT * FROM agents WHERE id = ?1", [id], row_to_agent)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Agent"))
}

fn org_nodes(conn: &Connection, org_id: &str) -> Result<Vec<OrgNode>> {
    let mut stmt = conn
        .prepare("SELECT id, org_id, name, reports_to, status FROM agents WHERE org_id = ?1")
        .map_err(sql::err)?;
    let rows = stmt
        .query_map([org_id], |r| {
            Ok(OrgNode {
                id: r.get("id")?,
                org_id: r.get("org_id")?,
                name: r.get("name")?,
                reports_to: r.get("reports_to")?,
                status: sql::get_enum(r, "status", AgentStatus::parse)?,
            })
        })
        .map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

/// The fields a revision snapshots (configuration, not runtime state).
fn config_of(a: &Agent) -> Value {
    json!({
        "name": a.name,
        "role": a.role,
        "title": a.title,
        "icon": a.icon,
        "reportsTo": a.reports_to,
        "capabilities": a.capabilities,
        "provider": a.provider,
        "accountId": a.account_id,
        "model": a.model,
        "effort": a.effort,
        "instructions": a.instructions,
        "autonomy": a.autonomy,
    })
}

fn changed_keys(before: &Value, after: &Value) -> Vec<String> {
    let (Some(b), Some(a)) = (before.as_object(), after.as_object()) else {
        return Vec::new();
    };
    a.iter()
        .filter(|(k, v)| b.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect()
}

/// Agents may touch only their own instructions and capabilities.
fn check_patch_permission(actor: &Actor, agent_id: &str, patch: &AgentPatch) -> Result<()> {
    match actor {
        Actor::Board(_) => Ok(()),
        Actor::Agent(me) if me == agent_id => {
            let only_self_fields = patch.name.is_none()
                && patch.role.is_none()
                && patch.title.is_none()
                && patch.icon.is_none()
                && patch.reports_to.is_none()
                && patch.provider.is_none()
                && patch.account_id.is_none()
                && patch.model.is_none()
                && patch.effort.is_none()
                && patch.autonomy.is_none();
            if only_self_fields {
                Ok(())
            } else {
                Err(OrgError::forbidden("An agent can only edit its own instructions and capabilities; ask the Board for other changes"))
            }
        }
        Actor::Agent(_) => Err(OrgError::forbidden(
            "Only the Board can change another agent's configuration",
        )),
        Actor::System => Err(OrgError::forbidden(
            "The system doesn't change agent configuration",
        )),
    }
}

fn apply_patch(mut a: Agent, p: AgentPatch) -> Result<Agent> {
    if let Some(n) = p.name {
        let n = n.trim().to_string();
        if n.is_empty() {
            return Err(OrgError::invalid("An agent needs a name"));
        }
        a.name = n;
    }
    if let Some(v) = p.role {
        a.role = v;
    }
    if let Some(v) = p.title {
        a.title = v;
    }
    if let Some(v) = p.icon {
        a.icon = v;
    }
    if let Some(v) = p.reports_to {
        a.reports_to = v;
    }
    if let Some(v) = p.capabilities {
        a.capabilities = v;
    }
    if let Some(v) = p.provider {
        a.provider = v;
    }
    if let Some(v) = p.account_id {
        a.account_id = v;
    }
    if let Some(v) = p.model {
        a.model = v;
    }
    if let Some(v) = p.effort {
        a.effort = v;
    }
    if let Some(v) = p.instructions {
        a.instructions = v;
    }
    if let Some(v) = p.autonomy {
        if v > 3 {
            return Err(OrgError::invalid("Autonomy is a level from 0 to 3"));
        }
        a.autonomy = v;
    }
    Ok(a)
}

/// Patch built from a revision snapshot (used by rollback).
fn patch_from_config(c: &Value) -> Result<AgentPatch> {
    let s = |k: &str| c.get(k).and_then(Value::as_str).map(str::to_string);
    let role = c
        .get("role")
        .and_then(Value::as_str)
        .and_then(AgentRole::parse);
    Ok(AgentPatch {
        name: s("name"),
        role,
        title: Some(s("title")),
        icon: Some(s("icon")),
        reports_to: Some(s("reportsTo")),
        capabilities: Some(s("capabilities")),
        provider: s("provider"),
        account_id: Some(s("accountId")),
        model: Some(s("model")),
        effort: Some(s("effort")),
        instructions: s("instructions"),
        autonomy: c.get("autonomy").and_then(Value::as_u64).map(|v| v as u8),
    })
}

fn write_status(
    tx: &Transaction<'_>,
    id: &str,
    status: AgentStatus,
    pause_reason: Option<&str>,
    now: Timestamp,
) -> Result<()> {
    let paused = status == AgentStatus::Paused;
    tx.execute(
        "UPDATE agents SET status = ?2,
             pause_reason = CASE WHEN ?3 THEN ?4 ELSE NULL END,
             paused_at = CASE WHEN ?3 THEN COALESCE(paused_at, ?5) ELSE NULL END,
             error_reason = CASE WHEN ?2 = 'error' THEN error_reason ELSE NULL END,
             updated_at = ?5
         WHERE id = ?1",
        params![id, status.as_str(), paused, pause_reason, sql::ts(now)],
    )
    .map_err(sql::err)?;
    Ok(())
}

/// Pause inside an existing transaction (budget hard stops reuse this).
pub(crate) fn pause_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    id: &str,
    reason: &str,
) -> Result<PauseEffect> {
    let agent = load_agent(tx, id)?;
    let effect = agent_rules::pause(agent.status)?;
    if effect != PauseEffect::AlreadyPaused {
        write_status(tx, id, AgentStatus::Paused, Some(reason), now)?;
        ledger::record(
            tx,
            now,
            Entry::new(&agent.org_id, actor, "agent.paused", "agent", id)
                .agent(id)
                .details(json!({ "reason": reason, "from": agent.status })),
        )?;
    }
    Ok(effect)
}

/// One line of an agent's "Finish setup" checklist (agent header action).
/// Advisory: it never blocks Resume (plan/v2 01-product §1.7).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupItem {
    pub key: &'static str,
    pub label: &'static str,
    pub done: bool,
}

pub(crate) fn agents_in(c: &Connection, org_id: &str) -> Result<Vec<Agent>> {
    let mut stmt = c.prepare("SELECT * FROM agents WHERE org_id = ?1 ORDER BY status = 'terminated', name COLLATE NOCASE").map_err(sql::err)?;
    let rows = stmt.query_map([org_id], row_to_agent).map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

impl OrgStore {
    /// What's still missing before this agent is fully set up.
    pub fn agent_setup(&self, agent_id: &str) -> Result<Vec<SetupItem>> {
        self.read(|c| {
            let a = load_agent(c, agent_id)?;
            let has_budget: bool = c
                .query_row(
                    "SELECT 1 FROM budget_policies WHERE scope = 'agent' AND scope_id = ?1 AND active = 1 AND amount_micros > 0",
                    [agent_id],
                    |_| Ok(()),
                )
                .optional()
                .map_err(sql::err)?
                .is_some();
            Ok(vec![
                SetupItem { key: "instructions", label: "Write its instructions", done: !a.instructions.trim().is_empty() },
                SetupItem { key: "capabilities", label: "Say what it's good at", done: a.capabilities.as_deref().is_some_and(|c| !c.trim().is_empty()) },
                SetupItem { key: "budget", label: "Give it a monthly budget", done: has_budget },
                SetupItem {
                    key: "resumed",
                    label: "Resume it so it can work",
                    done: matches!(a.status, AgentStatus::Idle | AgentStatus::Running),
                },
            ])
        })
    }

    /// Hire an agent. Board hires start paused; an agent's hire request becomes a
    /// `hire_agent` approval and the new agent waits in `pending_approval`.
    pub fn hire_agent(&self, actor: &Actor, new: NewAgent) -> Result<Hired> {
        self.write(|tx, now| hire_in_tx(tx, now, actor, &new))
    }

    /// One agent.
    pub fn agent(&self, id: &str) -> Result<Agent> {
        self.read(|c| load_agent(c, id))
    }

    /// Every agent in the org, terminated last, then by name.
    pub fn agents(&self, org_id: &str) -> Result<Vec<Agent>> {
        self.read(|c| agents_in(c, org_id))
    }

    /// The org's reporting tree, roots first.
    pub fn org_chart(&self, org_id: &str) -> Result<Vec<TreeNode>> {
        self.read(|c| Ok(org_tree::build_tree(&org_nodes(c, org_id)?)))
    }

    /// Managers above `agent_id`, nearest first.
    pub fn chain_of_command(&self, agent_id: &str) -> Result<Vec<Id>> {
        self.read(|c| {
            let agent = load_agent(c, agent_id)?;
            Ok(org_tree::chain_of_command(
                agent_id,
                &org_nodes(c, &agent.org_id)?,
            ))
        })
    }

    /// Change an agent's setup; every change is saved as a revision.
    pub fn update_agent(&self, actor: &Actor, id: &Id, patch: AgentPatch) -> Result<Agent> {
        check_patch_permission(actor, id, &patch)?;
        self.write(|tx, now| update_in_tx(tx, now, actor, id, patch, "patch", None))
    }

    /// An agent's setup history, newest first.
    pub fn agent_revisions(&self, agent_id: &str) -> Result<Vec<AgentRevision>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM agent_revisions WHERE agent_id = ?1 ORDER BY created_at DESC, rowid DESC")
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([agent_id], |r| {
                    let keys: String = r.get("changed_keys")?;
                    Ok(AgentRevision {
                        id: r.get("id")?,
                        agent_id: r.get("agent_id")?,
                        actor: sql::get_actor(r, "actor_type", "actor_id")?,
                        source: r.get("source")?,
                        rolled_back_from: r.get("rolled_back_from")?,
                        changed_keys: serde_json::from_str(&keys).unwrap_or_default(),
                        before: sql::get_json(r, "before_config")?,
                        after: sql::get_json(r, "after_config")?,
                        created_at: sql::get_ts(r, "created_at")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Restore the configuration an agent had *before* `revision_id`.
    pub fn restore_agent_revision(&self, actor: &Actor, revision_id: &Id) -> Result<Agent> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board can restore an earlier configuration",
            ));
        }
        self.write(|tx, now| {
            let (agent_id, before): (String, String) = tx
                .query_row(
                    "SELECT agent_id, before_config FROM agent_revisions WHERE id = ?1",
                    [revision_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Revision"))?;
            let before: Value =
                serde_json::from_str(&before).map_err(|e| OrgError::storage(e.to_string()))?;
            update_in_tx(
                tx,
                now,
                actor,
                &agent_id,
                patch_from_config(&before)?,
                "rollback",
                Some(revision_id),
            )
        })
    }

    /// Mark an agent paused; the returned effect says whether a live turn must be stopped.
    pub fn pause_agent(
        &self,
        actor: &Actor,
        id: &Id,
        reason: Option<&str>,
    ) -> Result<(Agent, PauseEffect)> {
        self.write(|tx, now| {
            let effect = pause_in_tx(tx, now, actor, id, reason.unwrap_or("Paused by the Board"))?;
            Ok((load_agent(tx, id)?, effect))
        })
    }

    /// Resume a paused or errored agent (no-op when already working).
    pub fn resume_agent(&self, actor: &Actor, id: &Id) -> Result<Agent> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board can resume an agent"));
        }
        self.write(|tx, now| {
            let agent = load_agent(tx, id)?;
            if let Some(to) = agent_rules::resume(agent.status)? {
                write_status(tx, id, to, None, now)?;
                ledger::record(
                    tx,
                    now,
                    Entry::new(&agent.org_id, actor, "agent.resumed", "agent", id).agent(id),
                )?;
            }
            load_agent(tx, id)
        })
    }

    /// Irreversible. The engine must stop any running process first.
    pub fn terminate_agent(&self, actor: &Actor, id: &Id) -> Result<Agent> {
        self.write(|tx, now| {
            let agent = load_agent(tx, id)?;
            if agent.built_in {
                return Err(OrgError::invalid(format!("{} is built in and can't be removed; pause it instead", agent.name)));
            }
            agent_rules::check_transition(agent.status, AgentStatus::Terminated, actor)?;
            write_status(tx, id, AgentStatus::Terminated, None, now)?;
            // Reports move up to the terminated agent's manager (or the Board).
            tx.execute("UPDATE agents SET reports_to = ?2, updated_at = ?3 WHERE reports_to = ?1", params![id, agent.reports_to, sql::ts(now)])
                .map_err(sql::err)?;
            // Unfinished work is released so it can be reassigned.
            tx.execute(
                "UPDATE tasks SET assignee_agent_id = NULL, checkout_run_id = NULL, execution_run_id = NULL, execution_locked_at = NULL,
                     status = CASE WHEN status = 'in_progress' THEN 'todo' ELSE status END,
                     status_version = status_version + (status = 'in_progress'), updated_at = ?2
                 WHERE assignee_agent_id = ?1 AND status NOT IN ('done', 'cancelled')",
                params![id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&agent.org_id, actor, "agent.terminated", "agent", id).agent(id).details(json!({ "name": agent.name })))?;
            load_agent(tx, id)
        })
    }
}

fn update_in_tx(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    id: &str,
    patch: AgentPatch,
    source: &str,
    rolled_back_from: Option<&str>,
) -> Result<Agent> {
    let before = load_agent(tx, id)?;
    if before.status == AgentStatus::Terminated {
        return Err(OrgError::invalid(
            "This agent was terminated; its configuration is read-only",
        ));
    }
    let reports_to_changed = patch
        .reports_to
        .as_ref()
        .is_some_and(|r| *r != before.reports_to);
    let after = apply_patch(before.clone(), patch)?;
    if reports_to_changed {
        org_tree::validate_reports_to(
            id,
            after.reports_to.as_deref(),
            &org_nodes(tx, &before.org_id)?,
        )?;
    }
    let (b, a) = (config_of(&before), config_of(&after));
    let keys = changed_keys(&b, &a);
    if keys.is_empty() {
        return Ok(before);
    }
    tx.execute(
        "UPDATE agents SET name = ?2, role = ?3, title = ?4, icon = ?5, reports_to = ?6, capabilities = ?7, provider = ?8,
             account_id = ?9, model = ?10, effort = ?11, instructions = ?12, autonomy = ?13, updated_at = ?14
         WHERE id = ?1",
        params![
            id,
            after.name,
            after.role.as_str(),
            after.title,
            after.icon,
            after.reports_to,
            after.capabilities,
            after.provider,
            after.account_id,
            after.model,
            after.effort,
            after.instructions,
            after.autonomy as i64,
            sql::ts(now),
        ],
    )
    .map_err(sql::err)?;
    let revision_id = sql::new_id();
    tx.execute(
        "INSERT INTO agent_revisions (id, org_id, agent_id, actor_type, actor_id, source, rolled_back_from, changed_keys, before_config, after_config, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            revision_id,
            before.org_id,
            id,
            actor.type_str(),
            actor.id_str(),
            source,
            rolled_back_from,
            serde_json::to_string(&keys).unwrap_or_default(),
            b.to_string(),
            a.to_string(),
            sql::ts(now),
        ],
    )
    .map_err(sql::err)?;
    let mut details = Map::new();
    details.insert("changedKeys".into(), json!(keys));
    details.insert("revisionId".into(), json!(revision_id));
    if source == "rollback" {
        details.insert("restoredFrom".into(), json!(rolled_back_from));
    }
    let action = if source == "rollback" {
        "agent.config_restored"
    } else {
        "agent.updated"
    };
    ledger::record(
        tx,
        now,
        Entry::new(&before.org_id, actor, action, "agent", id)
            .agent(id)
            .details(Value::Object(details)),
    )?;
    load_agent(tx, id)
}

/// Hire inside an open transaction (see [`OrgStore::hire_agent`]): validates,
/// inserts the agent (paused, or pending approval), writes `agent.created` and
/// the hire approval when one is needed. Used where a hire must land with other rows.
pub(crate) fn hire_in_tx(
    tx: &rusqlite::Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    new: &NewAgent,
) -> Result<Hired> {
    let name = new.name.trim().to_string();
    if name.is_empty() {
        return Err(OrgError::invalid("An agent needs a name"));
    }
    if new.provider.trim().is_empty() {
        return Err(OrgError::invalid("Choose the harness this agent runs on"));
    }
    let autonomy = new.autonomy.unwrap_or(DEFAULT_AUTONOMY);
    if autonomy > 3 {
        return Err(OrgError::invalid("Autonomy is a level from 0 to 3"));
    }
    if matches!(actor, Actor::System) {
        return Err(OrgError::forbidden(
            "Hires come from the Board or an agent request",
        ));
    }
    {
        let org = load_org(tx, &new.org_id)?;
        if let Some(m) = &new.reports_to {
            let manager = load_agent(tx, m)?;
            if manager.org_id != org.id {
                return Err(OrgError::invalid(
                    "An agent can only report to someone in the same org",
                ));
            }
            if manager.status == AgentStatus::Terminated {
                return Err(OrgError::invalid(format!(
                    "{} was terminated and can't have reports",
                    manager.name
                )));
            }
        }
        // An agent can never hire without the Board (plan/v2 01-product
        // §1.6). A Board hire also waits for approval when the org asks
        // for it (`require_board_approval_for_new_agents`), so the setting
        // is real rather than decorative.
        let needs_approval = !actor.is_human() || org.require_board_approval_for_new_agents;
        let status = if needs_approval {
            AgentStatus::PendingApproval
        } else {
            AgentStatus::Paused
        };
        let id = sql::new_id();
        tx.execute(
                "INSERT INTO agents (id, org_id, name, role, title, icon, status, reports_to, capabilities, provider, account_id,
                                     model, effort, instructions, autonomy, built_in, pause_reason, paused_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?19)",
                params![
                    id,
                    org.id,
                    name,
                    new.role.as_str(),
                    new.title,
                    new.icon,
                    status.as_str(),
                    new.reports_to,
                    new.capabilities,
                    new.provider.trim(),
                    new.account_id,
                    new.model,
                    new.effort,
                    new.instructions,
                    autonomy as i64,
                    new.built_in as i64,
                    (status == AgentStatus::Paused).then_some("New agents start paused"),
                    (status == AgentStatus::Paused).then(|| sql::ts(now)),
                    sql::ts(now),
                ],
            )
            .map_err(sql::err)?;
        ledger::record(
            tx,
            now,
            Entry::new(&org.id, actor, "agent.created", "agent", &id)
                .agent(&id)
                .details(json!({ "name": name, "role": new.role, "status": status })),
        )?;
        let approval_id = if needs_approval {
            let a = insert_approval(
                tx,
                now,
                &org.id,
                actor,
                ApprovalType::HireAgent,
                None,
                json!({ "agentId": id, "name": name, "role": new.role }),
            )?;
            Some(a.id)
        } else {
            None
        };
        Ok(Hired {
            agent: load_agent(tx, &id)?,
            approval_id,
        })
    }
}
