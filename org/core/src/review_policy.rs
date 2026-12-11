//! Sign-off for work in review (`ISSUE_REVIEW_POLICIES`,
//! feature `task-coordination/signoff`). Checked when a task moves
//! `in_review → done`:
//!
//! - `anyone` (also the default when no policy is set): any actor.
//! - `not_creator`: anyone except whoever created the task, so an agent
//!   can't approve the work it asked for itself.
//! - `human_only`: only the Board.

use crate::error::{OrgError, Result};
use crate::model::{Actor, ReviewPolicy};

/// May `actor` move a task created by `created_by` from `in_review` to `done`?
pub fn check_signoff(
    policy: Option<ReviewPolicy>,
    actor: &Actor,
    created_by: &Actor,
) -> Result<()> {
    match policy.unwrap_or(ReviewPolicy::Anyone) {
        ReviewPolicy::Anyone => Ok(()),
        ReviewPolicy::NotCreator if actor == created_by => Err(OrgError::forbidden(
            "This task needs sign-off from someone other than its creator",
        )),
        ReviewPolicy::NotCreator => Ok(()),
        ReviewPolicy::HumanOnly if actor.is_human() => Ok(()),
        ReviewPolicy::HumanOnly => Err(OrgError::forbidden(
            "This task needs sign-off from the Board",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policies() {
        let board = Actor::Board("u1".into());
        let a1 = Actor::Agent("a1".into());
        let a2 = Actor::Agent("a2".into());

        assert!(check_signoff(None, &a1, &a1).is_ok());
        assert!(check_signoff(Some(ReviewPolicy::Anyone), &a1, &a1).is_ok());

        assert!(check_signoff(Some(ReviewPolicy::NotCreator), &a1, &a1).is_err());
        assert!(check_signoff(Some(ReviewPolicy::NotCreator), &a2, &a1).is_ok());
        assert!(check_signoff(Some(ReviewPolicy::NotCreator), &board, &board).is_err());

        assert!(check_signoff(Some(ReviewPolicy::HumanOnly), &a2, &a1).is_err());
        assert!(check_signoff(Some(ReviewPolicy::HumanOnly), &Actor::System, &a1).is_err());
        assert!(check_signoff(Some(ReviewPolicy::HumanOnly), &board, &board).is_ok());
    }
}
