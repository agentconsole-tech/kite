//! The first run, from an empty app to a plan in the Inbox (plan/v2 02-ux §2.4, 01-product
//! §1.5; features `onboarding/*`).
//!
//! Each step does real work, and can be redone or skipped: the company is created once,
//! a retried hire skips who already exists, and the position is saved after every step.
//! **Start** resumes only the agents marked to start first. The rest wait, so the first
//! run can't quietly spend more than the Board expects.
//!
//! **The first win** (gap analysis 17): right after the team is hired, the Board can
//! give the lead one safe task, "Audit this repo for 3 quick wins". It always runs in
//! Shadow (`org_core::first_run::run_autonomy`), so it reads and proposes and changes
//! nothing. The lead is resumed only for it and paused again once the result is in,
//! unless the Board pressed **Start** meanwhile. The result is an ordinary result to
//! review, so it lands in the Board's Inbox, usually before first run ends.

use org_core::first_run::{
    first_win_request, propose_staff, suggested_goal, FirstRunStep, FirstWinPhase, PartInfo,
    StarterAgent, FIRST_WIN_TITLE,
};
use org_core::{
    Actor, AgentStatus, BudgetScope, GoalLevel, Id, Money, OrgError, Result, Task,
    TaskOrigin, TaskPriority, TaskStatus, Timestamp,
};
use org_store::first_wins::FirstWin;
use org_store::runs::RunQuery;
use org_store::tasks::NewTask;
use org_store::agents::NewAgent;
use org_store::budgets::BudgetInput;
use org_store::environments::BindTarget;
use org_store::first_run::FirstRunState;
use org_store::orgs::NewOrg;
use org_store::work::NewGoal;
use serde::Serialize;

use crate::{Engine, OrgEvent};

/// What the staffing and goal steps start from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstRunProposal {
    pub agents: Vec<StarterAgent>,
    /// `Fix 3 security findings`, when Guard found something.
    pub goal: Option<String>,
}

/// Most characters of the first win's result shown on the first-run card.
const FIRST_WIN_PREVIEW_CHARS: usize = 900;

/// Why the lead is paused again after the first win.
const FIRST_WIN_PAUSE_REASON: &str = "Paused again after the first win";

/// The first win as the first run's card draws it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstWinView {
    pub phase: FirstWinPhase,
    /// "Audit this repo for 3 quick wins".
    pub title: String,
    /// Who does it (the lead), when there is one.
    pub agent_name: Option<String>,
    /// One sentence for the card, worded for this phase.
    pub note: String,
    pub task_id: Option<Id>,
    pub identifier: Option<String>,
    /// When the run started, for a live timer.
    pub started_at: Option<Timestamp>,
    /// The start of the agent's result (cut to a preview), once ready.
    pub preview: Option<String>,
    /// The result was cut for the preview.
    pub preview_cut: bool,
    /// What one run usually costs this agent (an estimate).
    pub estimate: Money,
}

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden("Only the Board sets up a company"))
    }
}

impl Engine {
    /// The wizard's position, or `None` when there's nothing to resume. No company at
    /// all always means a first run, even if an earlier one was finished.
    pub fn first_run_state(&self) -> Result<Option<FirstRunState>> {
        let saved = self.store.first_run()?;
        if self.store.orgs()?.is_empty() {
            return Ok(Some(FirstRunState {
                step: saved.as_ref().map_or(FirstRunStep::Welcome, |s| {
                    if s.step == FirstRunStep::Done {
                        FirstRunStep::Welcome
                    } else {
                        s.step
                    }
                }),
                org_id: None,
                repo_path: saved.as_ref().and_then(|s| s.repo_path.clone()),
                hired: false,
                team: saved.map(|s| s.team).unwrap_or_default(),
            }));
        }
        Ok(saved.filter(|s| s.step != FirstRunStep::Done))
    }

    /// Start setting up another company.
    pub fn first_run_begin(&self, actor: &Actor) -> Result<FirstRunState> {
        board_only(actor)?;
        let s = FirstRunState {
            step: FirstRunStep::Repo,
            org_id: None,
            repo_path: None,
            hired: false,
            team: Vec::new(),
        };
        self.store.save_first_run(&s)?;
        Ok(s)
    }

    /// Back (`forward = false`) or on, which is also how a step is skipped.
    pub fn first_run_move(&self, actor: &Actor, forward: bool) -> Result<FirstRunState> {
        board_only(actor)?;
        let mut s = self.first_run_state()?.unwrap_or(FirstRunState {
            step: FirstRunStep::Done,
            org_id: None,
            repo_path: None,
            hired: false,
            team: Vec::new(),
        });
        let has_repo = s.repo_path.is_some();
        let next = if forward {
            s.step.next(has_repo)
        } else {
            s.step.back(has_repo)
        };
        // Past choosing a repo needs a company; everything after this acts on it.
        if forward && s.step == FirstRunStep::Repo && s.org_id.is_none() {
            return Err(OrgError::invalid("Name your company first"));
        }
        s.step = next;
        self.store.save_first_run(&s)?;
        Ok(s)
    }

    /// Create the company, once. Going back and continuing keeps the same one.
    pub fn first_run_create_org(
        &self,
        actor: &Actor,
        name: &str,
        repo_path: Option<String>,
    ) -> Result<FirstRunState> {
        board_only(actor)?;
        let mut s = self.first_run_state()?.unwrap_or(FirstRunState {
            step: FirstRunStep::Repo,
            org_id: None,
            repo_path: None,
            hired: false,
            team: Vec::new(),
        });
        if s.org_id.is_none() {
            let org = self.store.create_org(
                actor,
                NewOrg {
                    name: name.trim().to_string(),
                    repo_path: repo_path.clone(),
                    ..Default::default()
                },
            )?;
            self.emit(OrgEvent::Org(org.id.clone()));
            s.org_id = Some(org.id);
            s.repo_path = repo_path;
        }
        s.step = FirstRunStep::Repo.next(s.repo_path.is_some());
        self.store.save_first_run(&s)?;
        Ok(s)
    }

    /// Who to hire and what to do first, from what the scan found.
    pub fn first_run_proposal(&self, org_id: &Id) -> Result<FirstRunProposal> {
        let view = self.map_view(org_id)?;
        let kind = |k: agent_map::NodeKind| match k {
            agent_map::NodeKind::Service => "service",
            agent_map::NodeKind::Store => "store",
            agent_map::NodeKind::Vendor => "vendor",
        };
        let parts: Vec<PartInfo> = view
            .nodes
            .iter()
            .map(|n| PartInfo {
                id: n.node.id.clone(),
                kind: kind(n.node.kind).to_string(),
            })
            .collect();
        let d = self.store.dashboard(org_id)?;
        Ok(FirstRunProposal {
            agents: propose_staff(!view.repos.is_empty(), &parts),
            goal: suggested_goal(d.red_findings, d.amber_findings),
        })
    }

    /// Remember the team as edited (harness, model, account, environment) without
    /// hiring it, so Back or a reload doesn't lose the Board's choices.
    pub fn first_run_save_team(
        &self,
        actor: &Actor,
        org_id: &Id,
        team: &[StarterAgent],
    ) -> Result<FirstRunState> {
        board_only(actor)?;
        let mut s = self.first_run_state()?.unwrap_or(FirstRunState {
            step: FirstRunStep::Staff,
            org_id: Some(org_id.clone()),
            repo_path: self.store.org(org_id)?.repo_path,
            hired: false,
            team: Vec::new(),
        });
        s.team = team.to_vec();
        self.store.save_first_run(&s)?;
        Ok(s)
    }

    /// Hire the team as edited: paused, reporting to the lead, owning their parts, with
    /// budgets. Safe to retry: someone already hired under that name is kept.
    pub fn first_run_hire(
        &self,
        actor: &Actor,
        org_id: &Id,
        team: &[StarterAgent],
    ) -> Result<FirstRunState> {
        board_only(actor)?;
        if team.iter().filter(|a| a.lead).count() != 1 {
            return Err(OrgError::invalid("A team needs exactly one lead"));
        }
        if team.iter().any(|a| a.name.trim().is_empty()) {
            return Err(OrgError::invalid("Every agent needs a name"));
        }
        let repo = self.store.org(org_id)?.repo_path;
        let existing = self.store.agents(org_id)?;
        let hire = |a: &StarterAgent, reports_to: Option<Id>| -> Result<Id> {
            if let Some(found) = existing
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(a.name.trim()))
            {
                return Ok(found.id.clone());
            }
            let id = self
                .store
                .hire_agent(
                    actor,
                    NewAgent {
                        org_id: org_id.clone(),
                        name: a.name.trim().to_string(),
                        role: a.role,
                        title: Some(a.title.clone()),
                        icon: None,
                        reports_to,
                        capabilities: None,
                        provider: if a.provider.trim().is_empty() {
                            "claude".into()
                        } else {
                            a.provider.clone()
                        },
                        account_id: a.account_id.clone(),
                        model: a.model.clone(),
                        effort: None,
                        instructions: a.instructions.clone(),
                        autonomy: None,
                        built_in: a.lead,
                    },
                )?
                .agent
                .id;
            self.store.set_budget(
                actor,
                org_id,
                BudgetScope::Agent,
                &id,
                BudgetInput {
                    amount: a.monthly_budget,
                    warn_percent: None,
                    hard_stop: None,
                },
            )?;
            if let Some(env) = &a.environment_id {
                self.assign_environment(actor, BindTarget::Agent, &id, Some(env))?;
            }
            if let Some(r) = &repo {
                for node in &a.owns {
                    self.store
                        .set_map_owner(actor, org_id, r, node, Some(&id))?;
                }
            }
            Ok(id)
        };
        let lead = team
            .iter()
            .find(|a| a.lead)
            .ok_or_else(|| OrgError::invalid("A team needs a lead"))?;
        let lead_id = hire(lead, None)?;
        for a in team.iter().filter(|a| !a.lead) {
            hire(a, Some(lead_id.clone()))?;
        }
        let mut s = self.first_run_state()?.unwrap_or(FirstRunState {
            step: FirstRunStep::Staff,
            org_id: Some(org_id.clone()),
            repo_path: repo,
            hired: false,
            team: Vec::new(),
        });
        s.hired = true;
        s.team = team.to_vec();
        s.step = FirstRunStep::Goal;
        self.store.save_first_run(&s)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(s)
    }

    /// Start: the first goal goes to the lead to plan, and only the agents marked to
    /// start first are resumed. If it's the goal Guard suggested, it takes on those
    /// findings, so Guard doesn't also start its own task for each.
    pub fn first_run_start(
        &self,
        actor: &Actor,
        org_id: &Id,
        goal_title: &str,
        start_first: &[String],
    ) -> Result<Task> {
        board_only(actor)?;
        let title = goal_title.trim();
        if title.is_empty() {
            return Err(OrgError::invalid("Say what your team should do first"));
        }
        let d = self.store.dashboard(org_id)?;
        let from_guard = suggested_goal(d.red_findings, d.amber_findings).as_deref() == Some(title);
        let findings: Vec<_> = if from_guard {
            let want_red = d.red_findings > 0;
            self.store
                .findings(org_id)?
                .into_iter()
                .filter(|f| {
                    f.status == org_core::guard::FindingStatus::Open
                        && (!want_red || f.severity == org_core::guard::FindingSeverity::Red)
                })
                .collect()
        } else {
            Vec::new()
        };
        let description = (!findings.is_empty()).then(|| {
            findings
                .iter()
                .map(|f| format!("- {} ({}, line {}): {}", f.title, f.file, f.line, f.detail))
                .collect::<Vec<_>>()
                .join("\n")
        });
        let agents = self.store.agents(org_id)?;
        let lead = org_core::plans::lead_agent(&agents)
            .ok_or_else(|| OrgError::invalid("Hire your team first"))?
            .clone();
        let goal = self.store.create_goal(
            actor,
            NewGoal {
                org_id: org_id.clone(),
                title: title.to_string(),
                description,
                level: GoalLevel::Company,
                parent_id: None,
                owner_agent_id: Some(lead.id.clone()),
                due_date: None,
            },
        )?;
        let ids: Vec<Id> = findings.iter().map(|f| f.id.clone()).collect();
        self.store.claim_findings(&ids, &goal.id)?;
        for a in agents.iter().filter(|a| {
            a.status == org_core::AgentStatus::Paused
                && (a.id == lead.id || start_first.iter().any(|n| n.eq_ignore_ascii_case(&a.name)))
        }) {
            self.store.resume_agent(actor, &a.id)?;
            self.emit(OrgEvent::Agent(a.id.clone()));
        }
        // The team is started now: a first win's lead stays resumed after it.
        self.store.keep_first_win_agent(org_id)?;
        let task = self.plan_goal(actor, &goal.id)?;
        if let Some(mut s) = self.store.first_run()? {
            s.step = FirstRunStep::Done;
            self.store.save_first_run(&s)?;
        }
        Ok(task)
    }

    /// The first win's state for the first-run card: why it can't run, a proposal,
    /// the live run, or the result's preview.
    pub fn first_win_view(&self, org_id: &Id) -> Result<FirstWinView> {
        let agents = self.store.agents(org_id)?;
        let lead = org_core::plans::lead_agent(&agents).cloned();
        let estimate = match &lead {
            Some(a) => self.store.estimate_run_cost(&a.id, 10, self.config.default_estimate)?,
            None => self.config.default_estimate,
        };
        let mut view = FirstWinView {
            phase: FirstWinPhase::Proposed,
            title: FIRST_WIN_TITLE.to_string(),
            agent_name: lead.as_ref().map(|a| a.name.clone()),
            note: String::new(),
            task_id: None,
            identifier: None,
            started_at: None,
            preview: None,
            preview_cut: false,
            estimate,
        };
        let record = self.store.first_win(org_id)?;
        let task = record.as_ref().map(|w| self.store.task(&w.task_id)).transpose()?;
        let Some(task) = task else {
            let unavailable = if self.org_repos(org_id)?.is_empty() {
                Some("Connect a repository to get a first win: there's no code to read yet.")
            } else if lead.is_none() {
                Some("Hire your team to get a first win.")
            } else {
                None
            };
            match unavailable {
                Some(why) => {
                    view.phase = FirstWinPhase::Unavailable;
                    view.note = why.to_string();
                }
                None => {
                    let who = view.agent_name.as_deref().unwrap_or("Your lead");
                    view.note = format!(
                        "{who} reads your code in Shadow mode, so nothing changes, and lists 3 quick wins. About {estimate}; the result lands in your Inbox."
                    );
                }
            }
            return Ok(view);
        };
        let who = agents
            .iter()
            .find(|a| Some(&a.id) == task.assignee_agent_id.as_ref())
            .map(|a| a.name.clone())
            .or(view.agent_name.clone())
            .unwrap_or_else(|| "Your lead".into());
        view.agent_name = Some(who.clone());
        view.task_id = Some(task.id.clone());
        view.identifier = Some(task.identifier.clone());
        let runs = self.store.runs(&RunQuery {
            org_id: org_id.clone(),
            task_id: Some(task.id.clone()),
            limit: Some(1),
            ..Default::default()
        })?;
        let last_run = runs.first();
        view.started_at = last_run.and_then(|r| r.started_at);
        let escalated = self
            .store
            .open_recovery(&task.id)?
            .is_some_and(|r| r.status == "needs_board");
        match task.status {
            TaskStatus::InReview | TaskStatus::Done | TaskStatus::Blocked => {
                view.phase = FirstWinPhase::Ready;
                let body = self
                    .store
                    .comments(&task.id)?
                    .into_iter()
                    .rev()
                    .find(|c| matches!(c.author, Actor::Agent(_)))
                    .map(|c| c.body);
                if let Some(body) = body {
                    let cut = body.chars().count() > FIRST_WIN_PREVIEW_CHARS;
                    view.preview = Some(if cut { body.chars().take(FIRST_WIN_PREVIEW_CHARS).collect::<String>() + "…" } else { body });
                    view.preview_cut = cut;
                }
                view.note = if task.status == TaskStatus::Blocked {
                    format!("{who} got stuck and said why. It's in your Inbox.")
                } else {
                    format!("{who}'s 3 quick wins are in your Inbox.")
                };
            }
            TaskStatus::Cancelled => {
                view.phase = FirstWinPhase::Failed;
                view.note = "The first win was cancelled. You can start it again.".into();
            }
            _ if escalated => {
                view.phase = FirstWinPhase::Failed;
                view.note = format!("{who} couldn't finish it. Your Inbox says why; you can start it again.");
            }
            _ => {
                view.phase = FirstWinPhase::Running;
                view.note = if view.started_at.is_some() {
                    format!("{who} is reading your code. You can keep going: the result lands in your Inbox.")
                } else {
                    format!("{who} is about to start.")
                };
            }
        }
        Ok(view)
    }

    /// Start the first win (Board only): one Shadow task for the lead to audit the
    /// company's repository. A paused lead is resumed just for it. Starting again is
    /// allowed only after one was cancelled or escalated; otherwise this returns the
    /// one already there.
    pub fn first_run_first_win(&self, actor: &Actor, org_id: &Id) -> Result<FirstWinView> {
        board_only(actor)?;
        let current = self.first_win_view(org_id)?;
        match current.phase {
            FirstWinPhase::Running | FirstWinPhase::Ready => return Ok(current),
            FirstWinPhase::Unavailable => return Err(OrgError::invalid(current.note)),
            FirstWinPhase::Proposed | FirstWinPhase::Failed => {}
        }
        let repo = self
            .org_repos(org_id)?
            .into_iter()
            .next()
            .ok_or_else(|| OrgError::invalid("Connect a repository first"))?;
        let agents = self.store.agents(org_id)?;
        let lead = org_core::plans::lead_agent(&agents)
            .ok_or_else(|| OrgError::invalid("Hire your team first"))?
            .clone();
        if lead.status == AgentStatus::Error {
            return Err(OrgError::invalid(format!(
                "{} needs attention before it can run: check its last run in Agents.",
                lead.name
            )));
        }
        let findings: Vec<String> = self
            .store
            .findings(org_id)?
            .into_iter()
            .filter(|f| f.status == org_core::guard::FindingStatus::Open)
            .map(|f| format!("- {} ({}:{}): {}", f.title, f.file, f.line, f.detail))
            .collect();
        let request = first_win_request(&crate::map_builds::repo_name(&repo), &self.scan_lines(org_id, &repo), &findings);
        let previous = self.store.first_win(org_id)?;
        let created = self.store.create_task(
            actor,
            NewTask {
                org_id: org_id.clone(),
                title: FIRST_WIN_TITLE.to_string(),
                description: Some(request),
                project_id: self.project_for_repo(org_id, &repo)?,
                priority: Some(TaskPriority::Critical),
                assignee_agent_id: Some(lead.id.clone()),
                origin: Some(TaskOrigin::FirstWin),
                // One per attempt: a retry after a failure is a new task.
                idempotency_key: Some(format!(
                    "first-win:{org_id}:{}",
                    previous.as_ref().map_or("1", |w| w.task_id.as_str())
                )),
                ..Default::default()
            },
        )?;
        let resumed = lead.status == AgentStatus::Paused;
        if resumed {
            self.store.resume_agent(actor, &lead.id)?;
            self.emit(OrgEvent::Agent(lead.id.clone()));
        }
        self.store.save_first_win(&FirstWin {
            org_id: org_id.clone(),
            task_id: created.task.id.clone(),
            agent_id: lead.id.clone(),
            // A retry keeps the promise of the first attempt.
            resumed_agent: resumed || previous.as_ref().is_some_and(|w| w.resumed_agent),
            keep_running: previous.as_ref().is_some_and(|w| w.keep_running),
        })?;
        self.emit(OrgEvent::Task(created.task.id));
        self.emit(OrgEvent::Org(org_id.clone()));
        self.poke();
        self.first_win_view(org_id)
    }

    /// Pause again every first-win agent whose task stopped without a turn ending
    /// (the Board cancelled it, say). Runs on each tick; quiet when there's none.
    pub(crate) fn settle_first_wins(&self) {
        let due = match self.store.first_wins_to_settle() {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(target: "kite::org", "couldn't read first wins: {e}");
                return;
            }
        };
        for win in due {
            if let Ok(task) = self.store.task(&win.task_id) {
                if let Err(e) = self.after_first_win(&task) {
                    tracing::warn!(target: "kite::org", "couldn't settle the first win: {e}");
                }
            }
        }
    }

    /// After a first-win turn: once its task reached a stopping point (a result,
    /// blocked or cancelled), pause the lead again if Kite resumed it only for this
    /// and the Board hasn't started the team since.
    pub(crate) fn after_first_win(&self, task: &Task) -> Result<()> {
        let Some(win) = self.store.first_win_for_task(&task.id)? else {
            return Ok(());
        };
        let now = self.store.task(&task.id)?;
        let settled = matches!(
            now.status,
            TaskStatus::InReview | TaskStatus::Done | TaskStatus::Blocked | TaskStatus::Cancelled
        );
        if settled && win.resumed_agent && !win.keep_running {
            self.store.pause_agent(&Actor::System, &win.agent_id, Some(FIRST_WIN_PAUSE_REASON))?;
            self.store.first_win_settled(&win.org_id)?;
            self.emit(OrgEvent::Agent(win.agent_id.clone()));
        }
        Ok(())
    }
}
