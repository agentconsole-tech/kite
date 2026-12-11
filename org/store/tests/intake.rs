//! Intake queue, routing and running notes against a real database.

use org_core::{Actor, AgentRole, OrgError, TaskStatus};
use org_store::agents::NewAgent;
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("user-1".into())
}

fn org(s: &OrgStore) -> String {
    s.create_org(
        &board(),
        NewOrg {
            name: "Kite".into(),
            ..Default::default()
        },
    )
    .unwrap()
    .id
}

fn agent(s: &OrgStore, org_id: &str, name: &str, role: AgentRole) -> String {
    let id = s
        .hire_agent(
            &board(),
            NewAgent {
                org_id: org_id.into(),
                name: name.into(),
                role,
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
        .id;
    s.resume_agent(&board(), &id).unwrap();
    id
}

/// A task with no owner, exactly as the Board's composer leaves it.
fn queued(s: &OrgStore, org_id: &str, title: &str) -> org_core::Task {
    s.create_task(
        &board(),
        NewTask {
            org_id: org_id.into(),
            title: title.into(),
            ..Default::default()
        },
    )
    .unwrap()
    .task
}

#[test]
fn unowned_work_waits_in_the_queue_and_a_claim_gives_it_a_router() {
    let s = OrgStore::open_in_memory().unwrap();
    let o = org(&s);
    let ceo = agent(&s, &o, "Ada", AgentRole::Ceo);
    let t = queued(&s, &o, "fix checkout");

    assert_eq!(t.status, TaskStatus::Backlog);
    assert!(t.assignee_agent_id.is_none());

    assert_eq!(s.intake_orgs().unwrap(), vec![o.clone()]);
    let queue = s.intake_queue(&o, 10).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].task.id, t.id);
    assert!(queue[0].claimed_by.is_none());

    let claimed = s.claim_intake(&Actor::System, &t.id, &ceo).unwrap().unwrap();
    assert_eq!(claimed.assignee_agent_id.as_deref(), Some(ceo.as_str()));
    assert_eq!(claimed.status, TaskStatus::Todo);
    assert!(s.triage_pending(&t.id, &ceo).unwrap());
    assert!(s.intake_queue(&o, 10).unwrap().is_empty());
    assert!(s.intake_orgs().unwrap().is_empty());
}

#[test]
fn only_one_claim_wins() {
    let s = OrgStore::open_in_memory().unwrap();
    let o = org(&s);
    let a = agent(&s, &o, "Ada", AgentRole::Ceo);
    let b = agent(&s, &o, "Bea", AgentRole::Cto);
    let t = queued(&s, &o, "ship it");

    assert!(s.claim_intake(&Actor::System, &t.id, &a).unwrap().is_some());
    assert!(s.claim_intake(&Actor::System, &t.id, &b).unwrap().is_none());
    assert_eq!(
        s.task(&t.id).unwrap().assignee_agent_id.as_deref(),
        Some(a.as_str())
    );
}

#[test]
fn routing_hands_the_task_over_with_a_note_and_a_ledger_entry() {
    let s = OrgStore::open_in_memory().unwrap();
    let o = org(&s);
    let ceo = agent(&s, &o, "Ada", AgentRole::Ceo);
    let dev = agent(&s, &o, "Dev", AgentRole::Engineer);
    let t = queued(&s, &o, "fix the login form");
    s.claim_intake(&Actor::System, &t.id, &ceo).unwrap();

    let routed = s
        .route_task(
            &Actor::Agent(ceo.clone()),
            &t.id,
            &dev,
            Some("Dev owns the login form; it is a two-line change."),
        )
        .unwrap();
    assert_eq!(routed.assignee_agent_id.as_deref(), Some(dev.as_str()));
    assert_eq!(routed.status, TaskStatus::Todo);
    assert!(routed.checkout_run_id.is_none());

    let comments = s.comments(&t.id).unwrap();
    assert!(
        comments
            .iter()
            .any(|c| c.body.contains("Dev owns the login form")),
        "{comments:?}"
    );
    // The router's triage claim stays open until its run ends.
    assert!(s.triage_pending(&t.id, &ceo).unwrap());
    s.mark_triaged(&Actor::System, &t.id).unwrap();
    assert!(!s.triage_pending(&t.id, &ceo).unwrap());
    // Idempotent.
    s.mark_triaged(&Actor::System, &t.id).unwrap();
}

#[test]
fn an_agent_cannot_route_work_it_does_not_hold() {
    let s = OrgStore::open_in_memory().unwrap();
    let o = org(&s);
    let dev = agent(&s, &o, "Dev", AgentRole::Engineer);
    let other = agent(&s, &o, "Other", AgentRole::Engineer);
    let t = s
        .create_task(
            &board(),
            NewTask {
                org_id: o,
                title: "owned".into(),
                assignee_agent_id: Some(dev.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;

    assert!(matches!(
        s.route_task(&Actor::Agent(other), &t.id, &dev, None),
        Err(OrgError::Forbidden { .. })
    ));
}

#[test]
fn the_board_can_route_any_open_task() {
    let s = OrgStore::open_in_memory().unwrap();
    let o = org(&s);
    let dev = agent(&s, &o, "Dev", AgentRole::Engineer);
    let t = queued(&s, &o, "unowned");
    let routed = s.route_task(&board(), &t.id, &dev, None).unwrap();
    assert_eq!(routed.assignee_agent_id.as_deref(), Some(dev.as_str()));
}

#[test]
fn notes_roundtrip_and_are_replaced_not_appended() {
    let s = OrgStore::open_in_memory().unwrap();
    let o = org(&s);
    let a = agent(&s, &o, "Ada", AgentRole::Ceo);
    assert!(s.agent_note(&o, &a).unwrap().is_none());

    s.set_agent_note(&Actor::Agent(a.clone()), &o, &a, "Deploys: make release. Stripe key is in Secrets.")
        .unwrap();
    assert!(s
        .agent_note(&o, &a)
        .unwrap()
        .unwrap()
        .contains("make release"));

    s.set_agent_note(&Actor::Agent(a.clone()), &o, &a, "Short.").unwrap();
    assert_eq!(s.agent_note(&o, &a).unwrap().as_deref(), Some("Short."));

    let too_long = "x".repeat(org_core::intake::MAX_NOTE_CHARS + 1);
    assert!(matches!(
        s.set_agent_note(&Actor::Agent(a.clone()), &o, &a, &too_long),
        Err(OrgError::Invalid { .. })
    ));
    assert_eq!(s.agent_note(&o, &a).unwrap().as_deref(), Some("Short."));
}

#[test]
fn the_track_record_counts_finished_work_and_spend() {    let s = OrgStore::open_in_memory().unwrap();
    let o = org(&s);
    let a = agent(&s, &o, "Ada", AgentRole::Engineer);
    let idle = agent(&s, &o, "Bea", AgentRole::Engineer);
    let t = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                title: "one".into(),
                assignee_agent_id: Some(a.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    s.transition_task(&board(), &t.id, TaskStatus::InProgress, None)
        .unwrap();
    s.transition_task(&board(), &t.id, TaskStatus::Done, None)
        .unwrap();

    let records = s.agent_records(&o).unwrap();
    let ada = records.iter().find(|r| r.agent_id == a).unwrap();
    assert_eq!(ada.done, 1);
    assert_eq!(ada.done_all_time, 1);
    assert!(ada.line().contains("done 1"));
    let bea = records.iter().find(|r| r.agent_id == idle).unwrap();
    assert_eq!(bea.done, 0);
    assert!(!bea.proven());
}

#[test]
fn automation_is_off_until_the_board_turns_it_on() {
    let s = OrgStore::open_in_memory().unwrap();
    let o = org(&s);
    let a = agent(&s, &o, "Ada", AgentRole::Ceo);

    assert!(!s.automation_settings(&o).unwrap().auto_accept);

    let saved = s
        .set_automation_settings(
            &board(),
            &o,
            &org_core::automation::AutomationSettings { auto_accept: true },
        )
        .unwrap();
    assert!(saved.auto_accept);
    assert!(s.automation_settings(&o).unwrap().auto_accept);

    // Agents can't change company policy.
    assert!(matches!(
        s.set_automation_settings(
            &Actor::Agent(a),
            &o,
            &org_core::automation::AutomationSettings { auto_accept: false },
        ),
        Err(OrgError::Forbidden { .. })
    ));
}
