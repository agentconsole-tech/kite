//! Approval lifecycle (`server/src/services/approvals.ts` and
//! `server/src/lib/approval-records.ts`:
//!
//! - `pending` and `revision_requested` are **open**. Only the Board can
//!   approve or reject them; repeating the same decision on an already
//!   decided approval is a no-op, a different decision is an error.
//! - Request revision: `pending` → `revision_requested` (with a note).
//! - Resubmit: `revision_requested` → `pending`, clearing the decision.
//! - Cancel (no Board decision, e.g. the requesting agent was removed):
//!   open → `cancelled`; a no-op on anything already resolved.
//!
//! Agents can never decide approvals, including their own (the rule is
//! "agents cannot approve their own governed action requests").

use crate::error::{OrgError, Result};
use crate::model::{Actor, ApprovalStatus};

use ApprovalStatus::*;

/// Still waiting for a Board decision (`pending` or `revision_requested`).
pub fn is_open(status: ApprovalStatus) -> bool {
    matches!(status, Pending | RevisionRequested)
}

/// The Board's verdict on an approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Reject,
}

impl Decision {
    /// The status a decision settles the approval in.
    pub fn status(self) -> ApprovalStatus {
        match self {
            Decision::Approve => Approved,
            Decision::Reject => Rejected,
        }
    }
}

/// Result of a write that may already have happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Changed(ApprovalStatus),
    Unchanged,
}

/// Only a person (the Board) decides approvals.
pub fn ensure_board(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden("Only the Board can decide approvals"))
    }
}

/// Apply a Board decision. Repeating the same decision is `Unchanged`
/// (idempotent); deciding an already-settled approval differently is an error.
pub fn decide(status: ApprovalStatus, decision: Decision, actor: &Actor) -> Result<Applied> {
    ensure_board(actor)?;
    let target = decision.status();
    if is_open(status) {
        return Ok(Applied::Changed(target));
    }
    if status == target {
        return Ok(Applied::Unchanged);
    }
    Err(OrgError::invalid(format!(
        "Only pending or revision-requested approvals can be {} (this one is {status})",
        if decision == Decision::Approve {
            "approved"
        } else {
            "rejected"
        }
    )))
}

/// The Board asks for changes: only from `pending`.
pub fn request_revision(status: ApprovalStatus, actor: &Actor) -> Result<ApprovalStatus> {
    ensure_board(actor)?;
    if status != Pending {
        return Err(OrgError::invalid(
            "Only pending approvals can request a revision",
        ));
    }
    Ok(RevisionRequested)
}

/// The requester (agent or Board) sends a revised request back for review.
pub fn resubmit(status: ApprovalStatus) -> Result<ApprovalStatus> {
    if status != RevisionRequested {
        return Err(OrgError::invalid(
            "Only approvals waiting for a revision can be resubmitted",
        ));
    }
    Ok(Pending)
}

/// Withdraw an open approval (the request is obsolete). Settled ones stay as they are.
pub fn cancel(status: ApprovalStatus) -> Applied {
    if is_open(status) {
        Applied::Changed(Cancelled)
    } else {
        Applied::Unchanged
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Actor {
        Actor::Board("u1".into())
    }

    #[test]
    fn decisions() {
        assert_eq!(
            decide(Pending, Decision::Approve, &board()).unwrap(),
            Applied::Changed(Approved)
        );
        assert_eq!(
            decide(RevisionRequested, Decision::Reject, &board()).unwrap(),
            Applied::Changed(Rejected)
        );
        assert_eq!(
            decide(Approved, Decision::Approve, &board()).unwrap(),
            Applied::Unchanged
        );
        assert!(decide(Approved, Decision::Reject, &board()).is_err());
        assert!(decide(Cancelled, Decision::Approve, &board()).is_err());
    }

    #[test]
    fn agents_and_system_cannot_decide() {
        for actor in [Actor::Agent("a1".into()), Actor::System] {
            assert!(matches!(
                decide(Pending, Decision::Approve, &actor),
                Err(OrgError::Forbidden { .. })
            ));
            assert!(request_revision(Pending, &actor).is_err());
        }
    }

    #[test]
    fn revision_round_trip() {
        assert_eq!(
            request_revision(Pending, &board()).unwrap(),
            RevisionRequested
        );
        assert!(request_revision(RevisionRequested, &board()).is_err());
        assert_eq!(resubmit(RevisionRequested).unwrap(), Pending);
        assert!(resubmit(Pending).is_err());
    }

    #[test]
    fn cancel_is_idempotent() {
        assert_eq!(cancel(Pending), Applied::Changed(Cancelled));
        assert_eq!(cancel(RevisionRequested), Applied::Changed(Cancelled));
        for s in [Approved, Rejected, Cancelled] {
            assert_eq!(cancel(s), Applied::Unchanged);
        }
    }
}
