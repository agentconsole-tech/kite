//! Standing conversations with agents: pure rules
//! (`server/src/services/agent-conversations.ts`; features `agent-chat/discovery`,
//! `agent-chat/history`, `agent-chat/handoff`).
//!
//! A conversation is a task, so it reuses runs, costs, the policy
//! gate, recovery and the Ledger. One per person and agent. It never reaches review:
//! after each reply it parks (`backlog`) until the person writes again (`todo`).
//!
//! Kite does not park a waiting chat `in_review` with a
//! separate state column; it uses `backlog`, so the orchestrator's existing
//! "ready work" rule decides when a reply is due, with nothing extra to check.

use crate::model::AgentStatus;

/// What a person types to start a fresh session in the same conversation.
pub const RESET_COMMAND: &str = "/new";

/// Is this message a reset rather than something to send?
pub fn is_reset(body: &str) -> bool {
    body.trim() == RESET_COMMAND
}

/// A conversation's title.
pub fn chat_title(agent_name: &str) -> String {
    format!("Chat with {agent_name}")
}

/// Can a person write to an agent with this status? `Err` says why not.
pub fn can_message(status: AgentStatus, agent_name: &str) -> Result<(), String> {
    match status {
        AgentStatus::Terminated => Err(format!(
            "{agent_name} was terminated. You can still read this conversation."
        )),
        AgentStatus::PendingApproval => Err(format!("{agent_name} is waiting for hire approval.")),
        _ => Ok(()),
    }
}

/// Why a reply hasn't started, in words; `None` if nothing is holding it up.
pub fn wait_reason(status: AgentStatus, agent_name: &str, busy_on: Option<&str>) -> Option<String> {
    match status {
        AgentStatus::Paused => Some(format!(
            "{agent_name} is paused and will reply after you resume them."
        )),
        AgentStatus::Error => Some(format!("{agent_name} hit an error. Check the Inbox.")),
        _ => busy_on.map(|task| format!("{agent_name} will reply after finishing {task}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_command_resets() {
        assert!(is_reset("/new") && is_reset("  /new\n"));
        for no in ["/new please", "/New", "new", "", "/newer", "start /new"] {
            assert!(!is_reset(no), "{no}");
        }
    }

    #[test]
    fn who_can_be_written_to() {
        assert!(can_message(AgentStatus::Idle, "Ada").is_ok());
        assert!(
            can_message(AgentStatus::Paused, "Ada").is_ok(),
            "the message waits"
        );
        assert!(can_message(AgentStatus::Terminated, "Ada")
            .unwrap_err()
            .contains("terminated"));
        assert!(can_message(AgentStatus::PendingApproval, "Ada").is_err());
    }

    #[test]
    fn waiting_is_explained() {
        assert_eq!(wait_reason(AgentStatus::Idle, "Ada", None), None);
        assert_eq!(
            wait_reason(AgentStatus::Running, "Ada", Some("KIT-3")).unwrap(),
            "Ada will reply after finishing KIT-3."
        );
        assert!(wait_reason(AgentStatus::Paused, "Ada", Some("KIT-3"))
            .unwrap()
            .contains("paused"));
    }
}
