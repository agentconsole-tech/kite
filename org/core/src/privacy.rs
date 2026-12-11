//! Private tasks and projects in a shared org (`tasks/privacy`,
//! `projects/privacy`). Pure rules; `org-store::shared` applies them to every
//! member read, so a hidden task is "not found", never "forbidden" (the
//! shared-org rule), and every route that reads a task inherits it.
//!
//! - A task or project is **private** when it has an owner (the person who
//!   made it private). Its owner and the people it's shared with can see it.
//! - **Inheritance:** access to a private task gives access to the tasks
//!   below it; a task under a private parent is hidden from people who can
//!   see neither it nor any ancestor. Sharing only a child shares only the
//!   child. A private project hides all its tasks from non-members.
//! - The task's **creator** always sees it, and **org owners** see
//!   everything (they're accountable for the org). Agents aren't members:
//!   they work on what they're assigned, whatever its privacy.
//! - Only the owner of the private item, its creator, or an org owner/admin
//!   may change its privacy or audience.

use crate::permissions::MemberRole;

/// One task in a chain (the task first, then its ancestors), as privacy sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Node {
    /// The person who made it private; `None` = not private.
    pub private_owner: Option<String>,
    /// People it's shared with.
    pub grants: Vec<String>,
    /// The person who created it.
    pub creator: Option<String>,
}

/// A project's audience.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectAccess {
    pub private_owner: Option<String>,
    pub members: Vec<String>,
}

fn has(node: &Node, viewer: &str) -> bool {
    node.private_owner.as_deref() == Some(viewer) || node.grants.iter().any(|g| g == viewer)
}

/// Can `viewer` (with `role`) see the task whose chain is `chain` (task first)?
pub fn task_visible(
    viewer: &str,
    role: MemberRole,
    chain: &[Node],
    project: Option<&ProjectAccess>,
) -> bool {
    if role == MemberRole::Owner {
        return true;
    }
    if chain.first().and_then(|t| t.creator.as_deref()) == Some(viewer) {
        return true;
    }
    if let Some(p) = project {
        if p.private_owner.is_some()
            && p.private_owner.as_deref() != Some(viewer)
            && !p.members.iter().any(|m| m == viewer)
        {
            return false;
        }
    }
    if chain.iter().all(|n| n.private_owner.is_none()) {
        return true;
    }
    chain.iter().any(|n| has(n, viewer))
}

/// Can `viewer` (with `role`) see a project? Public projects: every member.
/// Private: the org's owners, the project's owner and its members.
pub fn project_visible(viewer: &str, role: MemberRole, project: &ProjectAccess) -> bool {
    role == MemberRole::Owner
        || project.private_owner.is_none()
        || project.private_owner.as_deref() == Some(viewer)
        || project.members.iter().any(|m| m == viewer)
}

/// May `viewer` change the privacy or audience of an item with this owner and creator?
pub fn can_manage(
    viewer: &str,
    role: MemberRole,
    private_owner: Option<&str>,
    creator: Option<&str>,
) -> bool {
    matches!(role, MemberRole::Owner | MemberRole::Admin)
        || private_owner == Some(viewer)
        || creator == Some(viewer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn private(owner: &str, grants: &[&str]) -> Node {
        Node {
            private_owner: Some(owner.into()),
            grants: grants.iter().map(|g| g.to_string()).collect(),
            creator: Some(owner.into()),
        }
    }
    fn public() -> Node {
        Node::default()
    }

    #[test]
    fn public_work_is_visible_to_members() {
        assert!(task_visible(
            "bob",
            MemberRole::Member,
            &[public(), public()],
            None
        ));
    }

    #[test]
    fn a_private_task_shows_to_its_owner_grants_and_org_owners_only() {
        let t = [private("ann", &["cy"])];
        assert!(task_visible("ann", MemberRole::Member, &t, None));
        assert!(task_visible("cy", MemberRole::Member, &t, None));
        assert!(!task_visible("bob", MemberRole::Member, &t, None));
        assert!(
            !task_visible("bob", MemberRole::Admin, &t, None),
            "admins manage, they don't read everything"
        );
        assert!(task_visible("bob", MemberRole::Owner, &t, None));
    }

    #[test]
    fn access_inherits_downwards_and_a_shared_child_shares_only_the_child() {
        // child (public) under a private parent shared with cy.
        let chain = [public(), private("ann", &["cy"])];
        assert!(
            task_visible("cy", MemberRole::Member, &chain, None),
            "parent access reaches the child"
        );
        assert!(
            !task_visible("bob", MemberRole::Member, &chain, None),
            "hidden with its private parent"
        );
        let shared_child = [
            Node {
                grants: vec!["bob".into()],
                ..public()
            },
            private("ann", &[]),
        ];
        assert!(task_visible("bob", MemberRole::Member, &shared_child, None));
        assert!(
            !task_visible("bob", MemberRole::Member, &shared_child[1..], None),
            "but not the parent"
        );
    }

    #[test]
    fn a_private_project_hides_its_tasks_from_non_members() {
        let p = ProjectAccess {
            private_owner: Some("ann".into()),
            members: vec!["cy".into()],
        };
        assert!(task_visible(
            "cy",
            MemberRole::Member,
            &[public()],
            Some(&p)
        ));
        assert!(!task_visible(
            "bob",
            MemberRole::Member,
            &[public()],
            Some(&p)
        ));
        let own = [Node {
            creator: Some("bob".into()),
            ..public()
        }];
        assert!(
            task_visible("bob", MemberRole::Member, &own, Some(&p)),
            "the creator still sees their task"
        );
    }

    #[test]
    fn who_may_change_privacy() {
        assert!(can_manage("ann", MemberRole::Member, Some("ann"), None));
        assert!(can_manage("bob", MemberRole::Member, None, Some("bob")));
        assert!(can_manage("bob", MemberRole::Admin, Some("ann"), None));
        assert!(!can_manage(
            "bob",
            MemberRole::Member,
            Some("ann"),
            Some("ann")
        ));
    }
}
