//! Agent-built maps (`map_builds`, v56): who may start one, one in flight per
//! target, hidden from task lists, and a finish that happens once.

use org_core::map_build::{MapBuildKind, MapBuildState};
use org_core::{Actor, AgentRole, OrgError, TaskOrigin, TaskStatus};
use org_store::agents::NewAgent;
use org_store::map_builds::NewMapBuild;
use org_store::orgs::NewOrg;
use org_store::tasks::TaskQuery;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("user-1".into())
}

fn setup(s: &OrgStore) -> (String, String) {
    let org = s.create_org(&board(), NewOrg { name: "Acme".into(), ..Default::default() }).unwrap().id;
    let a = s
        .hire_agent(
            &board(),
            NewAgent {
                org_id: org.clone(),
                name: "Archie".into(),
                role: AgentRole::Engineer,
                title: None,
                icon: None,
                reports_to: None,
                capabilities: None,
                provider: "codex".into(),
                account_id: None,
                model: None,
                effort: None,
                instructions: "x".into(),
                autonomy: None,
                built_in: false,
            },
        )
        .unwrap()
        .agent
        .id;
    (org, a)
}

fn new(org: &str, agent: &str, service: Option<&str>) -> NewMapBuild {
    NewMapBuild {
        org_id: org.into(),
        repo_path: "/code/app".into(),
        project_id: None,
        kind: if service.is_some() { MapBuildKind::Service } else { MapBuildKind::System },
        service_id: service.map(str::to_string),
        service_label: service.map(str::to_string),
        agent_id: agent.into(),
        document_key: "system-design".into(),
        commit: Some("abc123".into()),
        request: "Draw it".into(),
        title: "Map: system design of app".into(),
    }
}

#[test]
fn a_build_is_a_hidden_task_for_one_agent_and_finishes_once() {
    let s = OrgStore::open_in_memory().unwrap();
    let (org, a) = setup(&s);

    // A paused agent (new hires start paused) can't take it.
    let paused = s.start_map_build(&board(), new(&org, &a, None)).unwrap_err();
    assert!(matches!(paused, OrgError::Conflict { .. }), "{paused:?}");
    s.resume_agent(&board(), &a).unwrap();
    // Only the Board starts one.
    assert!(matches!(s.start_map_build(&Actor::Agent(a.clone()), new(&org, &a, None)), Err(OrgError::Forbidden { .. })));

    let (build, task) = s.start_map_build(&board(), new(&org, &a, None)).unwrap();
    assert_eq!(build.state, MapBuildState::Building);
    assert_eq!(task.origin, TaskOrigin::MapBuild);
    assert_eq!(task.assignee_agent_id.as_deref(), Some(a.as_str()));
    assert_eq!(s.map_build_for_task(&task.id).unwrap().unwrap().id, build.id);

    // One in flight per target; another service is another target.
    assert!(matches!(s.start_map_build(&board(), new(&org, &a, None)), Err(OrgError::Conflict { .. })));
    s.start_map_build(&board(), new(&org, &a, Some("service:api"))).unwrap();

    // Hidden from the company's task list.
    let listed = s.tasks(&TaskQuery { org_id: org.clone(), ..Default::default() }).unwrap();
    assert!(listed.tasks.iter().all(|t| t.origin != TaskOrigin::MapBuild));

    s.finish_map_build(&build.id, Err("The agent finished without drawing the map")).unwrap();
    let done = s.map_build(&build.id).unwrap();
    assert_eq!(done.state, MapBuildState::Failed);
    assert_eq!(done.error.as_deref(), Some("The agent finished without drawing the map"));
    assert_eq!(s.task(&task.id).unwrap().status, TaskStatus::Cancelled);
    // A second finish changes nothing.
    s.finish_map_build(&build.id, Ok(("doc".into(), 1))).unwrap();
    assert_eq!(s.map_build(&build.id).unwrap().state, MapBuildState::Failed);

    // Newest first, and a finished build frees the target.
    let (again, _) = s.start_map_build(&board(), new(&org, &a, None)).unwrap();
    assert_eq!(s.map_builds(&org, Some("/code/app")).unwrap()[0].id, again.id);
}
