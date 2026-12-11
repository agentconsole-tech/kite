//! Members and invites of a shared org (the access service, `invites`; features
//! `access/invitations`, `access/membership`, `access/resources`). Rules are
//! `org_core::permissions`, and each is checked in the same transaction as its change.
//!
//! Each method takes who is acting and looks up their role itself, so a server route can't
//! forget the check. Someone who isn't a member gets "not found". Only a hash of an invite's
//! token is stored. The token itself is in no row and no Ledger entry.

use chrono::Duration;
use org_core::permissions::{
    can_change_role, can_invite, can_manage_invites, can_remove, clean_email, leaves_no_owner,
    MemberRole, INVITE_DAYS,
};
use org_core::{Actor, Id, Org, OrgError, Result, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::ledger::{self, Entry};
use crate::orgs::{insert_org, load_org, row_to_org, NewOrg};
use crate::sql;
use crate::OrgStore;

/// A signed-in person, as their login token says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub user_id: Id,
    pub email: String,
}

impl Person {
    /// This person as the author of a Ledger entry.
    pub fn actor(&self) -> Actor {
        Actor::Board(self.user_id.clone())
    }
}

/// One person in one org.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub org_id: Id,
    pub user_id: Id,
    pub email: String,
    pub role: MemberRole,
    pub joined_at: Timestamp,
}

/// An invite that can still be accepted. The token's hash is never returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    pub id: Id,
    pub org_id: Id,
    pub email: String,
    pub role: MemberRole,
    pub created_by: Id,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
}

fn row_to_member(r: &Row<'_>) -> rusqlite::Result<Member> {
    Ok(Member {
        org_id: r.get("org_id")?,
        user_id: r.get("user_id")?,
        email: r.get("email")?,
        role: sql::get_enum(r, "role", MemberRole::parse)?,
        joined_at: sql::get_ts(r, "joined_at")?,
    })
}

fn row_to_invite(r: &Row<'_>) -> rusqlite::Result<Invite> {
    Ok(Invite {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        email: r.get("email")?,
        role: sql::get_enum(r, "role", MemberRole::parse)?,
        created_by: r.get("created_by")?,
        expires_at: sql::get_ts(r, "expires_at")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

pub(crate) fn find_member(c: &Connection, org_id: &str, user_id: &str) -> Result<Option<Member>> {
    c.query_row(
        "SELECT * FROM org_members WHERE org_id = ?1 AND user_id = ?2",
        [org_id, user_id],
        row_to_member,
    )
    .optional()
    .map_err(sql::err)
}

/// The caller's role, or "not found" so a non-member can't tell the org exists.
pub(crate) fn role_in(c: &Connection, org_id: &str, user_id: &str) -> Result<MemberRole> {
    find_member(c, org_id, user_id)?
        .map(|m| m.role)
        .ok_or_else(|| OrgError::not_found("Org"))
}

fn owner_count(c: &Connection, org_id: &str) -> Result<i64> {
    c.query_row(
        "SELECT COUNT(*) FROM org_members WHERE org_id = ?1 AND role = 'owner'",
        [org_id],
        |r| r.get(0),
    )
    .map_err(sql::err)
}

fn insert_member(
    c: &Connection,
    org_id: &str,
    user_id: &str,
    email: &str,
    role: MemberRole,
    now: Timestamp,
) -> Result<()> {
    c.execute("INSERT INTO org_members (org_id, user_id, email, role, joined_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![org_id, user_id, email, role.as_str(), sql::ts(now)]).map_err(sql::err)?;
    Ok(())
}

impl OrgStore {
    /// Create a shared org with this person as its first owner, in one transaction, so an
    /// org can never exist that nobody can reach.
    pub fn create_team_org(&self, person: &Person, new: NewOrg) -> Result<Org> {
        let email = clean_email(&person.email)?;
        let name = new.name.trim().to_string();
        if name.is_empty() {
            return Err(OrgError::invalid("An org needs a name"));
        }
        let actor = person.actor();
        self.write(|tx, now| {
            let org = insert_org(tx, now, &actor, &name, &new)?;
            insert_member(tx, &org.id, &person.user_id, &email, MemberRole::Owner, now)?;
            ledger::record(
                tx,
                now,
                Entry::new(&org.id, &actor, "member.added", "member", &person.user_id)
                    .details(serde_json::json!({ "email": email, "role": MemberRole::Owner })),
            )?;
            Ok(org)
        })
    }

    /// The orgs this person belongs to. No other org is ever listed.
    pub fn member_orgs(&self, user_id: &str) -> Result<Vec<Org>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT o.* FROM orgs o JOIN org_members m ON m.org_id = o.id WHERE m.user_id = ?1 ORDER BY o.created_at, o.id").map_err(sql::err)?;
            let rows = stmt.query_map([user_id], row_to_org).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)
        })
    }

    /// One org, for a member.
    pub fn member_org(&self, user_id: &str, org_id: &str) -> Result<Org> {
        self.read(|c| {
            role_in(c, org_id, user_id)?;
            load_org(c, org_id)
        })
    }

    /// Everyone in an org, for a member.
    pub fn org_members(&self, user_id: &str, org_id: &str) -> Result<Vec<Member>> {
        self.read(|c| {
            role_in(c, org_id, user_id)?;
            let mut stmt = c
                .prepare("SELECT * FROM org_members WHERE org_id = ?1 ORDER BY joined_at, user_id")
                .map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_member).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)
        })
    }

    /// Invite an email. A newer invite replaces any earlier one still open for that email, so
    /// only the latest link works. `token_hash` is the hash of a token the caller made.
    pub fn invite_member(
        &self,
        person: &Person,
        org_id: &Id,
        email: &str,
        role: MemberRole,
        token_hash: &str,
    ) -> Result<Invite> {
        let email = clean_email(email)?;
        let actor = person.actor();
        self.write(|tx, now| {
            let mine = role_in(tx, org_id, &person.user_id)?;
            if !can_invite(mine, role) {
                return Err(OrgError::forbidden(format!("A {mine} can't invite someone as {role}")));
            }
            let taken: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM org_members WHERE org_id = ?1 AND email = ?2)", [org_id.as_str(), email.as_str()], |r| r.get(0)).map_err(sql::err)?;
            if taken {
                return Err(OrgError::conflict(format!("{email} is already a member"), None));
            }
            tx.execute("UPDATE org_invites SET revoked_at = ?1 WHERE org_id = ?2 AND email = ?3 AND accepted_at IS NULL AND revoked_at IS NULL", params![sql::ts(now), org_id, email]).map_err(sql::err)?;
            let id = sql::new_id();
            let expires = now + Duration::days(INVITE_DAYS);
            tx.execute(
                "INSERT INTO org_invites (id, org_id, email, role, token_hash, created_by, expires_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![id, org_id, email, role.as_str(), token_hash, person.user_id, sql::ts(expires), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, &actor, "member.invited", "invite", &id).details(serde_json::json!({ "email": email, "role": role })))?;
            tx.query_row("SELECT * FROM org_invites WHERE id = ?1", [&id], row_to_invite).map_err(sql::err)
        })
    }

    /// Invites that can still be accepted, for an owner or admin.
    pub fn org_invites(&self, user_id: &str, org_id: &str) -> Result<Vec<Invite>> {
        let now = self.now();
        self.read(|c| {
            if !can_manage_invites(role_in(c, org_id, user_id)?) {
                return Err(OrgError::forbidden("Only owners and admins can see invites"));
            }
            let mut stmt = c.prepare("SELECT * FROM org_invites WHERE org_id = ?1 AND accepted_at IS NULL AND revoked_at IS NULL ORDER BY created_at, id").map_err(sql::err)?;
            let rows = stmt.query_map([org_id], row_to_invite).map_err(sql::err)?;
            let all = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql::err)?;
            Ok(all.into_iter().filter(|i| i.expires_at > now).collect())
        })
    }

    /// Cancel an open invite, for an owner or admin of its org.
    pub fn revoke_invite(&self, person: &Person, org_id: &Id, invite_id: &Id) -> Result<()> {
        let actor = person.actor();
        self.write(|tx, now| {
            if !can_manage_invites(role_in(tx, org_id, &person.user_id)?) {
                return Err(OrgError::forbidden("Only owners and admins can cancel invites"));
            }
            let changed = tx.execute("UPDATE org_invites SET revoked_at = ?1 WHERE id = ?2 AND org_id = ?3 AND accepted_at IS NULL AND revoked_at IS NULL", params![sql::ts(now), invite_id, org_id]).map_err(sql::err)?;
            if changed == 0 {
                return Err(OrgError::not_found("Invite"));
            }
            ledger::record(tx, now, Entry::new(org_id, &actor, "member.invite_revoked", "invite", invite_id))?;
            Ok(())
        })
    }

    /// Join through an invite: it must be open, unexpired and for this person's email. A wrong
    /// email leaves it usable by the right one. A token that isn't valid is "not found".
    pub fn accept_invite(&self, person: &Person, token_hash: &str) -> Result<Member> {
        let email = clean_email(&person.email)?;
        let actor = person.actor();
        self.write(|tx, now| {
            let invite = tx.query_row("SELECT * FROM org_invites WHERE token_hash = ?1 AND accepted_at IS NULL AND revoked_at IS NULL", [token_hash], row_to_invite).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Invite"))?;
            if invite.expires_at <= now {
                return Err(OrgError::conflict("This invite has expired. Ask for a new one.", None));
            }
            if invite.email != email {
                return Err(OrgError::forbidden("This invite is for a different email. Sign in with the address it was sent to."));
            }
            if find_member(tx, &invite.org_id, &person.user_id)?.is_some() {
                return Err(OrgError::conflict("You're already a member of this org", None));
            }
            tx.execute("UPDATE org_invites SET accepted_at = ?1 WHERE id = ?2", params![sql::ts(now), invite.id]).map_err(sql::err)?;
            insert_member(tx, &invite.org_id, &person.user_id, &email, invite.role, now)?;
            ledger::record(tx, now, Entry::new(&invite.org_id, &actor, "member.added", "member", &person.user_id).details(serde_json::json!({ "email": email, "role": invite.role, "inviteId": invite.id })))?;
            find_member(tx, &invite.org_id, &person.user_id)?.ok_or_else(|| OrgError::not_found("Member"))
        })
    }

    /// Change someone's role, for an owner. An org always keeps one owner.
    pub fn set_member_role(
        &self,
        person: &Person,
        org_id: &Id,
        target_id: &str,
        role: MemberRole,
    ) -> Result<Member> {
        let actor = person.actor();
        self.write(|tx, now| {
            if !can_change_role(role_in(tx, org_id, &person.user_id)?) {
                return Err(OrgError::forbidden("Only an owner can change roles"));
            }
            let target =
                find_member(tx, org_id, target_id)?.ok_or_else(|| OrgError::not_found("Member"))?;
            if leaves_no_owner(target.role, Some(role), owner_count(tx, org_id)?) {
                return Err(OrgError::conflict(
                    "An org needs an owner. Make someone else an owner first.",
                    None,
                ));
            }
            tx.execute(
                "UPDATE org_members SET role = ?1 WHERE org_id = ?2 AND user_id = ?3",
                params![role.as_str(), org_id, target_id],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(org_id, &actor, "member.role_changed", "member", target_id)
                    .details(serde_json::json!({ "from": target.role, "to": role })),
            )?;
            find_member(tx, org_id, target_id)?.ok_or_else(|| OrgError::not_found("Member"))
        })
    }

    /// Remove someone, or leave. Access ends at once, since every call looks the role up. Invites
    /// they sent are cancelled too, so someone removed can't have left a way back in.
    pub fn remove_member(&self, person: &Person, org_id: &Id, target_id: &str) -> Result<()> {
        let actor = person.actor();
        self.write(|tx, now| {
            let mine = role_in(tx, org_id, &person.user_id)?;
            let target = find_member(tx, org_id, target_id)?.ok_or_else(|| OrgError::not_found("Member"))?;
            if !can_remove(mine, target.role, person.user_id == target_id) {
                return Err(OrgError::forbidden(format!("A {mine} can't remove a {}", target.role)));
            }
            if leaves_no_owner(target.role, None, owner_count(tx, org_id)?) {
                return Err(OrgError::conflict("An org needs an owner. Make someone else an owner first.", None));
            }
            tx.execute("DELETE FROM org_members WHERE org_id = ?1 AND user_id = ?2", [org_id.as_str(), target_id]).map_err(sql::err)?;
            tx.execute("UPDATE org_invites SET revoked_at = ?1 WHERE org_id = ?2 AND created_by = ?3 AND accepted_at IS NULL AND revoked_at IS NULL", params![sql::ts(now), org_id, target_id]).map_err(sql::err)?;
            // Their Macs can't claim any more, so nothing should wait on them. Runs already
            // under way end when their leases lapse.
            tx.execute("DELETE FROM agent_hosts WHERE device_id IN (SELECT id FROM org_devices WHERE org_id = ?1 AND user_id = ?2)", [org_id.as_str(), target_id]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, &actor, "member.removed", "member", target_id).details(serde_json::json!({ "email": target.email, "role": target.role })))?;
            Ok(())
        })
    }
}
