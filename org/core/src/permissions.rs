//! Who may do what in a shared org: pure rules (`server/src/services/access.ts`; features
//! `access/invitations`, `access/membership`, `access/resources`). Decision D17: a team's org lives
//! on one Rust server, and each person is a member with one role. `org_store::members` applies
//! these rules in the same transaction as the change.
//!
//! **Kite's own rules.** Three fixed roles instead of a grant per permission, because
//! a team is at most 10 people. An invite names an email, and only that login can accept it, so a
//! forwarded link is useless. A person who isn't a member gets "not found", never "forbidden",
//! so nothing shows that an org exists.

use crate::error::{OrgError, Result};

/// How long a device's claim on a run lasts without a heartbeat, in seconds. Long enough to
/// survive a brief network drop, short enough that a lost Mac doesn't hold a task for long.
pub const RUN_LEASE_SECS: i64 = 60;

/// How many days an invite stays valid.
pub const INVITE_DAYS: i64 = 7;

str_enum! {
    /// A person's role in one org.
    MemberRole { Owner => "owner", Admin => "admin", Member => "member" }
}

/// Whether `actor` may invite someone as `role`. Nobody is invited as an owner: an owner
/// promotes a member they've seen join. An admin can't create another admin.
pub fn can_invite(actor: MemberRole, role: MemberRole) -> bool {
    matches!(
        (actor, role),
        (MemberRole::Owner, MemberRole::Admin | MemberRole::Member)
            | (MemberRole::Admin, MemberRole::Member)
    )
}

/// Whether `actor` may see and revoke invites.
pub fn can_manage_invites(actor: MemberRole) -> bool {
    matches!(actor, MemberRole::Owner | MemberRole::Admin)
}

/// Whether `actor` may change anyone's role. Only an owner may.
pub fn can_change_role(actor: MemberRole) -> bool {
    actor == MemberRole::Owner
}

/// Whether `actor` may hire agents, resume any agent and move one between devices.
pub fn can_manage_agents(actor: MemberRole) -> bool {
    matches!(actor, MemberRole::Owner | MemberRole::Admin)
}

/// Whether `actor` may remove someone with `target`'s role. Anyone may leave; an owner may
/// remove anyone; an admin may remove plain members only.
pub fn can_remove(actor: MemberRole, target: MemberRole, is_self: bool) -> bool {
    is_self
        || actor == MemberRole::Owner
        || (actor == MemberRole::Admin && target == MemberRole::Member)
}

/// Whether `actor` may take or release a task another person has claimed. The claimant may
/// release their own; owners and admins may hand any task over.
pub fn can_move_claim(actor: MemberRole, is_claimant: bool) -> bool {
    is_claimant || can_manage_agents(actor)
}

/// Whether a change would leave the org with no owner, which nobody could then recover.
/// `new_role` is `None` when the person is being removed.
pub fn leaves_no_owner(target: MemberRole, new_role: Option<MemberRole>, owners: i64) -> bool {
    target == MemberRole::Owner && new_role != Some(MemberRole::Owner) && owners <= 1
}

/// An email in the one form Kite compares: trimmed and lowercase.
pub fn clean_email(email: &str) -> Result<String> {
    let e = email.trim().to_lowercase();
    let valid = !e.chars().any(char::is_whitespace)
        && e.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain.contains('.')
                && !domain.contains('@')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        });
    if valid {
        Ok(e)
    } else {
        Err(OrgError::invalid("Enter a valid email address"))
    }
}

#[cfg(test)]
mod tests {
    use super::MemberRole::*;
    use super::*;

    #[test]
    fn invites_never_create_owners_or_outrank_the_inviter() {
        assert!(can_invite(Owner, Admin) && can_invite(Owner, Member) && can_invite(Admin, Member));
        for actor in MemberRole::ALL {
            assert!(!can_invite(*actor, Owner), "{actor}");
        }
        assert!(!can_invite(Admin, Admin));
        assert!(!can_invite(Member, Member));
        assert!(
            can_manage_invites(Owner) && can_manage_invites(Admin) && !can_manage_invites(Member)
        );
    }

    #[test]
    fn roles_and_removal_follow_rank() {
        assert!(can_change_role(Owner) && !can_change_role(Admin) && !can_change_role(Member));
        assert!(can_remove(Owner, Owner, false) && can_remove(Owner, Admin, false));
        assert!(can_remove(Admin, Member, false));
        assert!(!can_remove(Admin, Admin, false) && !can_remove(Admin, Owner, false));
        assert!(!can_remove(Member, Member, false));
        assert!(can_remove(Member, Member, true), "anyone may leave");
    }

    #[test]
    fn claims_are_released_by_their_claimant_or_a_manager() {
        assert!(can_move_claim(Member, true));
        assert!(!can_move_claim(Member, false));
        assert!(can_move_claim(Admin, false) && can_move_claim(Owner, false));
    }

    #[test]
    fn the_last_owner_stays() {
        assert!(leaves_no_owner(Owner, None, 1));
        assert!(leaves_no_owner(Owner, Some(Admin), 1));
        assert!(!leaves_no_owner(Owner, None, 2));
        assert!(!leaves_no_owner(Owner, Some(Owner), 1));
        assert!(!leaves_no_owner(Admin, None, 1));
    }

    #[test]
    fn emails_are_compared_in_one_form() {
        assert_eq!(
            clean_email("  Sam@Example.COM ").unwrap(),
            "sam@example.com"
        );
        for bad in [
            "",
            "sam",
            "@x.com",
            "sam@",
            "sam@x",
            "a b@x.com",
            "a@b@x.com",
            "a@.com",
            "a@x.",
        ] {
            assert!(clean_email(bad).is_err(), "{bad}");
        }
    }
}
