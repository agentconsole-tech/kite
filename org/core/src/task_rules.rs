//! Task status machine, atomic checkout and release (`doc/SPEC-implementation.md`
//! §8.2 and §10.4.1):
//!
//! ```text
//! backlog     → todo | cancelled
//! todo        → in_progress | blocked | cancelled
//! in_progress → in_review | blocked | done | cancelled
//! in_review   → in_progress | done | cancelled
//! blocked     → todo | in_progress | cancelled
//! done        → todo | backlog (reopen; the Board's explicit action)
//! cancelled: terminal (restore through the tree restore flow)
//! ```
//!
//! Side effects: entering `in_progress` sets `started_at` once; `done` sets
//! `completed_at`; `cancelled` sets `cancelled_at`.
//!
//! **Checkout** claims a task for one agent. The store runs it as a single
//! guarded UPDATE so two agents can never both win. [`check_checkout`](crate::task_rules::check_checkout) is
//! the same rule as a pure function: used for the error message, and the
//! tests here pin the semantics the SQL must match.

use crate::error::{OrgError, Result};
use crate::model::{TaskStatus, Timestamp};

use TaskStatus::*;

/// Longest billing code a task may carry.
pub const BILLING_CODE_MAX: usize = 64;

/// The deepest an agent can delegate: a task an agent creates under a task
/// at this depth is refused, so two agents handing work to each other can't
/// nest forever. The Board's own tasks start a fresh chain (depth 0).
pub const MAX_REQUEST_DEPTH: i64 = 5;

/// The most open subtasks an agent can keep under one parent.
pub const MAX_OPEN_CHILDREN: i64 = 25;

/// Cleans a billing code from a form or an agent: trims it, treats empty as
/// none, and refuses one longer than [`BILLING_CODE_MAX`] or with control
/// characters. Codes are kept as typed otherwise (case matters to accounting).
pub fn normalize_billing_code(code: Option<&str>) -> Result<Option<String>> {
    let Some(code) = code.map(str::trim).filter(|c| !c.is_empty()) else {
        return Ok(None);
    };
    if code.chars().count() > BILLING_CODE_MAX {
        return Err(OrgError::invalid(format!(
            "A billing code is at most {BILLING_CODE_MAX} characters"
        )));
    }
    if code.chars().any(char::is_control) {
        return Err(OrgError::invalid(
            "A billing code can't contain line breaks or tabs",
        ));
    }
    Ok(Some(code.to_string()))
}

/// Is `from → to` an edge of the status machine?
pub fn can_transition(from: TaskStatus, to: TaskStatus) -> bool {
    matches!(
        (from, to),
        (Backlog, Todo | Cancelled)
            | (Todo, InProgress | Blocked | Cancelled)
            | (InProgress, InReview | Blocked | Done | Cancelled)
            | (InReview, InProgress | Done | Cancelled)
            | (Blocked, Todo | InProgress | Cancelled)
            | (Done, Todo | Backlog)
    )
}

/// Columns to write for a status change.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusChange {
    pub status: TaskStatus,
    /// Set only when it was empty.
    pub set_started_at: Option<Timestamp>,
    pub set_completed_at: Option<Timestamp>,
    pub set_cancelled_at: Option<Timestamp>,
    /// Reopening a done task clears the completion time; the history stays.
    pub clear_completed_at: bool,
    /// Terminal tasks drop their checkout and execution locks; the assignee
    /// stays as part of the work history.
    pub clear_locks: bool,
}

/// Columns to write for moving a task from `current` to `to`, or why it can't move.
pub fn transition(
    current: TaskStatus,
    started_at: Option<Timestamp>,
    to: TaskStatus,
    now: Timestamp,
) -> Result<StatusChange> {
    if !can_transition(current, to) {
        return Err(OrgError::invalid(format!(
            "A task can't go from {current} to {to}"
        )));
    }
    Ok(StatusChange {
        status: to,
        set_started_at: (to == InProgress && started_at.is_none()).then_some(now),
        set_completed_at: (to == Done).then_some(now),
        set_cancelled_at: (to == Cancelled).then_some(now),
        clear_completed_at: current == Done && to != Done,
        clear_locks: to.is_terminal(),
    })
}

/// Statuses an agent may check a task out from when the caller doesn't say
/// (the documented default).
pub const DEFAULT_CHECKOUT_FROM: &[TaskStatus] = &[Todo, Backlog, Blocked, InReview];

/// Pure form of the checkout guard:
/// `status IN expected AND (assignee IS NULL OR assignee = agent)`, plus
/// resume: the same agent may re-check out a task it already holds
/// `in_progress` (SPEC §8 "they can resume").
pub fn check_checkout(
    status: TaskStatus,
    assignee_agent_id: Option<&str>,
    agent_id: &str,
    expected: &[TaskStatus],
) -> Result<CheckoutKind> {
    let owned_by_other = assignee_agent_id.is_some_and(|a| a != agent_id);
    if owned_by_other {
        return Err(OrgError::conflict(
            format!("This task is checked out by another agent ({status})"),
            assignee_agent_id.map(str::to_string),
        ));
    }
    if status == InProgress && assignee_agent_id == Some(agent_id) {
        return Ok(CheckoutKind::Resume);
    }
    if !expected.contains(&status) {
        return Err(OrgError::conflict(
            format!("This task is {status} and can't be checked out"),
            None,
        ));
    }
    Ok(CheckoutKind::Claim)
}

/// What a successful checkout does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckoutKind {
    /// Set assignee, `in_progress`, `started_at` (if empty), checkout run.
    Claim,
    /// Already ours and in progress: only refresh the checkout run.
    Resume,
}

/// What releasing a task does (SPEC §10.4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseChange {
    /// New status, if it changes (`in_progress` → `todo` only).
    pub status: Option<TaskStatus>,
    /// Unfinished work gives up its agent assignee; terminal work keeps it.
    pub clear_agent_assignee: bool,
    /// Always: checkout and execution locks are cleared.
    pub clear_locks: bool,
}

/// What releasing a task in `status` does (unfinished work goes back to `todo` and loses its agent).
pub fn release(status: TaskStatus) -> ReleaseChange {
    if status.is_terminal() {
        return ReleaseChange {
            status: None,
            clear_agent_assignee: false,
            clear_locks: true,
        };
    }
    ReleaseChange {
        status: (status == InProgress).then_some(Todo),
        clear_agent_assignee: true,
        clear_locks: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn t(sec: i64) -> Timestamp {
        Utc.timestamp_opt(1_800_000_000 + sec, 0).unwrap()
    }

    #[test]
    fn exact_transition_table() {
        let allowed = [
            (Backlog, Todo),
            (Backlog, Cancelled),
            (Todo, InProgress),
            (Todo, Blocked),
            (Todo, Cancelled),
            (InProgress, InReview),
            (InProgress, Blocked),
            (InProgress, Done),
            (InProgress, Cancelled),
            (InReview, InProgress),
            (InReview, Done),
            (InReview, Cancelled),
            (Blocked, Todo),
            (Blocked, InProgress),
            (Blocked, Cancelled),
            (Done, Todo),
            (Done, Backlog),
        ];
        for &from in TaskStatus::ALL {
            for &to in TaskStatus::ALL {
                assert_eq!(
                    can_transition(from, to),
                    allowed.contains(&(from, to)),
                    "{from} -> {to}"
                );
            }
        }
    }

    #[test]
    fn side_effects() {
        let c = transition(Todo, None, InProgress, t(1)).unwrap();
        assert_eq!(c.set_started_at, Some(t(1)));
        // started_at is set once, not again after review bounces back.
        let c = transition(InReview, Some(t(1)), InProgress, t(9)).unwrap();
        assert_eq!(c.set_started_at, None);
        let c = transition(InProgress, Some(t(1)), Done, t(5)).unwrap();
        assert_eq!((c.set_completed_at, c.clear_locks), (Some(t(5)), true));
        let c = transition(Blocked, None, Cancelled, t(6)).unwrap();
        assert_eq!((c.set_cancelled_at, c.clear_locks), (Some(t(6)), true));
        assert!(!transition(Todo, None, Blocked, t(7)).unwrap().clear_locks);
    }

    #[test]
    fn done_reopens_and_cancelled_stays_terminal() {
        assert_eq!(transition(Done, None, Todo, t(0)).unwrap().status, Todo);
        assert!(
            transition(Done, None, Backlog, t(0))
                .unwrap()
                .clear_completed_at
        );
        for &to in TaskStatus::ALL {
            if !matches!(to, Todo | Backlog) {
                assert!(transition(Done, None, to, t(0)).is_err(), "done -> {to}");
            }
            assert!(
                transition(Cancelled, None, to, t(0)).is_err(),
                "cancelled -> {to}"
            );
        }
    }

    #[test]
    fn checkout_claims_free_or_own_work_only() {
        assert_eq!(
            check_checkout(Todo, None, "a1", DEFAULT_CHECKOUT_FROM).unwrap(),
            CheckoutKind::Claim
        );
        assert_eq!(
            check_checkout(Backlog, Some("a1"), "a1", DEFAULT_CHECKOUT_FROM).unwrap(),
            CheckoutKind::Claim
        );
        assert_eq!(
            check_checkout(InProgress, Some("a1"), "a1", DEFAULT_CHECKOUT_FROM).unwrap(),
            CheckoutKind::Resume
        );

        match check_checkout(Todo, Some("a2"), "a1", DEFAULT_CHECKOUT_FROM) {
            Err(OrgError::Conflict { holder, .. }) => assert_eq!(holder.as_deref(), Some("a2")),
            other => panic!("expected conflict, got {other:?}"),
        }
        assert!(matches!(
            check_checkout(InProgress, None, "a1", DEFAULT_CHECKOUT_FROM),
            Err(OrgError::Conflict { .. })
        ));
        assert!(matches!(
            check_checkout(Done, None, "a1", DEFAULT_CHECKOUT_FROM),
            Err(OrgError::Conflict { .. })
        ));
        // A narrower expected list is honoured.
        assert!(check_checkout(Backlog, None, "a1", &[Todo]).is_err());
    }

    #[test]
    fn release_semantics() {
        assert_eq!(
            release(InProgress),
            ReleaseChange {
                status: Some(Todo),
                clear_agent_assignee: true,
                clear_locks: true
            }
        );
        assert_eq!(
            release(Blocked),
            ReleaseChange {
                status: None,
                clear_agent_assignee: true,
                clear_locks: true
            }
        );
        assert_eq!(
            release(Done),
            ReleaseChange {
                status: None,
                clear_agent_assignee: false,
                clear_locks: true
            }
        );
        assert!(!release(Cancelled).clear_agent_assignee);
    }
}
