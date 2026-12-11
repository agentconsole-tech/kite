//! Secret metadata and keys in SQLite (M2 slice 8): only the Board manages them,
//! bindings stay inside their org, and no value can be in the database file.

use org_core::secrets::BindingTarget;
use org_core::{Actor, AgentRole, OrgError};
use org_store::agents::NewAgent;
use org_store::orgs::NewOrg;
use org_store::secrets::NewBinding;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("board".into())
}

fn agent(s: &OrgStore, org: &str, name: &str) -> String {
    s.hire_agent(
        &board(),
        NewAgent {
            org_id: org.into(),
            name: name.into(),
            role: AgentRole::Engineer,
            title: None,
            icon: None,
            reports_to: None,
            capabilities: None,
            provider: "claude".into(),
            account_id: None,
            model: None,
            effort: None,
            instructions: String::new(),
            autonomy: None,
            built_in: false,
        },
    )
    .unwrap()
    .agent
    .id
}

fn binding(org: &str, target: &str, env: &str, secret: Option<&str>) -> NewBinding {
    NewBinding {
        org_id: org.into(),
        target_type: BindingTarget::Agent,
        target_id: target.into(),
        env_key: env.into(),
        secret_id: secret.map(Into::into),
        definition_id: None,
        required: true,
    }
}

#[test]
fn only_the_board_manages_secrets() {
    let s = OrgStore::open_in_memory().unwrap();
    let org = s
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let a = agent(&s, &org, "Eng");
    let me = Actor::Agent(a.clone());
    assert!(matches!(
        s.create_secret(&me, &"x".to_string(), &org, "K", None),
        Err(OrgError::Forbidden { .. })
    ));
    let sec = s
        .create_secret(&board(), &"s1".to_string(), &org, "K", None)
        .unwrap();
    assert!(matches!(
        s.record_rotation(&me, &sec.id, 1),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(matches!(
        s.delete_secret(&me, &sec.id),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(matches!(
        s.bind_secret(&me, binding(&org, &a, "K", Some(&sec.id))),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(matches!(
        s.create_user_secret_definition(&me, &org, "D", None),
        Err(OrgError::Forbidden { .. })
    ));
}

#[test]
fn a_stale_rotation_loses() {
    let s = OrgStore::open_in_memory().unwrap();
    let org = s
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    s.create_secret(&board(), &"s1".to_string(), &org, "K", None)
        .unwrap();
    s.record_rotation(&board(), &"s1".to_string(), 1).unwrap();
    assert!(matches!(
        s.record_rotation(&board(), &"s1".to_string(), 1),
        Err(OrgError::Conflict { .. })
    ));
    assert_eq!(s.secret("s1").unwrap().latest_version, 2);
}

#[test]
fn bindings_stay_in_their_org_and_refuse_dangerous_names() {
    let s = OrgStore::open_in_memory().unwrap();
    let org = s
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let other = s
        .create_org(
            &board(),
            NewOrg {
                name: "Other".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let a = agent(&s, &org, "Eng");
    let foreign_agent = agent(&s, &other, "Far");
    let sec = s
        .create_secret(&board(), &"s1".to_string(), &org, "K", None)
        .unwrap();
    let foreign = s
        .create_secret(&board(), &"s2".to_string(), &other, "K", None)
        .unwrap();

    assert!(s
        .bind_secret(&board(), binding(&org, &a, "PATH", Some(&sec.id)))
        .is_err());
    assert!(s
        .bind_secret(
            &board(),
            binding(&org, &a, "DYLD_INSERT_LIBRARIES", Some(&sec.id))
        )
        .is_err());
    assert!(
        s.bind_secret(&board(), binding(&org, &a, "KEY", None))
            .is_err(),
        "needs a source"
    );
    assert!(
        s.bind_secret(&board(), binding(&org, &a, "KEY", Some(&foreign.id)))
            .is_err(),
        "another org's secret"
    );
    assert!(
        s.bind_secret(
            &board(),
            binding(&org, &foreign_agent, "KEY", Some(&sec.id))
        )
        .is_err(),
        "another org's agent"
    );
    s.bind_secret(&board(), binding(&org, &a, "KEY", Some(&sec.id)))
        .unwrap();
    assert!(
        matches!(
            s.bind_secret(&board(), binding(&org, &a, "KEY", Some(&sec.id))),
            Err(OrgError::Conflict { .. })
        ),
        "one per variable"
    );
    assert_eq!(s.secret("s1").unwrap().used_by[0].target_name, "Eng");

    // A secret's name is free again after delete, once nothing uses it.
    let b = s
        .secret_bindings(&board(), BindingTarget::Agent, &a)
        .unwrap()
        .remove(0);
    s.unbind_secret(&board(), &b.id).unwrap();
    s.delete_secret(&board(), &"s1".to_string()).unwrap();
    assert!(s.secrets(&org).unwrap().is_empty());
    s.create_secret(&board(), &"s3".to_string(), &org, "K", None)
        .unwrap();
}

#[test]
fn project_and_agent_bindings_merge_with_the_agent_winning() {
    let s = OrgStore::open_in_memory().unwrap();
    let org = s
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let a = agent(&s, &org, "Eng");
    let p = s
        .create_project(
            &board(),
            org_store::work::NewProject {
                org_id: org.clone(),
                name: "App".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    s.create_secret(&board(), &"sp".to_string(), &org, "ProjectKey", None)
        .unwrap();
    s.create_secret(&board(), &"sa".to_string(), &org, "AgentKey", None)
        .unwrap();
    let mut nb = binding(&org, &p, "KEY", Some("sp"));
    nb.target_type = BindingTarget::Project;
    s.bind_secret(&board(), nb).unwrap();
    let refs = s.run_secret_refs(&a, Some(&p), "board").unwrap();
    assert_eq!(refs[0].name, "ProjectKey");
    assert!(
        s.run_secret_refs(&a, None, "board").unwrap().is_empty(),
        "no project, no project secrets"
    );
    s.bind_secret(&board(), binding(&org, &a, "KEY", Some("sa")))
        .unwrap();
    assert_eq!(
        s.run_secret_refs(&a, Some(&p), "board").unwrap()[0].name,
        "AgentKey"
    );
}
