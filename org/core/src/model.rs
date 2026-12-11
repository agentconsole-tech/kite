//! Records and enums shared by every org crate. Field names follow
//! the stored schema (`packages/db/src/schema/*.ts`) with Kite's naming:
//! company → **Org**, issue → **Task**, heartbeat run → **Run**,
//! activity log → **Ledger**. Everything serialises camelCase and is ready
//! to render, so the app never reshapes it.
//!
//! IDs are UUID strings. Times are UTC. Money is [`Money`] (micro-dollars).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::money::Money;

/// Record ids: UUID text.
pub type Id = String;
/// Every time is UTC.
pub type Timestamp = DateTime<Utc>;

// ─── Enums ───────────────────────────────────────────────────────────────────

str_enum! {
    /// Agent lifecycle (`AGENT_STATUSES`; its legacy `active` maps to `Idle`).
    AgentStatus {
        PendingApproval => "pending_approval",
        Idle => "idle",
        Running => "running",
        Paused => "paused",
        Error => "error",
        Terminated => "terminated",
    }
}

str_enum! {
    /// Role templates (`AGENT_ROLES`).
    AgentRole {
        Ceo => "ceo",
        Cto => "cto",
        Cmo => "cmo",
        Cfo => "cfo",
        Security => "security",
        Engineer => "engineer",
        Designer => "designer",
        Pm => "pm",
        Qa => "qa",
        Devops => "devops",
        Researcher => "researcher",
        General => "general",
    }
}

str_enum! {
    /// Task status machine (`ISSUE_STATUSES`, SPEC-implementation §8.2).
    TaskStatus {
        Backlog => "backlog",
        Todo => "todo",
        InProgress => "in_progress",
        InReview => "in_review",
        Blocked => "blocked",
        Done => "done",
        Cancelled => "cancelled",
    }
}

impl TaskStatus {
    /// `done` and `cancelled` never change again.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled)
    }
}

str_enum! {
    TaskPriority { Critical => "critical", High => "high", Medium => "medium", Low => "low" }
}

str_enum! {
    /// Who may sign off work that is `in_review` (`ISSUE_REVIEW_POLICIES`).
    ReviewPolicy { Anyone => "anyone", NotCreator => "not_creator", HumanOnly => "human_only" }
}

str_enum! {
    /// How a task came to exist (`origin_kind`, plus Kite's map sources).
    TaskOrigin {
        Manual => "manual",
        Plan => "plan",
        Routine => "routine",
        Agent => "agent",
        Finding => "finding",
        Drift => "drift",
        Flow => "flow",
        /// A standing conversation with an agent, hidden from task lists.
        Conversation => "conversation",
        /// Turning a goal into a plan for the Board.
        Planning => "planning",
        /// Refreshing a status card, hidden from task lists.
        StatusCard => "status_card",
        /// A bounded Skill Studio test run, hidden from task lists.
        SkillTest => "skill_test",
        /// An agent drawing a repository's system design or a service's data flow, hidden from task lists.
        MapBuild => "map_build",
        /// The first run's safe first task ("Audit this repo for 3 quick
        /// wins"): a visible task whose run is always Shadow (`first_run::FIRST_WIN_TITLE`).
        FirstWin => "first_win",
    }
}

str_enum! {
    GoalLevel { Company => "company", Team => "team", Agent => "agent", Task => "task" }
}

str_enum! {
    GoalStatus { Planned => "planned", Active => "active", Achieved => "achieved", Cancelled => "cancelled" }
}

str_enum! {
    ProjectStatus {
        Backlog => "backlog",
        Planned => "planned",
        InProgress => "in_progress",
        Completed => "completed",
        Cancelled => "cancelled",
    }
}

str_enum! {
    /// A sprint's life. Only one sprint per company may be `active`.
    SprintStatus {
        Planned => "planned",
        Active => "active",
        Completed => "completed",
        Cancelled => "cancelled",
    }
}

str_enum! {
    /// Board decisions (`APPROVAL_TYPES`, plus Kite's policy-gate kinds).
    ApprovalType {
        HireAgent => "hire_agent",
        ApproveCeoStrategy => "approve_ceo_strategy",
        BudgetOverrideRequired => "budget_override_required",
        RequestBoardApproval => "request_board_approval",
        /// A plan from a run, shown with its ghost diff when it changes the map.
        Plan => "plan",
        /// A tool call stopped by the policy gate.
        ToolCall => "tool_call",
    }
}

str_enum! {
    ApprovalStatus {
        Pending => "pending",
        RevisionRequested => "revision_requested",
        Approved => "approved",
        Rejected => "rejected",
        Cancelled => "cancelled",
    }
}

str_enum! {
    /// Run status (the `heartbeat_runs.status` shape).
    RunStatus {
        Queued => "queued",
        Running => "running",
        Succeeded => "succeeded",
        Failed => "failed",
        Cancelled => "cancelled",
        TimedOut => "timed_out",
    }
}

impl RunStatus {
    /// No longer queued or running.
    pub fn is_finished(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

str_enum! {
    RunSource { Scheduler => "scheduler", Manual => "manual", Callback => "callback", Routine => "routine" }
}

str_enum! {
    /// Budget scope (the `budget_policies.scope_type` shape).
    BudgetScope { Org => "org", Project => "project", Agent => "agent" }
}

str_enum! {
    BudgetThreshold { Warn => "warn", HardStop => "hard_stop" }
}

str_enum! {
    IncidentStatus { Open => "open", Resolved => "resolved" }
}

// ─── Actor ───────────────────────────────────────────────────────────────────

/// Who did something. Every Ledger entry carries one
/// (`actor_type` + `actor_id`: `user | agent | system`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", content = "id", rename_all = "camelCase")]
pub enum Actor {
    /// The human with final authority (the signed-in user).
    Board(Id),
    Agent(Id),
    System,
}

impl Actor {
    /// The Board (a person), as opposed to an agent or Kite itself.
    pub fn is_human(&self) -> bool {
        matches!(self, Actor::Board(_))
    }
    /// `board` | `agent` | `system`, as stored in `…_type` columns.
    pub fn type_str(&self) -> &'static str {
        match self {
            Actor::Board(_) => "board",
            Actor::Agent(_) => "agent",
            Actor::System => "system",
        }
    }
    /// The id stored in `…_id` columns (`system` for Kite).
    pub fn id_str(&self) -> &str {
        match self {
            Actor::Board(id) | Actor::Agent(id) => id,
            Actor::System => "system",
        }
    }
}

// ─── Records ─────────────────────────────────────────────────────────────────

/// A company (the `companies` shape): its own agents, tasks, budget and task prefix.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Org {
    pub id: Id,
    pub name: String,
    pub description: Option<String>,
    /// Task identifier prefix, e.g. `KIT` → `KIT-42`. Unique across orgs.
    pub task_prefix: String,
    pub task_counter: i64,
    pub repo_path: Option<String>,
    pub require_board_approval_for_new_agents: bool,
    pub paused_at: Option<Timestamp>,
    pub archived_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// An AI employee: role, reporting line, CLI and model, instructions, autonomy and status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    pub role: AgentRole,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub status: AgentStatus,
    /// `None` = reports to the Board.
    pub reports_to: Option<Id>,
    /// "When I'm relevant": a short description other agents read.
    pub capabilities: Option<String>,
    /// Provider id in `agent-providers` (e.g. `claude`).
    pub provider: String,
    /// Account in `agent-store`; `None` = the responsible user's default.
    pub account_id: Option<Id>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub instructions: String,
    /// Kite autonomy level 0–3 (plan/v2 01-product §1.4).
    pub autonomy: u8,
    pub built_in: bool,
    pub pause_reason: Option<String>,
    pub paused_at: Option<Timestamp>,
    pub error_reason: Option<String>,
    pub last_run_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A goal in the org's hierarchy; tasks and projects link to it for "why".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    pub id: Id,
    pub org_id: Id,
    pub title: String,
    pub description: Option<String>,
    pub level: GoalLevel,
    pub status: GoalStatus,
    pub parent_id: Option<Id>,
    pub owner_agent_id: Option<Id>,
    pub due_date: Option<chrono::NaiveDate>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A group of tasks with shared instructions and, optionally, its own repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: Id,
    pub org_id: Id,
    pub goal_id: Option<Id>,
    pub name: String,
    pub description: Option<String>,
    pub status: ProjectStatus,
    pub lead_agent_id: Option<Id>,
    pub repo_path: Option<String>,
    pub instructions: Option<String>,
    pub target_date: Option<chrono::NaiveDate>,
    pub paused_at: Option<Timestamp>,
    pub archived_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A time-boxed commitment: a set of tasks, a goal and an optional spend cap.
/// Planning only — membership never changes a task's status or starts a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sprint {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    /// The Board's words for what this sprint is for.
    pub goal: Option<String>,
    /// The goal tree entry this sprint serves, when it was linked.
    pub goal_id: Option<Id>,
    pub status: SprintStatus,
    /// First day, inclusive.
    pub starts_on: chrono::NaiveDate,
    /// Last day, inclusive.
    pub ends_on: chrono::NaiveDate,
    /// What the Board expects to spend, in micro-dollars. `None` = no cap.
    pub spend_cap: Option<Money>,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub cancelled_at: Option<Timestamp>,
    /// Counts frozen when the Board closed the sprint, before carry-over moved
    /// unfinished tasks. `None` until then.
    pub result_total: Option<i64>,
    pub result_done: Option<i64>,
    pub result_cancelled: Option<i64>,
    pub result_carried: Option<i64>,
    pub result_spend: Option<Money>,
    pub created_by: Actor,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A unit of work (the `issues` shape), with its status machine, assignee and execution lock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: Id,
    pub org_id: Id,
    /// `KIT-42`.
    pub identifier: String,
    pub number: i64,
    pub project_id: Option<Id>,
    pub goal_id: Option<Id>,
    /// The sprint this task is committed to, if any (planning only).
    pub sprint_id: Option<Id>,
    pub parent_id: Option<Id>,
    pub title: String,
    pub description: Option<String>,
    pub status: TaskStatus,
    /// Bumped on every status change; writers pass the version they read
    /// so a stale write is rejected (the `status_version` guard).
    pub status_version: i64,
    pub priority: TaskPriority,
    pub review_policy: Option<ReviewPolicy>,
    pub assignee_agent_id: Option<Id>,
    /// `me` (the Board) or a human teammate later.
    pub assignee_user_id: Option<Id>,
    pub created_by: Actor,
    pub origin: TaskOrigin,
    /// Delegation hops from the original request (the `request_depth` field).
    pub request_depth: i64,
    /// Cost attribution upstream (the `billing_code` field).
    pub billing_code: Option<String>,
    /// Run holding the atomic checkout.
    pub checkout_run_id: Option<Id>,
    pub execution_run_id: Option<Id>,
    pub execution_locked_at: Option<Timestamp>,
    /// Kite: git worktree path for coding work.
    pub worktree_path: Option<String>,
    pub started_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub cancelled_at: Option<Timestamp>,
    /// Set on a standing conversation: the agent being talked to.
    pub conversation_agent_id: Option<Id>,
    /// The conversation this task was handed off from.
    pub handoff_from_id: Option<Id>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A message on a task thread, by the Board, an agent or Kite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub id: Id,
    pub org_id: Id,
    pub task_id: Id,
    pub author: Actor,
    pub body: String,
    pub run_id: Option<Id>,
    pub created_at: Timestamp,
}

/// A formal request for a Board decision (hire, tool call, budget override…).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub id: Id,
    pub org_id: Id,
    #[serde(rename = "type")]
    pub kind: ApprovalType,
    pub status: ApprovalStatus,
    pub requested_by: Actor,
    pub task_id: Option<Id>,
    pub payload: serde_json::Value,
    pub decision_note: Option<String>,
    pub decided_by: Option<Id>,
    pub decided_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// One agent turn on a task (the `heartbeat_runs` shape), with its chat and cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: Id,
    pub org_id: Id,
    pub agent_id: Id,
    pub task_id: Option<Id>,
    pub source: RunSource,
    pub status: RunStatus,
    /// Chat in `agent-store` that carries the transcript.
    pub chat_id: Option<Id>,
    pub error: Option<String>,
    pub cost: Money,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// Spend from one turn: provider, model, tokens and money.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostEvent {
    pub id: Id,
    pub org_id: Id,
    pub agent_id: Id,
    pub run_id: Option<Id>,
    pub task_id: Option<Id>,
    pub project_id: Option<Id>,
    pub goal_id: Option<Id>,
    pub billing_code: Option<String>,
    pub provider: String,
    pub model: String,
    /// False when usage was reported without a price (the `unpriced` flag).
    pub priced: bool,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost: Money,
    pub occurred_at: Timestamp,
}

/// A monthly limit on an org, agent or project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetPolicy {
    pub id: Id,
    pub org_id: Id,
    pub scope: BudgetScope,
    pub scope_id: Id,
    /// Monthly limit. Zero means no limit (the policy is informational).
    pub amount: Money,
    pub warn_percent: u8,
    pub hard_stop: bool,
    pub active: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A budget threshold being crossed (warn or hard stop) and how it was resolved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetIncident {
    pub id: Id,
    pub org_id: Id,
    pub policy_id: Id,
    pub scope: BudgetScope,
    pub scope_id: Id,
    pub threshold: BudgetThreshold,
    pub window_start: Timestamp,
    pub window_end: Timestamp,
    pub amount_limit: Money,
    pub amount_observed: Money,
    pub status: IncidentStatus,
    pub approval_id: Option<Id>,
    pub resolved_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// One append-only Ledger entry (the `activity_log` shape), written in the
/// same transaction as the change it records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerEntry {
    pub id: Id,
    pub org_id: Id,
    pub actor: Actor,
    /// Dotted key, e.g. `task.created`, `agent.paused`, `approval.decided`.
    pub action: String,
    pub entity_type: String,
    pub entity_id: Id,
    pub agent_id: Option<Id>,
    pub run_id: Option<Id>,
    pub details: serde_json::Value,
    pub created_at: Timestamp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enums_round_trip_through_their_strings() {
        for s in TaskStatus::ALL {
            assert_eq!(TaskStatus::parse(s.as_str()), Some(*s));
            assert_eq!(
                serde_json::to_value(s).unwrap(),
                serde_json::json!(s.as_str())
            );
        }
        for s in AgentStatus::ALL {
            assert_eq!(AgentStatus::parse(s.as_str()), Some(*s));
        }
        assert_eq!(
            ApprovalType::parse("hire_agent"),
            Some(ApprovalType::HireAgent)
        );
        assert_eq!(TaskStatus::parse("nope"), None);
    }

    #[test]
    fn actor_serialises_with_type_and_id() {
        let a = Actor::Agent("a1".into());
        assert_eq!(
            serde_json::to_value(&a).unwrap(),
            serde_json::json!({"type": "agent", "id": "a1"})
        );
        assert_eq!(
            serde_json::to_value(Actor::System).unwrap(),
            serde_json::json!({"type": "system"})
        );
        assert!(Actor::Board("u".into()).is_human());
    }
}
