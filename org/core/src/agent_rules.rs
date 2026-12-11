//! Agent lifecycle, from `doc/SPEC-implementation.md` §8.1 and
//! `doc/SPEC.md` §4 (pause behaviour):
//!
//! ```text
//! pending_approval → idle            (hire approved)
//! idle ⇄ running, running → error, error → idle
//! idle → paused, running → paused    (running needs the cancel flow)
//! paused → idle                      (resume)
//! *   → terminated                   (Board only, irreversible)
//! ```
//!
//! Kite additions: `error → paused`, because the Board can pause any agent
//! at any time (plan/v2 D3) and an errored agent may still have queued work;
//! and `pending_approval → paused`, because approved hires start paused (D3)
//! rather than idle.
//!
//! New agents start **paused** in Kite (D3), except those waiting for a
//! hire approval, which start in `pending_approval`.

use crate::error::{OrgError, Result};
use crate::model::{Actor, AgentStatus};

use AgentStatus::*;

/// Is `from → to` an allowed move (ignoring who asks)?
pub fn can_transition(from: AgentStatus, to: AgentStatus) -> bool {
    if from == Terminated {
        return false;
    }
    matches!(
        (from, to),
        (PendingApproval, Idle)
            | (PendingApproval, Paused)
            | (Idle, Running)
            | (Running, Idle)
            | (Running, Error)
            | (Error, Idle)
            | (Idle, Paused)
            | (Running, Paused)
            | (Error, Paused)
            | (Paused, Idle)
            | (_, Terminated)
    )
}

/// Check a status change requested by `actor`.
pub fn check_transition(from: AgentStatus, to: AgentStatus, actor: &Actor) -> Result<()> {
    if from == Terminated {
        return Err(OrgError::invalid(
            "This agent was terminated; it can't change status again",
        ));
    }
    if to == Terminated && !actor.is_human() {
        return Err(OrgError::forbidden("Only the Board can terminate an agent"));
    }
    if !can_transition(from, to) {
        return Err(OrgError::invalid(format!(
            "An agent can't go from {from} to {to}"
        )));
    }
    Ok(())
}

/// What pausing an agent has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseEffect {
    /// Already paused: nothing to do (pausing is idempotent).
    AlreadyPaused,
    /// Mark paused; no process is running.
    MarkPaused,
    /// Mark paused, then signal the running process, wait the grace
    /// period, and force-kill if needed (SPEC §4 "graceful signal + stop
    /// future heartbeats").
    CancelRunThenPause,
}

/// What pausing an agent in `status` has to do. Idempotent; an unapproved or
/// terminated agent can't be paused.
pub fn pause(status: AgentStatus) -> Result<PauseEffect> {
    match status {
        Paused => Ok(PauseEffect::AlreadyPaused),
        Running => Ok(PauseEffect::CancelRunThenPause),
        Idle | Error => Ok(PauseEffect::MarkPaused),
        PendingApproval => Err(OrgError::invalid(
            "This hire is still waiting for Board approval",
        )),
        Terminated => Err(OrgError::invalid("This agent was terminated")),
    }
}

/// Resume returns the status to set. It also clears an `error` state, so the
/// Board has one "Resume" action for both. Resuming an agent that is idle or
/// running is a no-op (`None`), so double clicks and retries are safe.
pub fn resume(status: AgentStatus) -> Result<Option<AgentStatus>> {
    match status {
        Paused | Error => Ok(Some(Idle)),
        Idle | Running => Ok(None),
        PendingApproval => Err(OrgError::invalid(
            "Approve the hire before resuming this agent",
        )),
        Terminated => Err(OrgError::invalid("This agent was terminated")),
    }
}

/// Can the engine start a new run for this agent right now?
pub fn can_start_run(status: AgentStatus) -> bool {
    status == Idle
}

/// Assigning work to an agent (allowed while paused, with a
/// warning; never for terminated or unapproved agents).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Assignability {
    Ok,
    /// Allowed, but nothing starts until the agent is resumed. The UI shows
    /// this next to an inline **Resume** button (plan/v2 02-ux rule 2).
    OkButPaused,
}

/// Can work be assigned to this agent? Paused agents can take work (with a
/// warning); unapproved and terminated ones can't.
pub fn check_assignable(status: AgentStatus, agent_name: &str) -> Result<Assignability> {
    match status {
        Idle | Running | Error => Ok(Assignability::Ok),
        Paused => Ok(Assignability::OkButPaused),
        PendingApproval => Err(OrgError::invalid(format!(
            "{agent_name} is waiting for hire approval and can't take work yet"
        ))),
        Terminated => Err(OrgError::invalid(format!(
            "{agent_name} was terminated and can't take work"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Actor {
        Actor::Board("u1".into())
    }

    #[test]
    fn exact_transition_table() {
        let allowed = [
            (PendingApproval, Idle),
            (PendingApproval, Paused),
            (Idle, Running),
            (Running, Idle),
            (Running, Error),
            (Error, Idle),
            (Idle, Paused),
            (Running, Paused),
            (Error, Paused),
            (Paused, Idle),
        ];
        for &from in AgentStatus::ALL {
            for &to in AgentStatus::ALL {
                let expected =
                    from != Terminated && (to == Terminated || allowed.contains(&(from, to)));
                assert_eq!(can_transition(from, to), expected, "{from} -> {to}");
            }
        }
    }

    #[test]
    fn terminate_is_board_only_and_irreversible() {
        assert!(check_transition(Idle, Terminated, &board()).is_ok());
        assert!(matches!(
            check_transition(Idle, Terminated, &Actor::Agent("a".into())),
            Err(OrgError::Forbidden { .. })
        ));
        assert!(matches!(
            check_transition(Idle, Terminated, &Actor::System),
            Err(OrgError::Forbidden { .. })
        ));
        for &to in AgentStatus::ALL {
            assert!(check_transition(Terminated, to, &board()).is_err());
        }
    }

    #[test]
    fn pause_and_resume_are_idempotent() {
        assert_eq!(pause(Paused).unwrap(), PauseEffect::AlreadyPaused);
        assert_eq!(pause(Running).unwrap(), PauseEffect::CancelRunThenPause);
        assert_eq!(pause(Idle).unwrap(), PauseEffect::MarkPaused);
        assert_eq!(pause(Error).unwrap(), PauseEffect::MarkPaused);
        assert!(pause(Terminated).is_err());
        assert_eq!(resume(Paused).unwrap(), Some(Idle));
        assert_eq!(resume(Idle).unwrap(), None);
        assert_eq!(resume(Error).unwrap(), Some(Idle));
        assert!(resume(PendingApproval).is_err());
    }

    #[test]
    fn assignment_rules() {
        assert_eq!(
            check_assignable(Paused, "CTO").unwrap(),
            Assignability::OkButPaused
        );
        assert_eq!(check_assignable(Idle, "CTO").unwrap(), Assignability::Ok);
        let err = check_assignable(Terminated, "CTO").unwrap_err();
        assert!(err.to_string().contains("CTO"));
        assert!(check_assignable(PendingApproval, "CTO").is_err());
        assert!(can_start_run(Idle) && !can_start_run(Paused) && !can_start_run(Running));
    }
}
