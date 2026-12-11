//! Goals into plans, the Ask bar and the morning brief, the parts with effects
//! (plan/v2 02-ux, 03-architecture `planner`;
//! `server/src/services/plan-review-context.ts`; features
//! `questions-and-approvals/plan-review`, `tasks/create`). Rules are `org_core::plans`,
//! storage is `org_store::plans`.
//!
//! - **Plan this** gives the goal's owner, or the org's lead, a planning task. Its
//!   `plan_submit` tool puts a validated plan in the Inbox, and nothing starts
//!   until the Board approves that exact revision.
//! - **Ask bar:** `@Name` talks to an agent, `→ Name` creates a task, anything else
//!   goes to the lead as a conversation.
//! - **Brief:** once each local morning, from each tick, only when there's news.

use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};
use org_core::approval_rules::Decision;
use org_core::plans::{brief_due, lead_agent, parse_ask, planner_request, AskIntent, PlanItem};
use org_core::{Actor, Agent, Approval, Id, Money, OrgError, Result, Task, TaskStatus};
use org_store::approvals::Decided;
use org_store::tasks::{title_from_prompt, NewTask};
use serde::Serialize;
use serde_json::{json, Value};

use crate::tools::RunContext;
use crate::{Engine, OrgEvent};

/// Where an Ask bar line went, so the screen can open it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AskOutcome {
    /// A conversation with this agent.
    Chat { agent_id: Id },
    /// A new task.
    Task {
        task_id: Id,
        warning: Option<String>,
    },
}

impl Engine {
    pub(crate) fn lead(&self, org_id: &str) -> Result<Agent> {
        let agents = self.store.agents(org_id)?;
        lead_agent(&agents)
            .cloned()
            .ok_or_else(|| OrgError::invalid("Hire an agent first"))
    }

    /// Give a goal's owner (or the lead) a task to plan it. Returns that task.
    pub fn plan_goal(&self, actor: &Actor, goal_id: &Id) -> Result<Task> {
        self.plan_goal_in(actor, goal_id, None)
    }

    /// [`plan_goal`](Self::plan_goal), with the planning task in a project, so its
    /// workspace is that project's repository.
    pub(crate) fn plan_goal_in(
        &self,
        actor: &Actor,
        goal_id: &Id,
        project_id: Option<Id>,
    ) -> Result<Task> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board can start planning a goal",
            ));
        }
        let goal = self.store.goal(goal_id)?;
        let lead = match &goal.owner_agent_id {
            Some(o) => self.store.agent(o)?,
            None => self.lead(&goal.org_id)?,
        };
        let chain: Vec<String> = self
            .store
            .goal_ancestry(goal_id)?
            .into_iter()
            .filter(|g| g.id != goal.id)
            .map(|g| g.title)
            .collect();
        let task = self.store.start_planning(
            actor,
            goal_id,
            &lead.id,
            planner_request(&goal.title, goal.description.as_deref(), &chain),
            project_id,
            None,
        )?;
        self.emit(OrgEvent::Task(task.id.clone()));
        self.poke();
        Ok(task)
    }

    /// The Board asks the goal's agent to plan a sprint: the planner sees the
    /// window, the sprint goal and the open uncommitted work. Its approved
    /// tasks land in this sprint.
    pub fn plan_sprint(&self, actor: &Actor, sprint_id: &Id) -> Result<Task> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board can plan a sprint with an agent",
            ));
        }
        let sprint = self.store.sprint(sprint_id)?;
        if !matches!(
            sprint.status,
            org_core::SprintStatus::Planned | org_core::SprintStatus::Active
        ) {
            return Err(OrgError::invalid(
                "A sprint that has finished can't be planned again",
            ));
        }
        let goal_id = sprint.goal_id.clone().ok_or_else(|| {
            OrgError::invalid(
                "Link a goal to this sprint before planning it with an agent",
            )
        })?;
        let goal = self.store.goal(&goal_id)?;
        let lead = match &goal.owner_agent_id {
            Some(owner) => self.store.agent(owner)?,
            None => self.lead(&goal.org_id)?,
        };
        let backlog = self.store.tasks(&org_store::tasks::TaskQuery {
            org_id: goal.org_id.clone(),
            sprint_id: Some(None),
            statuses: vec![TaskStatus::Backlog, TaskStatus::Todo],
            limit: Some(60),
            ..Default::default()
        })?;
        let backlog: Vec<(String, String)> = backlog
            .tasks
            .iter()
            .map(|t| (t.identifier.clone(), t.title.clone()))
            .collect();
        let task = self.store.start_planning(
            actor,
            &goal_id,
            &lead.id,
            org_core::sprints::planner_request(&sprint, &goal.title, &backlog),
            None,
            Some(sprint_id),
        )?;
        self.emit(OrgEvent::Task(task.id.clone()));
        self.poke();
        Ok(task)
    }

    /// `plan_submit`: read an agent's plan, naming agents as the team knows them.
    /// A mistake comes back as an error it can fix in the same turn.
    pub(crate) fn tool_plan_submit(
        &self,
        ctx: &RunContext,
        agent: &Agent,
        params: &Value,
    ) -> Result<Value> {
        let task_id = ctx
            .task_id
            .clone()
            .ok_or_else(|| OrgError::invalid("This run has no task"))?;
        let summary = params.get("summary").and_then(Value::as_str).unwrap_or("");
        let team = self.store.agents(&ctx.org_id)?;
        let raw = params
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| OrgError::invalid("`items` is required"))?;
        let mut items = Vec::with_capacity(raw.len());
        for (i, it) in raw.iter().enumerate() {
            let n = i + 1;
            let who = it.get("assignee").and_then(Value::as_str).unwrap_or("");
            let found = team
                .iter()
                .find(|a| a.name.eq_ignore_ascii_case(who) || a.id == who)
                .ok_or_else(|| {
                    OrgError::invalid(format!(
                        "Task {n}: nobody is called `{who}`. Use a name from team_list."
                    ))
                })?;
            items.push(PlanItem {
                title: it
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                description: it
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                assignee_agent_id: found.id.clone(),
                priority: it
                    .get("priority")
                    .and_then(Value::as_str)
                    .and_then(org_core::TaskPriority::parse),
                estimate: it
                    .get("estimate_usd")
                    .and_then(Value::as_f64)
                    .map(|u| Money((u * Money::MICROS_PER_DOLLAR as f64).round() as i64)),
                // Numbered from 1 for the agent, from 0 here. A 0 can't underflow into a valid index.
                depends_on: it
                    .get("depends_on")
                    .and_then(Value::as_array)
                    .map(|d| {
                        d.iter()
                            .filter_map(Value::as_u64)
                            .map(|v| (v as usize).wrapping_sub(1))
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        }
        let a =
            self.store
                .submit_plan(&Actor::Agent(agent.id.clone()), &task_id, summary, items)?;
        self.emit(OrgEvent::Org(ctx.org_id.clone()));
        self.emit(OrgEvent::Task(task_id));
        Ok(
            json!({ "ok": true, "approval": a.id, "next": "The plan is with the Board. End your turn now with a one-line summary." }),
        )
    }

    /// Edit a plan under review.
    pub fn edit_plan(
        &self,
        actor: &Actor,
        approval_id: &Id,
        items: Vec<PlanItem>,
        expected_revision: i64,
    ) -> Result<Approval> {
        let a = self
            .store
            .edit_plan(actor, approval_id, items, expected_revision)?;
        self.emit(OrgEvent::Org(a.org_id.clone()));
        Ok(a)
    }

    /// Approve or reject the plan revision that was read. Approving creates its
    /// tasks and starts them; either way the planning worktree goes away.
    pub async fn decide_plan(
        &self,
        actor: &Actor,
        approval_id: &Id,
        decision: Decision,
        note: Option<&str>,
        expected_revision: i64,
    ) -> Result<Decided> {
        let decided =
            self.store
                .decide_plan(actor, approval_id, decision, note, expected_revision)?;
        if decided.applied {
            if let Some(task_id) = &decided.approval.task_id {
                self.close_planning_workspace(task_id).await?;
                self.emit(OrgEvent::Task(task_id.clone()));
            }
            self.emit(OrgEvent::Org(decided.approval.org_id.clone()));
            self.poke();
        }
        Ok(decided)
    }

    async fn close_planning_workspace(&self, task_id: &Id) -> Result<()> {
        // A planner changes nothing worth keeping. A turn still going keeps its folder.
        let task = self.store.task(task_id)?;
        if self.store.task_queue(task_id)?.live_run_id.is_some() {
            return Ok(());
        }
        if let Some(dir) = task.worktree_path.as_deref() {
            if let Err(e) = self
                .workspaces
                .discard(self.repo_for(&task)?.as_deref(), std::path::Path::new(dir))
            {
                tracing::warn!(target: "kite::org", "couldn't remove {}'s workspace: {e}", task.identifier);
            }
            self.store.update_task(
                &Actor::System,
                task_id,
                org_store::tasks::TaskPatch {
                    worktree_path: Some(None),
                    ..Default::default()
                },
            )?;
        }
        Ok(())
    }

    /// Ask the planner to rework its plan; it picks the task up again with your note.
    pub fn request_plan_changes(
        &self,
        actor: &Actor,
        approval_id: &Id,
        note: &str,
    ) -> Result<Approval> {
        let a = self.store.request_plan_changes(actor, approval_id, note)?;
        self.emit(OrgEvent::Org(a.org_id.clone()));
        if let Some(t) = &a.task_id {
            self.emit(OrgEvent::Task(t.clone()));
        }
        self.poke();
        Ok(a)
    }

    /// Run one Ask bar line.
    pub async fn ask(&self, actor: &Actor, org_id: &Id, input: &str) -> Result<AskOutcome> {
        let agents: Vec<(Id, String)> = self
            .store
            .agents(org_id)?
            .into_iter()
            .map(|a| (a.id, a.name))
            .collect();
        match parse_ask(input, &agents)? {
            AskIntent::Chat { agent_id, text } => {
                self.chat_send(actor, &agent_id, &text).await?;
                Ok(AskOutcome::Chat { agent_id })
            }
            AskIntent::AskLead { text } => {
                // "Ask anyone" goes to the person's primary agent when they chose one, else the lead.
                // With the decision model on, it picks who answers; any failure falls back to the lead.
                let lead = match self.store.primary_agent(actor, org_id)? {
                    Some(id) => self.store.agent(&id)?,
                    None => match self.decide_route(org_id, &text).await? {
                        Some(id) => self.store.agent(&id)?,
                        None => self.lead(org_id)?,
                    },
                };
                self.chat_send(actor, &lead.id, &text).await?;
                Ok(AskOutcome::Chat { agent_id: lead.id })
            }
            AskIntent::Task { agent_id, text } => {
                let created = self.store.create_task(
                    actor,
                    NewTask {
                        org_id: org_id.clone(),
                        title: title_from_prompt(&text),
                        description: Some(text),
                        assignee_agent_id: Some(agent_id),
                        ..Default::default()
                    },
                )?;
                self.emit(OrgEvent::Task(created.task.id.clone()));
                self.poke();
                Ok(AskOutcome::Task {
                    task_id: created.task.id,
                    warning: created.warning,
                })
            }
        }
    }

    /// Send any morning briefs due at this local time. Quiet days send nothing.
    pub fn send_briefs_at<Tz: TimeZone>(&self, now: DateTime<Tz>) -> Result<()> {
        let today =
            chrono::NaiveDate::from_ymd_opt(now.year(), now.month(), now.day()).unwrap_or_default();
        for org in self.store.orgs()? {
            if org.archived_at.is_some() {
                continue;
            }
            let last = self.store.last_brief_at(&org.id)?;
            let last_day = last.map(|l| l.with_timezone(&now.timezone()).date_naive());
            let settings = self.store.brief_settings(&org.id)?;
            if !brief_due(&settings, last_day, today, now.hour()) {
                continue;
            }
            let since = last
                .unwrap_or_else(|| now.with_timezone(&chrono::Utc) - chrono::Duration::hours(24));
            let brief = self.store.brief(&org.id, since)?;
            if !brief.quiet {
                self.store.record_brief(&org.id, &brief)?;
                self.emit(OrgEvent::Org(org.id.clone()));
            }
        }
        Ok(())
    }

    pub(crate) fn send_due_briefs(&self) {
        if let Err(e) = self.send_briefs_at(Local::now()) {
            tracing::warn!(target: "kite::org", "couldn't send the brief: {e}");
        }
    }

    /// Where a planning task's turn stops: waiting on its plan, or back to work if
    /// the Board has already asked for changes. `true` when this applied.
    pub(crate) fn park_planning_task(&self, me: &Actor, task: &Task) -> Result<bool> {
        let Some(plan) = self.store.open_plan(&task.id)? else {
            return Ok(false);
        };
        self.store
            .transition_task(me, &task.id, TaskStatus::Blocked, None)?;
        if plan.status == org_core::ApprovalStatus::RevisionRequested {
            self.store
                .transition_task(&Actor::System, &task.id, TaskStatus::Todo, None)?;
        }
        Ok(true)
    }
}
