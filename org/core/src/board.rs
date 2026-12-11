//! Who the local Board is (`access/login`, `server/src/board-claim.ts`,
//! `doc/DEPLOYMENT-MODES.md` §7 "Local Trusted → Authenticated Claim Flow").
//!
//! The local-trusted mode has a placeholder board user; switching to
//! authenticated mode prints a one-time claim URL so a signed-in person takes
//! it over. Kite's local engine acts as `Actor::Board("board")`, and the app
//! is signed in to a Kite account, so the claim binds the two: the first
//! signed-in account to claim becomes the Board's owner on this Mac, and a
//! different account that signs in later sees whose Board it is and must
//! claim it on purpose. The account is checked by Kite's server (the app
//! hands over the login token; Rust asks the server who it is), never taken
//! from what the screen says. Each claim writes `board.claimed` in every
//! company's Ledger.

use serde::{Deserialize, Serialize};

use crate::model::Timestamp;

/// The Kite account that owns the local Board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardOwner {
    pub user_id: String,
    pub email: String,
    pub claimed_at: Timestamp,
}

str_enum!(
    /// The Board's state for the account signed in now.
    ClaimState {
        /// Nobody has claimed it yet (a fresh install or one from before claims).
        Unclaimed => "unclaimed",
        /// The signed-in account owns it.
        Yours => "yours",
        /// Another account owns it.
        Theirs => "theirs",
    }
);

/// What the Company page shows about the Board claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardClaim {
    pub state: ClaimState,
    pub owner: Option<BoardOwner>,
    /// The state in words.
    pub says: String,
    /// The claim button's label (`None` when it's already yours).
    pub claim_label: Option<String>,
}

/// The claim state for `signed_in` (`user_id`, `email`; `None` = not signed in).
/// The owner matches by account id or, case-insensitively, by email.
pub fn claim_view(owner: Option<BoardOwner>, signed_in: Option<(&str, &str)>) -> BoardClaim {
    let (state, says, claim_label) = match (&owner, signed_in) {
        // The same account by id, or by email (the app and the server name ids alike, but email is what a person sees).
        (Some(o), Some((id, email))) if o.user_id == id || o.email.eq_ignore_ascii_case(email) => (ClaimState::Yours, format!("You're the Board ({}).", o.email), None),
        (None, Some((_, email))) => (
            ClaimState::Unclaimed,
            "The companies on this Mac have no Board owner yet. Claim the Board to act as it: approvals, budgets and every Board action are recorded under your account.".to_string(),
            Some(format!("Claim the Board as {email}")),
        ),
        (Some(o), Some((_, email))) => (
            ClaimState::Theirs,
            format!("The Board on this Mac belongs to {}. Claiming it makes you the Board for every company here; it's recorded in each company's Ledger.", o.email),
            Some(format!("Claim it as {email}")),
        ),
        (_, None) => (ClaimState::Unclaimed, "Sign in to Kite to claim the Board.".to_string(), None),
    };
    BoardClaim {
        state,
        owner,
        says,
        claim_label,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(id: &str) -> BoardOwner {
        BoardOwner {
            user_id: id.into(),
            email: format!("{id}@example.com"),
            claimed_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn the_state_follows_the_signed_in_account() {
        assert_eq!(
            claim_view(None, Some(("u1", "a@x.com"))).state,
            ClaimState::Unclaimed
        );
        assert_eq!(
            claim_view(None, Some(("u1", "a@x.com")))
                .claim_label
                .as_deref(),
            Some("Claim the Board as a@x.com")
        );
        let mine = claim_view(Some(owner("u1")), Some(("u1", "u1@example.com")));
        assert_eq!((mine.state, mine.claim_label), (ClaimState::Yours, None));
        let theirs = claim_view(Some(owner("u1")), Some(("u2", "b@x.com")));
        assert_eq!(theirs.state, ClaimState::Theirs);
        assert!(theirs.says.contains("u1@example.com"));
        assert!(
            claim_view(Some(owner("u1")), None).claim_label.is_none(),
            "signed out can't claim"
        );
    }
}
