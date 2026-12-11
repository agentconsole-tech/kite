//! What a company may finish without the Board: the automation switch in
//! Company settings.
//!
//! Full automation is opt-in per company and deliberately narrow. It only
//! accepts work that is already in review and whose task policy doesn't say
//! "a human signs this off". A merge that fails doesn't loop: the task is
//! raised to `human_only` and stays in review with a note, so the Board sees
//! it once instead of Kite retrying every tick.
//!
//! Routing queued work is always on (that's how the company picks owners);
//! this module is only about finishing it.

use serde::{Deserialize, Serialize};

use crate::model::{ReviewPolicy, Task, TaskOrigin, TaskStatus};

/// The company's automation settings. Off unless saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AutomationSettings {
    /// Accept a result when it reaches review, instead of waiting for the Board.
    pub auto_accept: bool,
}

impl Default for AutomationSettings {
    fn default() -> Self {
        Self { auto_accept: false }
    }
}

/// Is this task one Kite may accept on its own?
///
/// Only real work in review, never a conversation, a status card, a skill test,
/// a map build or a planning task (those have their own endings), and never a task whose
/// policy says the Board signs off.
pub fn may_auto_accept(task: &Task) -> bool {
    task.status == TaskStatus::InReview
        && task.review_policy != Some(ReviewPolicy::HumanOnly)
        && task.conversation_agent_id.is_none()
        && !matches!(
            task.origin,
            TaskOrigin::Conversation
                | TaskOrigin::StatusCard
                | TaskOrigin::SkillTest
                | TaskOrigin::MapBuild
                | TaskOrigin::Planning
        )
}

/// What the Ledger calls a change of the switch.
pub fn ledger_details(s: &AutomationSettings) -> serde_json::Value {
    serde_json::json!({ "autoAccept": s.auto_accept })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Task;
    use chrono::Utc;

    fn task(status: TaskStatus, policy: Option<ReviewPolicy>, origin: TaskOrigin) -> Task {
        Task {
            id: "t".into(),
            org_id: "o".into(),
            identifier: "KIT-1".into(),
            number: 1,
            project_id: None,
            goal_id: None,
            sprint_id: None,
            parent_id: None,
            title: "work".into(),
            description: None,
            status,
            status_version: 1,
            priority: crate::model::TaskPriority::Medium,
            review_policy: policy,
            assignee_agent_id: None,
            assignee_user_id: None,
            created_by: crate::Actor::Board("u".into()),
            origin,
            request_depth: 0,
            billing_code: None,
            checkout_run_id: None,
            execution_run_id: None,
            execution_locked_at: None,
            worktree_path: None,
            started_at: None,
            completed_at: None,
            cancelled_at: None,
            conversation_agent_id: None,
            handoff_from_id: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn only_review_work_without_a_human_only_policy_is_accepted() {
        let t = task(TaskStatus::InReview, None, TaskOrigin::Agent);
        assert!(may_auto_accept(&t));
        assert!(!may_auto_accept(&task(
            TaskStatus::InReview,
            Some(ReviewPolicy::HumanOnly),
            TaskOrigin::Agent
        )));
        assert!(!may_auto_accept(&task(
            TaskStatus::InProgress,
            None,
            TaskOrigin::Agent
        )));
        assert!(!may_auto_accept(&task(
            TaskStatus::InReview,
            None,
            TaskOrigin::Planning
        )));
        assert!(may_auto_accept(&task(
            TaskStatus::InReview,
            Some(ReviewPolicy::NotCreator),
            TaskOrigin::Agent
        )));
    }

    #[test]
    fn the_default_is_off() {
        assert!(!AutomationSettings::default().auto_accept);
    }
}
