//! Work in a shared org: devices, agents hosted on them, tasks, and claims with leases (plan/v2
//! README D17; issue checkout, `heartbeat`; features
//! `tasks/*`, `runs-adapters/runs`, `access/resources`).
//!
//! Each Mac runs its own agents, and this server decides who may run what. The rules:
//! - **An agent runs on one device, and only that device's owner can offer it.** An agent is code
//!   running on someone's computer, so nobody else can put one on their Mac.
//! - **A run holds a lease.** The device renews it with heartbeats. Once it lapses the run is over:
//!   the task stays assigned, and the device's later heartbeat, start or finish is refused,
//!   so a Mac that went offline can't overwrite work when it returns.
//! - **People own work too.** A task can be assigned to a teammate instead of an agent. An
//!   unassigned task can be claimed by any member; once claimed, only its claimant, an owner or
//!   an admin may move it. A `backlog` task becomes `todo` when claimed, since it now has an owner.
//! - **Every method checks the caller is a member of the org, and that the record is in that org.**
//!   Anyone else gets "not found". The membership check and the change are separate
//!   transactions here, so a removal landing between them lets that one call through.
//!
//! [`OrgStore::claim_work`] isn't safe to run concurrently: `checkout_task` allows a task already
//! in progress for the same agent. The server serializes claims.

use chrono::Duration;
use org_core::permissions::{can_manage_agents, can_move_claim, MemberRole, RUN_LEASE_SECS};
use org_core::{
    Actor, Agent, AgentRole, AgentStatus, BudgetScope, Comment, Id, Money, OrgError, Result, Run,
    RunSource, RunStatus, Task, TaskPriority, TaskStatus, Timestamp,
};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};

use crate::agents::{load_agent, NewAgent};
use crate::budgets::{BudgetInput, NewCost};
use crate::flows::{Flow, FlowInput, FlowRun};
use crate::ledger::{self, Entry};
use crate::members::{find_member, role_in, Person};
use crate::queue::ReadyWork;
use crate::routines::{Routine, RoutineDef, RoutineRun};
use crate::runs::NewRun;
use crate::sql;
use crate::tasks::{load_task, CreatedTask, NewTask, TaskPage, TaskQuery};
use crate::work::check_agent_in_org;
use crate::OrgStore;
use org_core::routines::RoutineStatus;

/// Which device an agent runs on. Agents on no device don't appear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentHost {
    pub agent_id: Id,
    pub device_id: Id,
}

/// A Mac that can run a member's agents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: Id,
    pub org_id: Id,
    pub user_id: Id,
    pub name: String,
    pub created_at: Timestamp,
}

/// A hosted secret's name (never its value).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedSecret {
    pub name: String,
    pub updated_at: Timestamp,
}

/// Work a device must now run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Claim {
    pub run: Run,
    pub task: Task,
    pub agent: Agent,
    pub lease_expires_at: Timestamp,
}

/// What a claim found.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimResult {
    /// `None` when there's nothing to do.
    pub claim: Option<Claim>,
    /// Agents refused by a budget. Each refusal writes to the Ledger, so the caller
    /// should leave them out for a while.
    pub budget_blocked: Vec<Id>,
}

/// A heartbeat's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heartbeat {
    pub lease_expires_at: Timestamp,
    /// The run must stop, because its agent is no longer allowed to work.
    pub stop: bool,
}

/// What a device reports a run spent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSpend<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost: Money,
}

/// What a device reports when a run ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEnd<'a> {
    pub status: RunStatus,
    pub error: Option<&'a str>,
    /// Where the task goes next: `in_review`, `blocked`, or `None` to stay in progress.
    pub task_status: Option<TaskStatus>,
}

fn clean_secret_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(OrgError::invalid(
            "Use letters, numbers, _ or - for a secret name",
        ));
    }
    Ok(name.to_string())
}

fn row_to_device(r: &Row<'_>) -> rusqlite::Result<Device> {
    Ok(Device {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        user_id: r.get("user_id")?,
        name: r.get("name")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn load_device(c: &Connection, org_id: &str, id: &str) -> Result<Device> {
    c.query_row(
        "SELECT * FROM org_devices WHERE id = ?1 AND org_id = ?2",
        [id, org_id],
        row_to_device,
    )
    .optional()
    .map_err(sql::err)?
    .ok_or_else(|| OrgError::not_found("Device"))
}

fn host_of(c: &Connection, agent_id: &str) -> Result<Option<Device>> {
    c.query_row("SELECT d.* FROM org_devices d JOIN agent_hosts h ON h.device_id = d.id WHERE h.agent_id = ?1", [agent_id], row_to_device).optional().map_err(sql::err)
}

/// End one live run whose device is gone. Its task stays assigned and in progress, so the
/// same agent picks it up when its device is back. The agent goes idle, not to error: a lost Mac
/// says nothing about the agent.
fn end_lost_run(
    tx: &Transaction<'_>,
    now: Timestamp,
    run_id: &str,
    org_id: &str,
    agent_id: &str,
    why: &str,
) -> Result<()> {
    tx.execute("UPDATE runs SET status = 'failed', error = ?2, reserved_micros = 0, finished_at = ?3 WHERE id = ?1", params![run_id, why, sql::ts(now)]).map_err(sql::err)?;
    tx.execute("UPDATE tasks SET checkout_run_id = NULL, execution_run_id = NULL, execution_locked_at = NULL WHERE execution_run_id = ?1 OR checkout_run_id = ?1", [run_id]).map_err(sql::err)?;
    tx.execute(
        "UPDATE agents SET status = 'idle', updated_at = ?2 WHERE id = ?1 AND status = 'running' AND NOT EXISTS (SELECT 1 FROM runs WHERE agent_id = ?1 AND status = 'running')",
        params![agent_id, sql::ts(now)],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(org_id, &Actor::System, "run.lease_expired", "run", run_id)
            .agent(agent_id)
            .run(run_id),
    )
}

impl OrgStore {
    fn in_org<T>(
        &self,
        user_id: &str,
        org_id: &str,
        f: impl FnOnce(&Connection, MemberRole) -> Result<T>,
    ) -> Result<T> {
        self.read(|c| f(c, role_in(c, org_id, user_id)?))
    }

    fn agent_in_org(
        &self,
        user_id: &str,
        org_id: &str,
        agent_id: &str,
    ) -> Result<(Agent, MemberRole)> {
        self.in_org(user_id, org_id, |c, role| {
            let agent = load_agent(c, agent_id).map_err(|_| OrgError::not_found("Agent"))?;
            if agent.org_id == org_id {
                Ok((agent, role))
            } else {
                Err(OrgError::not_found("Agent"))
            }
        })
    }

    fn task_in_org(&self, user_id: &str, org_id: &str, task_id: &str) -> Result<Task> {
        // A private task the member can't see is "not found", like any other org's (privacy.rs).
        let seen = self.in_org(user_id, org_id, |c, role| {
            Ok(crate::privacy::visible(c, user_id, role, task_id).unwrap_or(false))
        })?;
        self.task(task_id)
            .ok()
            .filter(|t| t.org_id == org_id && seen)
            .ok_or_else(|| OrgError::not_found("Task"))
    }

    /// Add one of this member's Macs to the org.
    pub fn register_device(&self, person: &Person, org_id: &Id, name: &str) -> Result<Device> {
        let name = name.trim();
        if name.is_empty() {
            return Err(OrgError::invalid("Name this device"));
        }
        let actor = person.actor();
        self.write(|tx, now| {
            role_in(tx, org_id, &person.user_id)?;
            let id = sql::new_id();
            tx.execute("INSERT INTO org_devices (id, org_id, user_id, name, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, org_id, person.user_id, name, sql::ts(now)]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, &actor, "device.registered", "device", &id).details(serde_json::json!({ "name": name })))?;
            load_device(tx, org_id, &id)
        })
    }

    /// The org's devices, for a member.
    pub fn org_devices(&self, user_id: &str, org_id: &str) -> Result<Vec<Device>> {
        self.in_org(user_id, org_id, |c, _| {
            let mut stmt = c
                .prepare("SELECT * FROM org_devices WHERE org_id = ?1 ORDER BY created_at, id")
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_device).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)
        })
    }

    /// Hire an agent, for an owner or admin. It starts paused and on no device, and a budget
    /// is required (D9).
    pub fn hire_shared_agent(
        &self,
        person: &Person,
        org_id: &Id,
        name: &str,
        role: AgentRole,
        instructions: &str,
        monthly_budget: Money,
    ) -> Result<Agent> {
        if !can_manage_agents(self.in_org(&person.user_id, org_id, |_, r| Ok(r))?) {
            return Err(OrgError::forbidden(
                "Only owners and admins can hire agents",
            ));
        }
        if monthly_budget.micros() <= 0 {
            return Err(OrgError::invalid("Set a monthly budget above zero"));
        }
        let actor = person.actor();
        let agent = self
            .hire_agent(
                &actor,
                NewAgent {
                    org_id: org_id.clone(),
                    name: name.to_string(),
                    role,
                    title: None,
                    icon: None,
                    reports_to: None,
                    capabilities: None,
                    provider: "claude".into(),
                    account_id: None,
                    model: None,
                    effort: None,
                    instructions: instructions.to_string(),
                    autonomy: Some(1),
                    built_in: false,
                },
            )?
            .agent;
        self.set_budget(
            &actor,
            org_id,
            BudgetScope::Agent,
            &agent.id,
            BudgetInput {
                amount: monthly_budget,
                warn_percent: None,
                hard_stop: None,
            },
        )?;
        Ok(agent)
    }

    /// Where each of the org's agents runs, for a member.
    pub fn agent_hosts(&self, user_id: &str, org_id: &str) -> Result<Vec<AgentHost>> {
        self.in_org(user_id, org_id, |c, _| {
            let mut stmt = c.prepare("SELECT h.agent_id, h.device_id FROM agent_hosts h JOIN org_devices d ON d.id = h.device_id WHERE d.org_id = ?1 ORDER BY h.agent_id").map_err(sql::err)?;
            let rows = stmt.query_map([org_id], |r| Ok(AgentHost { agent_id: r.get(0)?, device_id: r.get(1)? })).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)
        })
    }

    /// The org's agents, for a member.
    pub fn shared_agents(&self, user_id: &str, org_id: &str) -> Result<Vec<Agent>> {
        self.in_org(user_id, org_id, |_, _| Ok(()))?;
        self.agents(org_id)
    }

    /// Put an agent on a device, or take it off with `None`. Only a device's owner can offer it. An
    /// agent already on someone else's device moves only for an owner or admin.
    pub fn host_agent(
        &self,
        person: &Person,
        org_id: &Id,
        agent_id: &Id,
        device_id: Option<&str>,
    ) -> Result<()> {
        let actor = person.actor();
        self.write(|tx, now| {
            let role = role_in(tx, org_id, &person.user_id)?;
            let agent = load_agent(tx, agent_id).ok().filter(|a| a.org_id == *org_id).ok_or_else(|| OrgError::not_found("Agent"))?;
            let current = host_of(tx, &agent.id)?;
            if current.as_ref().is_some_and(|d| d.user_id != person.user_id) && !can_manage_agents(role) {
                return Err(OrgError::forbidden("This agent runs on someone else's device"));
            }
            match device_id {
                Some(id) => {
                    let device = load_device(tx, org_id, id)?;
                    if device.user_id != person.user_id {
                        return Err(OrgError::forbidden("Only a device's owner can put an agent on it"));
                    }
                    tx.execute("INSERT INTO agent_hosts (agent_id, device_id) VALUES (?1, ?2) ON CONFLICT (agent_id) DO UPDATE SET device_id = excluded.device_id", params![agent.id, id]).map_err(sql::err)?;
                }
                None if current.is_none() => return Ok(()),
                None => {
                    tx.execute("DELETE FROM agent_hosts WHERE agent_id = ?1", [&agent.id]).map_err(sql::err)?;
                }
            }
            ledger::record(tx, now, Entry::new(org_id, &actor, "agent.host_changed", "agent", &agent.id).agent(&agent.id).details(serde_json::json!({ "deviceId": device_id })))
        })
    }

    /// Pause an agent. Any member can, because stopping work must never need permission.
    /// Its device hears at its next heartbeat.
    pub fn pause_shared_agent(&self, person: &Person, org_id: &Id, agent_id: &Id) -> Result<Agent> {
        self.agent_in_org(&person.user_id, org_id, agent_id)?;
        Ok(self
            .pause_agent(&person.actor(), agent_id, Some("Paused by a teammate"))?
            .0)
    }

    /// Resume an agent, for an owner, an admin, or the owner of the device it runs on.
    pub fn resume_shared_agent(
        &self,
        person: &Person,
        org_id: &Id,
        agent_id: &Id,
    ) -> Result<Agent> {
        let (agent, role) = self.agent_in_org(&person.user_id, org_id, agent_id)?;
        let mine = self
            .read(|c| host_of(c, &agent.id))?
            .is_some_and(|d| d.user_id == person.user_id);
        if !can_manage_agents(role) && !mine {
            return Err(OrgError::forbidden(
                "Only owners, admins and the agent's device owner can resume it",
            ));
        }
        self.resume_agent(&person.actor(), agent_id)
    }

    /// Create a task, for a member, assigned to an agent or to a teammate. The store refuses an
    /// assignee who isn't in this org.
    #[allow(clippy::too_many_arguments)]
    pub fn create_shared_task(
        &self,
        person: &Person,
        org_id: &Id,
        title: &str,
        description: Option<String>,
        assignee_agent_id: Option<Id>,
        assignee_user_id: Option<Id>,
        priority: Option<TaskPriority>,
        project_id: Option<Id>,
    ) -> Result<CreatedTask> {
        if assignee_agent_id.is_some() && assignee_user_id.is_some() {
            return Err(OrgError::invalid(
                "A task has one assignee: an agent or a person",
            ));
        }
        // A project you can't see is "not found", like everything hidden.
        if let Some(p) = &project_id {
            if !self.project_visible_to(person, org_id, p)? {
                return Err(OrgError::not_found("Project"));
            }
        }
        self.write(|tx, now| {
            role_in(tx, org_id, &person.user_id)?;
            check_agent_in_org(tx, org_id, assignee_agent_id.as_deref())?;
            if let Some(user) = &assignee_user_id {
                find_member(tx, org_id, user)?
                    .ok_or_else(|| OrgError::invalid("That person isn't in this org"))?;
            }
            crate::tasks::create_task_in_tx(
                tx,
                now,
                &person.actor(),
                NewTask {
                    org_id: org_id.clone(),
                    title: title.to_string(),
                    description,
                    assignee_agent_id,
                    assignee_user_id,
                    priority,
                    project_id,
                    ..Default::default()
                },
            )
        })
    }

    /// Assign a task to a teammate, to an agent, or to nobody, for a member. A task another person
    /// has claimed may only be moved by its claimant, an owner or an admin. A task held by a live
    /// agent run must be released first.
    pub fn assign_shared_task(
        &self,
        person: &Person,
        org_id: &Id,
        task_id: &Id,
        assignee_agent_id: Option<Id>,
        assignee_user_id: Option<Id>,
    ) -> Result<Task> {
        if assignee_agent_id.is_some() && assignee_user_id.is_some() {
            return Err(OrgError::invalid(
                "A task has one assignee: an agent or a person",
            ));
        }
        let actor = person.actor();
        self.write(|tx, now| {
            let role = role_in(tx, org_id, &person.user_id)?;
            let task = load_task(tx, task_id).ok().filter(|t| t.org_id == *org_id).ok_or_else(|| OrgError::not_found("Task"))?;
            if task.status.is_terminal() {
                return Err(OrgError::invalid(format!("{} is {}; reopen it as a new task instead", task.identifier, task.status)));
            }
            if task.checkout_run_id.is_some() || task.execution_run_id.is_some() {
                return Err(OrgError::conflict(format!("{} is checked out by a run; release it before reassigning", task.identifier), task.assignee_agent_id.clone()));
            }
            check_agent_in_org(tx, org_id, assignee_agent_id.as_deref())?;
            if let Some(id) = &assignee_agent_id {
                let agent = load_agent(tx, id)?;
                org_core::agent_rules::check_assignable(agent.status, &agent.name)?;
            }
            if let Some(user) = &assignee_user_id {
                find_member(tx, org_id, user)?.ok_or_else(|| OrgError::invalid("That person isn't in this org"))?;
            }
            if task.assignee_agent_id == assignee_agent_id && task.assignee_user_id == assignee_user_id {
                return Ok(task);
            }
            let is_claimant = task.assignee_user_id.as_deref() == Some(person.user_id.as_str());
            if task.assignee_user_id.is_some() && !is_claimant && !can_move_claim(role, false) {
                let holder = task.assignee_user_id.clone();
                return Err(OrgError::conflict(format!("{} is claimed by someone else. Ask an owner to hand it over", task.identifier), holder));
            }
            tx.execute(
                "UPDATE tasks SET assignee_agent_id = ?2, assignee_user_id = ?3, updated_at = ?4 WHERE id = ?1",
                params![task.id, assignee_agent_id, assignee_user_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(org_id, &actor, "task.assigned", "task", &task.id).agent_opt(assignee_agent_id.as_deref()).details(serde_json::json!({
                    "fromAgentId": task.assignee_agent_id,
                    "toAgentId": assignee_agent_id,
                    "fromUserId": task.assignee_user_id,
                    "toUserId": assignee_user_id,
                })),
            )?;
            load_task(tx, task_id)
        })
    }

    /// Claim an unassigned task for this person. A `backlog` task moves to `todo`, since it now
    /// has an owner. Someone else's claim is refused; claiming your own task again is harmless.
    pub fn claim_shared_task(&self, person: &Person, org_id: &Id, task_id: &Id) -> Result<Task> {
        let actor = person.actor();
        self.write(|tx, now| {
            role_in(tx, org_id, &person.user_id)?;
            let task = load_task(tx, task_id).ok().filter(|t| t.org_id == *org_id).ok_or_else(|| OrgError::not_found("Task"))?;
            if task.status.is_terminal() {
                return Err(OrgError::invalid(format!("{} is {}; it can't be claimed", task.identifier, task.status)));
            }
            if let Some(owner) = &task.assignee_user_id {
                if *owner == person.user_id {
                    return Ok(task);
                }
                return Err(OrgError::conflict(format!("{} is claimed by someone else", task.identifier), Some(owner.clone())));
            }
            if let Some(agent) = &task.assignee_agent_id {
                return Err(OrgError::conflict(format!("{} is assigned to an agent", task.identifier), Some(agent.clone())));
            }
            let to = if task.status == TaskStatus::Backlog { TaskStatus::Todo } else { task.status };
            let changed = tx
                .execute(
                    "UPDATE tasks SET assignee_user_id = ?2, status = ?3, status_version = status_version + (?3 <> status), updated_at = ?4
                     WHERE id = ?1 AND assignee_user_id IS NULL AND assignee_agent_id IS NULL AND status NOT IN ('done', 'cancelled')",
                    params![task.id, person.user_id, to.as_str(), sql::ts(now)],
                )
                .map_err(sql::err)?;
            if changed == 0 {
                let held = load_task(tx, task_id)?;
                return Err(OrgError::conflict(format!("{} was claimed by someone else", held.identifier), held.assignee_user_id));
            }
            ledger::record(tx, now, Entry::new(org_id, &actor, "task.claimed", "task", &task.id).details(serde_json::json!({ "from": task.status, "to": to })))?;
            load_task(tx, task_id)
        })
    }

    /// Save a flow for a member. Saving runs nothing; the hosted runner or a person runs it.
    pub fn create_shared_flow(
        &self,
        person: &Person,
        org_id: &Id,
        input: FlowInput,
    ) -> Result<Flow> {
        self.in_org(&person.user_id, org_id, |_, _| Ok(()))?;
        self.create_flow(&person.actor(), org_id, input)
    }

    /// The org's flows, for a member.
    pub fn shared_flows(&self, user_id: &str, org_id: &str) -> Result<Vec<Flow>> {
        self.in_org(user_id, org_id, |_, _| Ok(()))?;
        self.flows(org_id)
    }

    /// Claim a flow for a person's run now, for a member.
    pub fn claim_shared_flow(&self, user_id: &str, org_id: &str, flow_id: &str) -> Result<Flow> {
        self.in_org(user_id, org_id, |_, _| Ok(()))?;
        let flow = self.flow(flow_id)?;
        if flow.org_id != org_id {
            return Err(OrgError::not_found("Flow"));
        }
        self.claim_flow(&flow.id)
    }

    /// Delete a flow for a member; its runs go with it.
    pub fn delete_shared_flow(&self, person: &Person, org_id: &str, flow_id: &str) -> Result<()> {
        self.in_org(&person.user_id, org_id, |_, _| Ok(()))?;
        let flow = self.flow(flow_id)?;
        if flow.org_id != org_id {
            return Err(OrgError::not_found("Flow"));
        }
        self.delete_flow(&person.actor(), &flow.id)
    }

    /// A flow's runs, for a member.
    pub fn shared_flow_runs(
        &self,
        user_id: &str,
        org_id: &str,
        flow_id: &str,
    ) -> Result<Vec<FlowRun>> {
        self.in_org(user_id, org_id, |_, _| Ok(()))?;
        let flow = self.flow(flow_id)?;
        if flow.org_id != org_id {
            return Err(OrgError::not_found("Flow"));
        }
        self.flow_runs(flow_id)
    }

    /// Save or replace an encrypted hosted secret. Owners and admins only.
    pub fn set_hosted_secret(
        &self,
        person: &Person,
        org_id: &Id,
        name: &str,
        ciphertext: &str,
    ) -> Result<HostedSecret> {
        let name = clean_secret_name(name)?;
        let actor = person.actor();
        self.write(|tx, now| {
            if !can_manage_agents(role_in(tx, org_id, &person.user_id)?) {
                return Err(OrgError::forbidden("Only owners and admins can change hosted secrets"));
            }
            tx.execute(
                "INSERT INTO hosted_secrets (org_id, name, ciphertext, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT (org_id, name) DO UPDATE SET ciphertext = excluded.ciphertext, updated_at = excluded.updated_at",
                params![org_id, name, ciphertext, person.user_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, &actor, "hosted_secret.saved", "secret", &name).details(serde_json::json!({ "name": name })))?;
            Ok(HostedSecret { name, updated_at: now })
        })
    }

    /// Hosted secret names for a member (values are never listed).
    pub fn hosted_secrets(&self, user_id: &str, org_id: &str) -> Result<Vec<HostedSecret>> {
        self.in_org(user_id, org_id, |c, _| {
            let mut stmt = c
                .prepare(
                    "SELECT name, updated_at FROM hosted_secrets WHERE org_id = ?1 ORDER BY name",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([org_id], |r| {
                    Ok(HostedSecret {
                        name: r.get(0)?,
                        updated_at: sql::get_ts(r, "updated_at")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)
        })
    }

    /// The ciphertext for the hosted runner. Callers must have checked the org already.
    pub fn hosted_secret_ciphertext(&self, org_id: &str, name: &str) -> Result<Option<String>> {
        self.read(|c| {
            c.query_row(
                "SELECT ciphertext FROM hosted_secrets WHERE org_id = ?1 AND name = ?2",
                [org_id, name],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql::err)
        })
    }

    /// Delete a hosted secret. Owners and admins only.
    pub fn delete_hosted_secret(&self, person: &Person, org_id: &str, name: &str) -> Result<()> {
        let actor = person.actor();
        self.write(|tx, now| {
            if !can_manage_agents(role_in(tx, org_id, &person.user_id)?) {
                return Err(OrgError::forbidden(
                    "Only owners and admins can change hosted secrets",
                ));
            }
            let gone = tx
                .execute(
                    "DELETE FROM hosted_secrets WHERE org_id = ?1 AND name = ?2",
                    [org_id, name],
                )
                .map_err(sql::err)?;
            if gone == 0 {
                return Err(OrgError::not_found("Secret"));
            }
            ledger::record(
                tx,
                now,
                Entry::new(org_id, &actor, "hosted_secret.deleted", "secret", name)
                    .details(serde_json::json!({ "name": name })),
            )?;
            Ok(())
        })
    }

    /// Save a routine for a member. Its schedule is added separately, so a failure there leaves
    /// the routine saved and runnable by hand.
    pub fn create_shared_routine(
        &self,
        person: &Person,
        org_id: &Id,
        def: RoutineDef,
    ) -> Result<Routine> {
        self.in_org(&person.user_id, org_id, |_, _| Ok(()))?;
        self.create_routine(&person.actor(), org_id, def)
    }

    /// The org's routines, for a member.
    pub fn shared_routines(
        &self,
        user_id: &str,
        org_id: &str,
        include_archived: bool,
    ) -> Result<Vec<Routine>> {
        self.in_org(user_id, org_id, |_, _| Ok(()))?;
        self.routines(org_id, include_archived)
    }

    /// Add a schedule to a routine, for a member.
    pub fn add_shared_routine_trigger(
        &self,
        person: &Person,
        org_id: &str,
        routine_id: &Id,
        recurrence: agent_core::Recurrence,
    ) -> Result<Routine> {
        self.in_org(&person.user_id, org_id, |_, _| Ok(()))?;
        if self.routine(routine_id)?.org_id != org_id {
            return Err(OrgError::not_found("Routine"));
        }
        self.add_routine_trigger(&person.actor(), routine_id, recurrence, None)
    }

    /// Run a routine now, for a member.
    pub fn run_shared_routine(
        &self,
        person: &Person,
        org_id: &str,
        routine_id: &Id,
        inputs: &std::collections::BTreeMap<String, serde_json::Value>,
    ) -> Result<RoutineRun> {
        self.in_org(&person.user_id, org_id, |_, _| Ok(()))?;
        if self.routine(routine_id)?.org_id != org_id {
            return Err(OrgError::not_found("Routine"));
        }
        self.fire_routine(&person.actor(), routine_id, inputs)
    }

    /// A routine's runs, for a member.
    pub fn shared_routine_runs(
        &self,
        user_id: &str,
        org_id: &str,
        routine_id: &str,
        limit: u32,
    ) -> Result<Vec<RoutineRun>> {
        self.in_org(user_id, org_id, |_, _| Ok(()))?;
        if self.routine(routine_id)?.org_id != org_id {
            return Err(OrgError::not_found("Routine"));
        }
        self.routine_runs(routine_id, limit)
    }

    /// Pause, resume or archive a routine, for a member.
    pub fn set_shared_routine_status(
        &self,
        person: &Person,
        org_id: &str,
        routine_id: &Id,
        status: RoutineStatus,
    ) -> Result<Routine> {
        self.in_org(&person.user_id, org_id, |_, _| Ok(()))?;
        if self.routine(routine_id)?.org_id != org_id {
            return Err(OrgError::not_found("Routine"));
        }
        self.set_routine_status(&person.actor(), routine_id, status)
    }

    /// The org's tasks, for a member.
    pub fn shared_tasks(&self, user_id: &str, org_id: &str) -> Result<TaskPage> {
        let mut page = self.tasks(&TaskQuery {
            org_id: org_id.to_string(),
            ..Default::default()
        })?;
        let keep = self.in_org(user_id, org_id, |c, role| {
            page.tasks
                .iter()
                .map(|t| crate::privacy::visible(c, user_id, role, &t.id))
                .collect::<Result<Vec<bool>>>()
        })?;
        let mut flags = keep.into_iter();
        page.tasks.retain(|_| flags.next().unwrap_or(false));
        Ok(page)
    }

    /// One task, for a member.
    pub fn shared_task(&self, user_id: &str, org_id: &str, task_id: &str) -> Result<Task> {
        self.task_in_org(user_id, org_id, task_id)
    }

    /// Change a task's status, for a member, under the usual rules and version check.
    pub fn set_shared_task_status(
        &self,
        person: &Person,
        org_id: &Id,
        task_id: &Id,
        to: TaskStatus,
        expected_version: Option<i64>,
    ) -> Result<Task> {
        self.task_in_org(&person.user_id, org_id, task_id)?;
        self.transition_task(&person.actor(), task_id, to, expected_version)
    }

    /// Comment on a task, for a member.
    pub fn add_shared_comment(
        &self,
        person: &Person,
        org_id: &Id,
        task_id: &Id,
        body: &str,
    ) -> Result<Comment> {
        self.task_in_org(&person.user_id, org_id, task_id)?;
        self.add_comment(&person.actor(), task_id, body, None)
    }

    /// A task's comments, for a member.
    pub fn shared_comments(
        &self,
        user_id: &str,
        org_id: &str,
        task_id: &str,
    ) -> Result<Vec<Comment>> {
        self.task_in_org(user_id, org_id, task_id)?;
        self.comments(task_id)
    }

    /// End every run whose lease has lapsed. Returns how many ended.
    pub fn expire_leases(&self) -> Result<usize> {
        self.write(|tx, now| {
            let lapsed: Vec<(String, String, String, String)> = {
                let mut stmt = tx.prepare("SELECT r.id, r.org_id, r.agent_id, l.expires_at FROM runs r JOIN run_leases l ON l.run_id = r.id WHERE r.status IN ('queued', 'running')").map_err(sql::err)?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            let mut ended = 0;
            for (run, org, agent, expires) in lapsed {
                let expired = chrono::DateTime::parse_from_rfc3339(&expires).map_or(true, |t| t.with_timezone(&chrono::Utc) <= now);
                if expired {
                    end_lost_run(tx, now, &run, &org, &agent, "Its device stopped responding")?;
                    ended += 1;
                }
            }
            Ok(ended)
        })
    }

    /// End live runs with no lease: a server that stopped between queuing a run and leasing it.
    /// Runs with leases are left alone, because their Macs are still working.
    pub(crate) fn end_unleased_runs(&self) -> Result<()> {
        self.write(|tx, now| {
            let orphans: Vec<(String, String, String)> = {
                let mut stmt = tx.prepare("SELECT r.id, r.org_id, r.agent_id FROM runs r LEFT JOIN run_leases l ON l.run_id = r.id WHERE r.status IN ('queued', 'running') AND l.run_id IS NULL").map_err(sql::err)?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            for (run, org, agent) in orphans {
                end_lost_run(tx, now, &run, &org, &agent, "The server restarted before this run started")?;
            }
            Ok(())
        })
    }

    /// Give a device its next task, for its owner: the most urgent ready task of an agent hosted
    /// on it, with its run queued, the task checked out and a lease started. At most one per
    /// call. `skip` leaves out agents the caller is holding back. Callers must serialize this.
    pub fn claim_work(
        &self,
        person: &Person,
        org_id: &Id,
        device_id: &str,
        estimate: Money,
        skip: &[Id],
    ) -> Result<ClaimResult> {
        self.expire_leases()?;
        self.read(|c| {
            role_in(c, org_id, &person.user_id)?;
            let device = load_device(c, org_id, device_id)?;
            if device.user_id == person.user_id {
                Ok(())
            } else {
                Err(OrgError::forbidden("This is someone else's device"))
            }
        })?;
        let mut out = ClaimResult::default();
        let ready: Vec<ReadyWork> = self.ready_work_on_device(device_id)?;
        for ReadyWork { task, agent } in ready {
            if skip.contains(&agent.id) {
                continue;
            }
            let queued = self.queue_run(
                &Actor::System,
                NewRun {
                    agent_id: agent.id.clone(),
                    task_id: Some(task.id.clone()),
                    source: RunSource::Scheduler,
                    estimate: self.estimate_run_cost(&agent.id, 10, estimate)?,
                },
            )?;
            let Some(run) = queued.run else {
                out.budget_blocked.push(agent.id);
                continue;
            };
            let expires = self.now() + Duration::seconds(RUN_LEASE_SECS);
            self.write(|tx, _| {
                tx.execute(
                    "INSERT INTO run_leases (run_id, device_id, expires_at) VALUES (?1, ?2, ?3)",
                    params![run.id, device_id, sql::ts(expires)],
                )
                .map_err(sql::err)?;
                Ok(())
            })?;
            match self.checkout_task(&agent.id, &task.id, &run.id, None) {
                Ok(task) => {
                    out.claim = Some(Claim {
                        run,
                        task,
                        agent,
                        lease_expires_at: expires,
                    });
                    break;
                }
                Err(e) => {
                    self.finish_run(&run.id, RunStatus::Cancelled, Some(&e.to_string()))?;
                }
            }
        }
        Ok(out)
    }

    /// The run, if this person's device still holds its lease. Anything else is refused: this
    /// is what stops a device that lost its lease from touching the task.
    fn leased_run(&self, person: &Person, org_id: &str, run_id: &str) -> Result<Run> {
        self.expire_leases()?;
        self.read(|c| {
            role_in(c, org_id, &person.user_id)?;
            let found: Option<(String, String)> = c.query_row("SELECT r.org_id, d.user_id FROM runs r JOIN run_leases l ON l.run_id = r.id JOIN org_devices d ON d.id = l.device_id WHERE r.id = ?1", [run_id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(sql::err)?;
            match found {
                Some((org, owner)) if org == org_id && owner == person.user_id => Ok(()),
                Some((org, _)) if org == org_id => Err(OrgError::forbidden("This run belongs to someone else's device")),
                _ => Err(OrgError::not_found("Run")),
            }
        })?;
        let run = self.run(run_id)?;
        if run.status.is_finished() {
            return Err(OrgError::conflict(
                format!(
                    "This run already ended as {}. Stop working on it.",
                    run.status
                ),
                None,
            ));
        }
        Ok(run)
    }

    /// The device began its run. `chat_id` is the transcript on that Mac.
    pub fn start_leased_run(
        &self,
        person: &Person,
        org_id: &str,
        run_id: &Id,
        chat_id: Option<&str>,
    ) -> Result<Run> {
        self.leased_run(person, org_id, run_id)?;
        self.start_run(run_id, chat_id)
    }

    /// Renew a lease. `stop` says the agent or org was paused, or the agent terminated.
    pub fn heartbeat_run(&self, person: &Person, org_id: &str, run_id: &str) -> Result<Heartbeat> {
        let run = self.leased_run(person, org_id, run_id)?;
        let expires = self.now() + Duration::seconds(RUN_LEASE_SECS);
        self.write(|tx, _| {
            tx.execute(
                "UPDATE run_leases SET expires_at = ?2 WHERE run_id = ?1",
                params![run_id, sql::ts(expires)],
            )
            .map_err(sql::err)?;
            let agent = load_agent(tx, &run.agent_id)?;
            let org_paused: bool = tx
                .query_row(
                    "SELECT paused_at IS NOT NULL FROM orgs WHERE id = ?1",
                    [org_id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            Ok(Heartbeat {
                lease_expires_at: expires,
                stop: org_paused
                    || matches!(agent.status, AgentStatus::Paused | AgentStatus::Terminated),
            })
        })
    }

    /// Record what a run spent, while its lease holds. The task and agent come from the run,
    /// not the caller.
    pub fn record_leased_cost(
        &self,
        person: &Person,
        org_id: &str,
        run_id: &Id,
        spend: RunSpend<'_>,
    ) -> Result<()> {
        let run = self.leased_run(person, org_id, run_id)?;
        self.record_cost(
            &Actor::Agent(run.agent_id.clone()),
            NewCost {
                agent_id: run.agent_id,
                run_id: Some(run.id),
                task_id: run.task_id,
                provider: spend.provider.to_string(),
                model: spend.model.to_string(),
                priced: true,
                input_tokens: spend.input_tokens,
                output_tokens: spend.output_tokens,
                cost: spend.cost,
                billing: None,
            },
        )?;
        Ok(())
    }

    /// Post a comment as the run's agent, while its lease holds: the agent's result note or
    /// blocker. The author comes from the run, never from the caller.
    pub fn add_leased_comment(
        &self,
        person: &Person,
        org_id: &str,
        run_id: &Id,
        body: &str,
    ) -> Result<Comment> {
        let run = self.leased_run(person, org_id, run_id)?;
        let task = run
            .task_id
            .clone()
            .ok_or_else(|| OrgError::invalid("This run has no task to comment on"))?;
        self.add_comment(
            &Actor::Agent(run.agent_id.clone()),
            &task,
            body,
            Some(&run.id),
        )
    }

    /// End a run and move its task on, in one transaction. Only `in_review` or `blocked` are
    /// accepted, because an agent can't mark its own work done.
    pub fn finish_leased_run(
        &self,
        person: &Person,
        org_id: &str,
        run_id: &Id,
        end: RunEnd<'_>,
    ) -> Result<Run> {
        if !matches!(
            end.task_status,
            None | Some(TaskStatus::InReview | TaskStatus::Blocked)
        ) {
            return Err(OrgError::invalid(
                "A run can only send its task to review or mark it blocked",
            ));
        }
        let run = self.leased_run(person, org_id, run_id)?;
        // One transaction: no claim can see the task unlocked but still in
        // progress between ending the run and moving its task.
        self.write(|tx, now| {
            let finished = crate::runs::finish_run_in_tx(tx, now, run_id, end.status, end.error)?;
            if let (Some(to), Some(task)) = (end.task_status, &run.task_id) {
                crate::tasks::transition_in_tx(tx, now, &Actor::Agent(run.agent_id.clone()), task, to, None)?;
            }
            Ok(finished)
        })
    }
}
