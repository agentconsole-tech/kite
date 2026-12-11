//! Follow-ups while an agent works (`steering.md`, issue queued
//! comments; features `steering/{queue, edit-order-discard, steer, interrupt}`).
//!
//! A message the Board sends while a run is live is **queued**, not lost: it
//! waits in order and goes to the task's next run, which puts it in its
//! prompt. Only queued messages can be edited, reordered or discarded; once a
//! run has claimed one it is on its way. **Steer** sends one into the live
//! run (when the agent's CLI can take input mid-turn); **interrupt** stops
//! the run so the queue goes out with the continuation right away.
//!
//! [`wait_reason`](crate::steering::wait_reason) says, in words, why the queue hasn't gone out yet.
//!
//! **Stop vs pause** (`steering/stop-and-pause`): [`task_control`](crate::steering::task_control)
//! is the composer's one control. It lists every gate that keeps the task
//! from running (its own hold, an ancestor's hold, the agent paused, a budget
//! stop, an archived company), each with the action that actually lifts it,
//! and the stop/pause actions that apply now: **Interrupt** (stop this turn,
//! the queue goes out at once), **Pause task** (stop and hold this task and
//! its subtasks) and **Pause agent** (stop the agent everywhere). Resuming a
//! task doesn't resume a paused agent and the other way round, so each gate
//! is shown on its own.

use crate::error::{OrgError, Result};
use crate::model::{AgentStatus, TaskStatus};

str_enum!(
    QueuedStatus {
        /// Waiting; editable.
        Queued => "queued",
        /// Taken by a run that is starting; not yet confirmed sent.
        Claimed => "claimed",
        /// In a run's prompt (or steered into a live run).
        Dispatched => "dispatched",
        Discarded => "discarded",
        /// The task closed before it went out.
        Dropped => "dropped",
    }
);

impl QueuedStatus {
    /// Not yet sent (queued, or claimed by a starting run).
    pub fn is_waiting(self) -> bool {
        matches!(self, QueuedStatus::Queued | QueuedStatus::Claimed)
    }
}

/// Longest message, in characters (the comment limit).
pub const MAX_MESSAGE: usize = 524_288;

/// Trim and check a message body.
pub fn check_body(body: &str) -> Result<&str> {
    let b = body.trim();
    if b.is_empty() {
        return Err(OrgError::invalid("A message can't be empty"));
    }
    if b.chars().count() > MAX_MESSAGE {
        return Err(OrgError::invalid(format!(
            "A message is limited to {MAX_MESSAGE} characters"
        )));
    }
    Ok(b)
}

/// Can the Board still change this message?
pub fn check_editable(status: QueuedStatus, revision: i64, expected: Option<i64>) -> Result<()> {
    match status {
        QueuedStatus::Queued => {}
        QueuedStatus::Claimed | QueuedStatus::Dispatched => {
            return Err(OrgError::conflict(
                "This message has already gone to the agent",
                None,
            ))
        }
        QueuedStatus::Discarded => {
            return Err(OrgError::conflict("This message was discarded", None))
        }
        QueuedStatus::Dropped => {
            return Err(OrgError::conflict(
                "The task closed before this message went out",
                None,
            ))
        }
    }
    if expected.is_some_and(|e| e != revision) {
        return Err(OrgError::conflict(
            "This message changed since you opened it; reload and try again",
            None,
        ));
    }
    Ok(())
}

/// What decides when a queue goes out.
#[derive(Debug, Clone, Copy)]
pub struct WaitFacts<'a> {
    pub task_status: TaskStatus,
    /// `None` = unassigned.
    pub agent: Option<(&'a str, AgentStatus)>,
    /// A run on this task is queued or running.
    pub run_live: bool,
    /// The agent is busy on another task.
    pub agent_busy_elsewhere: bool,
    pub open_blockers: usize,
    /// Recovery status (`retrying`, `waiting_quota`, `needs_board`), if any.
    pub recovery: Option<&'a str>,
    pub org_paused: bool,
}

/// Why queued messages haven't gone out, for the Board.
pub fn wait_reason(f: WaitFacts<'_>) -> String {
    let Some((name, status)) = f.agent else {
        return "No one is assigned; assign an agent to deliver these.".into();
    };
    if f.task_status.is_terminal() {
        return "The task is closed.".into();
    }
    if f.run_live {
        return format!(
            "{name} is working; these go out when this turn ends (or interrupt to send now)."
        );
    }
    if f.org_paused {
        return "The company is paused.".into();
    }
    match status {
        AgentStatus::Paused => return format!("{name} is paused; resume it to deliver these."),
        AgentStatus::Terminated => return format!("{name} was let go; reassign the task."),
        AgentStatus::Error => return format!("{name} stopped with an error; see the Inbox."),
        AgentStatus::PendingApproval => return format!("{name}'s hire is waiting for approval."),
        AgentStatus::Idle | AgentStatus::Running => {}
    }
    match f.recovery {
        Some("needs_board") => {
            return "The last run failed and needs your attention (Inbox).".into()
        }
        Some("waiting_quota") => return "Waiting for the usage limit to reset.".into(),
        Some("retrying") => return format!("{name} will retry shortly and get these."),
        _ => {}
    }
    match f.task_status {
        TaskStatus::InReview => return "The task is in review; Send back to deliver these.".into(),
        TaskStatus::Blocked => return "The task is blocked; unblock it to deliver these.".into(),
        TaskStatus::Backlog => return "The task is in the backlog; move it to To do.".into(),
        _ => {}
    }
    if f.open_blockers > 0 {
        return "Waiting for the tasks this one depends on.".into();
    }
    if f.agent_busy_elsewhere {
        return format!("{name} is on another task; these go out with its next run here.");
    }
    format!("Next in line; {name} picks these up shortly.")
}

str_enum!(
    /// What keeps a task from running, in the order the composer shows them.
    Gate {
        /// The company is archived; restore it in Company settings.
        Archived => "archived",
        /// This task carries a hold.
        TaskHold => "task_hold",
        /// A parent task's hold covers this one.
        AncestorHold => "ancestor_hold",
        /// The agent was paused because a budget ran out.
        BudgetHold => "budget_hold",
        /// The agent was paused (by the Board, Pause all or an error review).
        AgentPaused => "agent_paused",
    }
);

str_enum!(
    /// A button in the composer's stop/pause control.
    ControlAction {
        /// Stop the live turn; queued messages go out with the continuation.
        Interrupt => "interrupt",
        /// Stop the live turn and hold this task and its subtasks.
        PauseTask => "pause_task",
        /// Pause the assigned agent (stops its runs on every task).
        PauseAgent => "pause_agent",
        /// Release the hold rooted at `target_id` (this task or an ancestor).
        ResumeTask => "resume_task",
        /// Resume the assigned agent.
        ResumeAgent => "resume_agent",
        /// Open Audit → Budgets to raise or resolve the limit.
        OpenBudgets => "open_budgets",
    }
);

/// One gate on a task and the action that lifts it (`None`: nothing here lifts it).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GateRow {
    pub gate: Gate,
    /// The gate in words, e.g. "Paused with K-3 (and everything under it)".
    pub says: String,
    pub action: Option<ControlButton>,
}

/// A worded button: what it does, its label, a hint, and the record it acts on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlButton {
    pub action: ControlAction,
    pub label: String,
    pub hint: String,
    /// Task (hold root) or agent the action applies to.
    pub target_id: String,
}

/// The composer's stop/pause control for one task.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskControl {
    /// Every gate in force, outermost first. Empty = nothing is holding the task.
    pub gates: Vec<GateRow>,
    /// Stop and pause buttons that apply now.
    pub actions: Vec<ControlButton>,
}

/// The hold covering a task, as [`task_control`] needs it.
#[derive(Debug, Clone, Copy)]
pub struct HoldFacts<'a> {
    /// Task the hold sits on (this task or an ancestor).
    pub root_task_id: &'a str,
    pub root_identifier: &'a str,
    /// The hold sits on this task itself.
    pub on_this_task: bool,
}

/// What decides the stop/pause control.
#[derive(Debug, Clone, Copy)]
pub struct ControlFacts<'a> {
    pub task_id: &'a str,
    pub task_status: TaskStatus,
    /// Assigned agent: id, name, status.
    pub agent: Option<(&'a str, &'a str, AgentStatus)>,
    /// The agent's pause came from a budget stop.
    pub budget_paused: bool,
    pub run_live: bool,
    pub hold: Option<HoldFacts<'a>>,
    pub archived: bool,
}

/// The stop/pause control: gates with their real resume action, then the
/// stop and pause buttons that make sense now. A closed task gets nothing.
pub fn task_control(f: ControlFacts<'_>) -> TaskControl {
    let mut out = TaskControl::default();
    if f.task_status.is_terminal() {
        return out;
    }
    let button = |action, label: String, hint: &str, target: &str| ControlButton {
        action,
        label,
        hint: hint.into(),
        target_id: target.into(),
    };
    if f.archived {
        out.gates.push(GateRow {
            gate: Gate::Archived,
            says: "The company is archived; restore it in Company settings to run anything.".into(),
            action: None,
        });
    }
    if let Some(h) = f.hold {
        let (gate, says, label) = if h.on_this_task {
            (
                Gate::TaskHold,
                "This task is paused (and everything under it).".to_string(),
                "Resume task".to_string(),
            )
        } else {
            (
                Gate::AncestorHold,
                format!(
                    "Paused with {} (and everything under it).",
                    h.root_identifier
                ),
                format!("Resume {}", h.root_identifier),
            )
        };
        let hint = "Release the hold; work under it can start again";
        out.gates.push(GateRow {
            gate,
            says,
            action: Some(button(
                ControlAction::ResumeTask,
                label,
                hint,
                h.root_task_id,
            )),
        });
    }
    if let Some((agent_id, name, AgentStatus::Paused)) = f.agent {
        if f.budget_paused {
            out.gates.push(GateRow {
                gate: Gate::BudgetHold,
                says: format!("{name} was stopped by a budget limit."),
                action: Some(button(ControlAction::OpenBudgets, "Open budgets".into(), "Raise the limit or resolve the incident; the agent resumes when the budget allows", agent_id)),
            });
        } else {
            out.gates.push(GateRow {
                gate: Gate::AgentPaused,
                says: format!("{name} is paused, on every task."),
                action: Some(button(
                    ControlAction::ResumeAgent,
                    format!("Resume {name}"),
                    "Resume the agent; resuming it doesn't release task holds",
                    agent_id,
                )),
            });
        }
    }
    if f.run_live {
        out.actions.push(button(
            ControlAction::Interrupt,
            "Interrupt".into(),
            "Stop this turn (not a pause); queued messages go out right away",
            f.task_id,
        ));
    }
    if f.hold.is_none() && !f.archived {
        let hint = if f.run_live {
            "Stop this turn and hold this task and its subtasks until you resume"
        } else {
            "Hold this task and its subtasks until you resume"
        };
        out.actions.push(button(
            ControlAction::PauseTask,
            "Pause task".into(),
            hint,
            f.task_id,
        ));
    }
    if let Some((agent_id, name, AgentStatus::Idle | AgentStatus::Running | AgentStatus::Error)) =
        f.agent
    {
        out.actions.push(button(
            ControlAction::PauseAgent,
            format!("Pause {name}"),
            "Stop the agent's runs on every task until you resume it",
            agent_id,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> WaitFacts<'static> {
        WaitFacts {
            task_status: TaskStatus::InProgress,
            agent: Some(("CTO", AgentStatus::Running)),
            run_live: true,
            agent_busy_elsewhere: false,
            open_blockers: 0,
            recovery: None,
            org_paused: false,
        }
    }

    #[test]
    fn wait_reasons_name_the_actual_gate() {
        assert!(wait_reason(facts()).contains("CTO is working"));
        let idle = WaitFacts {
            run_live: false,
            agent: Some(("CTO", AgentStatus::Idle)),
            ..facts()
        };
        assert!(wait_reason(idle).contains("Next in line"));
        assert!(wait_reason(WaitFacts {
            agent: Some(("CTO", AgentStatus::Paused)),
            ..idle
        })
        .contains("paused"));
        assert!(wait_reason(WaitFacts {
            task_status: TaskStatus::InReview,
            ..idle
        })
        .contains("Send back"));
        assert!(wait_reason(WaitFacts {
            task_status: TaskStatus::Blocked,
            ..idle
        })
        .contains("unblock"));
        assert!(wait_reason(WaitFacts {
            recovery: Some("needs_board"),
            ..idle
        })
        .contains("Inbox"));
        assert!(wait_reason(WaitFacts {
            open_blockers: 2,
            ..idle
        })
        .contains("depends on"));
        assert!(wait_reason(WaitFacts {
            agent_busy_elsewhere: true,
            ..idle
        })
        .contains("another task"));
        assert!(wait_reason(WaitFacts {
            agent: None,
            ..idle
        })
        .contains("assign"));
        assert!(wait_reason(WaitFacts {
            org_paused: true,
            ..idle
        })
        .contains("company is paused"));
        // A live run explains itself first, even on a paused org.
        assert!(wait_reason(WaitFacts {
            org_paused: true,
            ..facts()
        })
        .contains("working"));
    }

    #[test]
    fn only_queued_messages_change() {
        assert!(check_editable(QueuedStatus::Queued, 3, Some(3)).is_ok());
        assert!(check_editable(QueuedStatus::Queued, 3, None).is_ok());
        assert!(matches!(
            check_editable(QueuedStatus::Queued, 4, Some(3)),
            Err(OrgError::Conflict { .. })
        ));
        for s in [
            QueuedStatus::Claimed,
            QueuedStatus::Dispatched,
            QueuedStatus::Discarded,
            QueuedStatus::Dropped,
        ] {
            assert!(
                matches!(
                    check_editable(s, 1, Some(1)),
                    Err(OrgError::Conflict { .. })
                ),
                "{s}"
            );
        }
        assert_eq!(check_body("  hi \n").unwrap(), "hi");
        assert!(check_body("   ").is_err());
    }

    fn control(run_live: bool) -> ControlFacts<'static> {
        ControlFacts {
            task_id: "t",
            task_status: TaskStatus::InProgress,
            agent: Some(("a", "CTO", AgentStatus::Running)),
            budget_paused: false,
            run_live,
            hold: None,
            archived: false,
        }
    }

    fn actions(c: &TaskControl) -> Vec<ControlAction> {
        c.actions.iter().map(|b| b.action).collect()
    }

    #[test]
    fn stop_and_pause_are_separate_and_resume_matches_the_gate() {
        use ControlAction::*;
        // Live: interrupt, pause task, pause agent; nothing gates it.
        let live = task_control(control(true));
        assert!(live.gates.is_empty());
        assert_eq!(actions(&live), vec![Interrupt, PauseTask, PauseAgent]);
        // Idle: no interrupt.
        assert_eq!(
            actions(&task_control(control(false))),
            vec![PauseTask, PauseAgent]
        );
        // Own hold → Resume task on this task; no second Pause task.
        let held = task_control(ControlFacts {
            hold: Some(HoldFacts {
                root_task_id: "t",
                root_identifier: "K-1",
                on_this_task: true,
            }),
            ..control(false)
        });
        assert_eq!(held.gates[0].gate, Gate::TaskHold);
        assert_eq!(
            held.gates[0]
                .action
                .as_ref()
                .map(|b| (b.action, b.target_id.as_str())),
            Some((ResumeTask, "t"))
        );
        assert_eq!(actions(&held), vec![PauseAgent]);
        // Ancestor hold → resume the ancestor, named.
        let up = task_control(ControlFacts {
            hold: Some(HoldFacts {
                root_task_id: "p",
                root_identifier: "K-3",
                on_this_task: false,
            }),
            ..control(false)
        });
        assert_eq!(
            (
                up.gates[0].gate,
                up.gates[0].action.as_ref().unwrap().label.as_str(),
                up.gates[0].action.as_ref().unwrap().target_id.as_str()
            ),
            (Gate::AncestorHold, "Resume K-3", "p")
        );
        // Paused agent and a hold: both gates, each with its own resume.
        let both = task_control(ControlFacts {
            agent: Some(("a", "CTO", AgentStatus::Paused)),
            ..ControlFacts {
                hold: Some(HoldFacts {
                    root_task_id: "t",
                    root_identifier: "K-1",
                    on_this_task: true,
                }),
                ..control(false)
            }
        });
        assert_eq!(
            both.gates.iter().map(|g| g.gate).collect::<Vec<_>>(),
            vec![Gate::TaskHold, Gate::AgentPaused]
        );
        assert_eq!(both.gates[1].action.as_ref().unwrap().action, ResumeAgent);
        assert!(actions(&both).is_empty());
        // Budget stop: no Resume agent, open budgets instead.
        let budget = task_control(ControlFacts {
            agent: Some(("a", "CTO", AgentStatus::Paused)),
            budget_paused: true,
            ..control(false)
        });
        assert_eq!(
            (
                budget.gates[0].gate,
                budget.gates[0].action.as_ref().unwrap().action
            ),
            (Gate::BudgetHold, OpenBudgets)
        );
        // Archived: a gate with no action here, and no Pause task.
        let arch = task_control(ControlFacts {
            archived: true,
            ..control(false)
        });
        assert_eq!(
            (arch.gates[0].gate, arch.gates[0].action.is_none()),
            (Gate::Archived, true)
        );
        assert_eq!(actions(&arch), vec![PauseAgent]);
        // Closed tasks have no control.
        assert_eq!(
            task_control(ControlFacts {
                task_status: TaskStatus::Done,
                ..control(true)
            }),
            TaskControl::default()
        );
    }
}
