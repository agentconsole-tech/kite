//! Private tasks and projects in a shared org (store v31), with three people:
//! an owner, and two members. Hidden work must read as "not found".

use org_core::permissions::MemberRole;
use org_core::OrgError;
use org_store::members::Person;
use org_store::orgs::NewOrg;
use org_store::OrgStore;

fn person(id: &str) -> Person {
    Person {
        user_id: id.into(),
        email: format!("{id}@x.io"),
    }
}

fn team() -> (OrgStore, String) {
    let s = OrgStore::open_in_memory().unwrap();
    let org = s
        .create_team_org(
            &person("own"),
            NewOrg {
                name: "Acme".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    for (who, hash) in [("ann", "h-ann"), ("bob", "h-bob")] {
        s.invite_member(
            &person("own"),
            &org,
            &format!("{who}@x.io"),
            MemberRole::Member,
            hash,
        )
        .unwrap();
        s.accept_invite(&person(who), hash).unwrap();
    }
    (s, org)
}

fn sees(s: &OrgStore, who: &str, org: &str) -> Vec<String> {
    s.shared_tasks(who, org)
        .unwrap()
        .tasks
        .into_iter()
        .map(|t| t.title)
        .collect()
}

#[test]
fn a_private_task_is_hidden_until_shared_and_children_inherit() {
    let (s, org) = team();
    let parent = s
        .create_shared_task(
            &person("ann"),
            &org,
            "Salary review",
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap()
        .task;
    let child = s
        .create_task(
            &person("ann").actor(),
            org_store::tasks::NewTask {
                org_id: org.clone(),
                title: "Collect numbers".into(),
                parent_id: Some(parent.id.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    s.create_shared_task(
        &person("ann"),
        &org,
        "Team offsite",
        None,
        None,
        None,
        None,
        None,
    )
    .unwrap();

    assert!(
        s.set_task_private(&person("bob"), &org, &parent.id, true)
            .is_err(),
        "bob didn't make it and isn't an admin"
    );
    let access = s
        .set_task_private(&person("ann"), &org, &parent.id, true)
        .unwrap();
    assert!(access.private && access.can_manage);
    assert!(
        s.set_task_private(&person("ann"), &org, &child.id, false)
            .is_err(),
        "a child cannot be made public under a private parent"
    );
    assert_eq!(
        sees(&s, "bob", &org),
        ["Team offsite"],
        "the private parent and its child are hidden"
    );
    assert!(
        matches!(
            s.shared_task("bob", &org, &child.id),
            Err(OrgError::NotFound { .. })
        ),
        "not found, never forbidden"
    );
    assert!(s.shared_comments("bob", &org, &parent.id).is_err());
    assert_eq!(sees(&s, "own", &org).len(), 3, "org owners see everything");

    // Sharing the parent shows the child too (inherited).
    let access = s
        .share_task(&person("ann"), &org, &parent.id, "BOB@x.io", true)
        .unwrap();
    assert_eq!(access.shared_with, ["bob@x.io"]);
    assert_eq!(sees(&s, "bob", &org).len(), 3);
    assert_eq!(
        s.task_access(&person("bob"), &org, &child.id)
            .unwrap()
            .inherited_from,
        vec![parent.identifier.clone()]
    );
    assert!(
        !s.task_access(&person("bob"), &org, &parent.id)
            .unwrap()
            .can_manage,
        "a shared reader can't manage it"
    );

    s.share_task(&person("ann"), &org, &parent.id, "bob@x.io", false)
        .unwrap();
    assert_eq!(sees(&s, "bob", &org), ["Team offsite"], "revoked");
    s.set_task_private(&person("ann"), &org, &parent.id, false)
        .unwrap();
    assert_eq!(sees(&s, "bob", &org).len(), 3, "public again");
    assert!(s
        .share_task(&person("ann"), &org, &parent.id, "stranger@x.io", true)
        .is_err());
}

#[test]
fn a_private_project_hides_its_tasks_from_non_members() {
    let (s, org) = team();
    let p = s
        .create_project(
            &person("own").actor(),
            org_store::work::NewProject {
                org_id: org.clone(),
                name: "Acquisition".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let t = s
        .create_task(
            &person("own").actor(),
            org_store::tasks::NewTask {
                org_id: org.clone(),
                title: "Due diligence".into(),
                project_id: Some(p.id.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    assert!(
        s.set_project_private(&person("ann"), &org, &p.id, true)
            .is_err(),
        "members can't"
    );
    s.set_project_private(&person("own"), &org, &p.id, true)
        .unwrap();
    assert!(
        s.set_task_private(&person("own"), &org, &t.id, false)
            .is_err(),
        "a task cannot be made public inside a private project"
    );
    assert!(sees(&s, "ann", &org).is_empty());
    assert_eq!(
        s.set_project_member(&person("own"), &org, &p.id, "ann@x.io", true)
            .unwrap(),
        ["ann@x.io"]
    );
    assert_eq!(sees(&s, "ann", &org), ["Due diligence"]);
    assert!(sees(&s, "bob", &org).is_empty());
}
