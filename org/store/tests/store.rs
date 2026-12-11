//! End-to-end tests for org-store against a real SQLite database. Each
//! test pins one org contract (plan/v2 08-org-port.md §8.7).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use chrono::{TimeZone, Utc};
use org_core::approval_rules::Decision;
use org_core::budget::Admission;
use org_core::{
    Actor, AgentRole, AgentStatus, ApprovalStatus, ApprovalType, BudgetScope, BudgetThreshold,
    GoalLevel, Money, OrgError, ReviewPolicy, RunSource, RunStatus, TaskStatus,
};
use org_store::agents::{AgentPatch, NewAgent};
use org_store::budgets::{BudgetInput, NewCost};
use org_store::ledger::LedgerQuery;
use org_store::orgs::NewOrg;
use org_store::runs::NewRun;
use org_store::tasks::{NewTask, TaskPatch, TaskQuery};
use org_store::work::{GoalPatch, NewGoal, NewProject};
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("user-1".into())
}

/// Store with a clock tests can move: starts 2026-10-15 12:00 UTC.
fn store_with_clock() -> (OrgStore, Arc<AtomicI64>) {
    let secs = Arc::new(AtomicI64::new(
        Utc.with_ymd_and_hms(2026, 10, 15, 12, 0, 0)
            .unwrap()
            .timestamp(),
    ));
    let c = secs.clone();
    let store = OrgStore::open_in_memory_with_clock(Box::new(move || {
        Utc.timestamp_opt(c.load(Ordering::SeqCst), 0).unwrap()
    }))
    .unwrap();
    (store, secs)
}

fn store() -> OrgStore {
    store_with_clock().0
}

fn org(s: &OrgStore, name: &str) -> String {
    s.create_org(
        &board(),
        NewOrg {
            name: name.into(),
            ..Default::default()
        },
    )
    .unwrap()
    .id
}

fn new_agent(org_id: &str, name: &str, reports_to: Option<&str>) -> NewAgent {
    NewAgent {
        org_id: org_id.into(),
        name: name.into(),
        role: AgentRole::Engineer,
        title: None,
        icon: None,
        reports_to: reports_to.map(Into::into),
        capabilities: None,
        provider: "claude".into(),
        account_id: None,
        model: None,
        effort: None,
        instructions: "Do good work".into(),
        autonomy: None,
        built_in: false,
    }
}

/// Hire as the Board and resume, so the agent can take runs.
fn live_agent(s: &OrgStore, org_id: &str, name: &str) -> String {
    let id = s
        .hire_agent(&board(), new_agent(org_id, name, None))
        .unwrap()
        .agent
        .id;
    s.resume_agent(&board(), &id).unwrap();
    id
}

fn task(s: &OrgStore, org_id: &str, title: &str, assignee: Option<&str>) -> org_core::Task {
    s.create_task(
        &board(),
        NewTask {
            org_id: org_id.into(),
            title: title.into(),
            assignee_agent_id: assignee.map(Into::into),
            ..Default::default()
        },
    )
    .unwrap()
    .task
}

fn ledger_count(s: &OrgStore, org_id: &str) -> usize {
    s.ledger(&LedgerQuery {
        org_id: org_id.into(),
        limit: Some(1000),
        ..Default::default()
    })
    .unwrap()
    .rows
    .len()
}

// ─── Orgs ────────────────────────────────────────────────────────────────────

#[test]
fn org_prefixes_are_unique_and_only_the_board_creates_orgs() {
    let s = store();
    let a = s
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let b = s
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        (a.task_prefix.as_str(), b.task_prefix.as_str()),
        ("KITE", "KITE2")
    );
    assert!(matches!(
        s.create_org(
            &board(),
            NewOrg {
                name: "X".into(),
                task_prefix: Some("kite".into()),
                ..Default::default()
            }
        ),
        Err(OrgError::Conflict { .. })
    ));
    assert!(matches!(
        s.create_org(
            &Actor::Agent("a".into()),
            NewOrg {
                name: "Y".into(),
                ..Default::default()
            }
        ),
        Err(OrgError::Forbidden { .. })
    ));
    assert_eq!(s.schema_version().unwrap(), org_store::MIGRATIONS.len());
}

// ─── Agents ──────────────────────────────────────────────────────────────────

#[test]
fn board_hires_start_paused_and_agent_hires_need_approval() {
    let s = store();
    let o = org(&s, "Kite");
    let hired = s.hire_agent(&board(), new_agent(&o, "CEO", None)).unwrap();
    assert_eq!(hired.agent.status, AgentStatus::Paused);
    assert!(hired.approval_id.is_none());

    let ceo = hired.agent.id;
    let req = s
        .hire_agent(&Actor::Agent(ceo.clone()), new_agent(&o, "CTO", Some(&ceo)))
        .unwrap();
    assert_eq!(req.agent.status, AgentStatus::PendingApproval);
    let approval_id = req.approval_id.unwrap();
    assert_eq!(
        s.approval(&approval_id).unwrap().kind,
        ApprovalType::HireAgent
    );

    // The requesting agent can't approve its own request.
    assert!(matches!(
        s.decide_approval(
            &Actor::Agent(ceo.clone()),
            &approval_id,
            Decision::Approve,
            None
        ),
        Err(OrgError::Forbidden { .. })
    ));
    let d = s
        .decide_approval(&board(), &approval_id, Decision::Approve, Some("ok"))
        .unwrap();
    assert!(d.applied);
    assert_eq!(s.agent(&req.agent.id).unwrap().status, AgentStatus::Paused);
    // Repeating the same decision is a no-op; the opposite one is refused.
    assert!(
        !s.decide_approval(&board(), &approval_id, Decision::Approve, None)
            .unwrap()
            .applied
    );
    assert!(s
        .decide_approval(&board(), &approval_id, Decision::Reject, None)
        .is_err());

    let rejected = s
        .hire_agent(&Actor::Agent(ceo.clone()), new_agent(&o, "Spammer", None))
        .unwrap();
    s.decide_approval(
        &board(),
        rejected.approval_id.as_ref().unwrap(),
        Decision::Reject,
        None,
    )
    .unwrap();
    assert_eq!(
        s.agent(&rejected.agent.id).unwrap().status,
        AgentStatus::Terminated
    );
}

#[test]
fn first_run_remembers_the_edited_team() {
    use org_core::first_run::{FirstRunStep, StarterAgent};
    use org_store::first_run::FirstRunState;
    let s = store();
    let team = vec![StarterAgent {
        name: "Lead".into(),
        role: AgentRole::Ceo,
        title: "Chief of Staff".into(),
        instructions: "Lead".into(),
        owns: Vec::new(),
        lead: true,
        manager: None,
        start_first: true,
        monthly_budget: Money::from_dollars(25),
        provider: "codex".into(),
        model: Some("gpt-5".into()),
        account_id: None,
        environment_id: None,
    }];
    let st = FirstRunState {
        step: FirstRunStep::Staff,
        org_id: None,
        repo_path: None,
        hired: false,
        team: team.clone(),
    };
    s.save_first_run(&st).unwrap();
    assert_eq!(s.first_run().unwrap().unwrap().team, team);
}

#[test]
fn an_org_can_require_approval_for_board_hires() {
    let s = store();
    let o = s
        .create_org(
            &board(),
            NewOrg {
                name: "Kite".into(),
                require_board_approval_for_new_agents: true,
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let hired = s.hire_agent(&board(), new_agent(&o, "CEO", None)).unwrap();
    assert_eq!(hired.agent.status, AgentStatus::PendingApproval);
    let id = hired.approval_id.expect("the org asked for approval");
    s.decide_approval(&board(), &id, Decision::Approve, None)
        .unwrap();
    assert_eq!(
        s.agent(&hired.agent.id).unwrap().status,
        AgentStatus::Paused
    );
}

#[test]
fn config_changes_write_revisions_and_can_be_restored() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "CTO");
    s.update_agent(
        &board(),
        &a,
        AgentPatch {
            model: Some(Some("opus".into())),
            instructions: Some("v2".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let revs = s.agent_revisions(&a).unwrap();
    assert_eq!(revs.len(), 1);
    let mut keys = revs[0].changed_keys.clone();
    keys.sort();
    assert_eq!(keys, vec!["instructions", "model"]);

    // A no-op patch writes nothing.
    s.update_agent(
        &board(),
        &a,
        AgentPatch {
            instructions: Some("v2".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.agent_revisions(&a).unwrap().len(), 1);

    let restored = s.restore_agent_revision(&board(), &revs[0].id).unwrap();
    assert_eq!(
        (restored.model, restored.instructions.as_str()),
        (None, "Do good work")
    );
    assert_eq!(s.agent_revisions(&a).unwrap()[0].source, "rollback");
}

#[test]
fn agents_edit_only_their_own_instructions() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "CTO");
    let b = live_agent(&s, &o, "CMO");
    let me = Actor::Agent(a.clone());
    assert!(s
        .update_agent(
            &me,
            &a,
            AgentPatch {
                instructions: Some("mine".into()),
                ..Default::default()
            }
        )
        .is_ok());
    assert!(matches!(
        s.update_agent(
            &me,
            &a,
            AgentPatch {
                autonomy: Some(3),
                ..Default::default()
            }
        ),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(matches!(
        s.update_agent(
            &me,
            &b,
            AgentPatch {
                instructions: Some("x".into()),
                ..Default::default()
            }
        ),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(s.resume_agent(&me, &b).is_err());
}

#[test]
fn reporting_lines_reject_cycles_and_termination_rehomes_reports() {
    let s = store();
    let o = org(&s, "Kite");
    let ceo = live_agent(&s, &o, "CEO");
    let cto = live_agent(&s, &o, "CTO");
    let eng = live_agent(&s, &o, "Eng");
    s.update_agent(
        &board(),
        &cto,
        AgentPatch {
            reports_to: Some(Some(ceo.clone())),
            ..Default::default()
        },
    )
    .unwrap();
    s.update_agent(
        &board(),
        &eng,
        AgentPatch {
            reports_to: Some(Some(cto.clone())),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(s
        .update_agent(
            &board(),
            &ceo,
            AgentPatch {
                reports_to: Some(Some(eng.clone())),
                ..Default::default()
            }
        )
        .is_err());
    assert_eq!(
        s.chain_of_command(&eng).unwrap(),
        vec![cto.clone(), ceo.clone()]
    );
    let chart = s.org_chart(&o).unwrap();
    assert_eq!(chart.len(), 1);
    assert_eq!(chart[0].headcount, 2);

    let t = task(&s, &o, "Ship it", Some(&cto));
    s.checkout_task(&cto, &t.id, &"run-x".into(), None).unwrap();
    s.terminate_agent(&board(), &cto).unwrap();
    assert_eq!(
        s.agent(&eng).unwrap().reports_to.as_deref(),
        Some(ceo.as_str())
    );
    let t = s.task(&t.id).unwrap();
    assert_eq!((t.status, t.assignee_agent_id), (TaskStatus::Todo, None));
    // Terminated is final.
    assert!(s.resume_agent(&board(), &cto).is_err());
    assert!(s
        .update_agent(
            &board(),
            &cto,
            AgentPatch {
                name: Some("Back".into()),
                ..Default::default()
            }
        )
        .is_err());
}

#[test]
fn built_in_agents_cannot_be_terminated() {
    let s = store();
    let o = org(&s, "Kite");
    let id = s
        .hire_agent(
            &board(),
            NewAgent {
                built_in: true,
                ..new_agent(&o, "Chief of Staff", None)
            },
        )
        .unwrap()
        .agent
        .id;
    assert!(s.terminate_agent(&board(), &id).is_err());
}

// ─── Tasks ───────────────────────────────────────────────────────────────────

#[test]
fn task_identifiers_titles_and_idempotency() {
    let s = store();
    let o = org(&s, "Kite");
    let t1 = task(&s, &o, "First", None);
    let t2 = task(&s, &o, "Second", None);
    assert_eq!(
        (t1.identifier.as_str(), t2.identifier.as_str()),
        ("KITE-1", "KITE-2")
    );
    assert_eq!(t1.status, TaskStatus::Backlog);
    assert_eq!(s.task_by_identifier("kite-2").unwrap().id, t2.id);

    let from_prompt = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                description: Some("Fix the signup bug\nIt 500s on emails with +".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(from_prompt.task.title, "Fix the signup bug");

    let req = NewTask {
        org_id: o.clone(),
        title: "Retry me".into(),
        idempotency_key: Some("k1".into()),
        ..Default::default()
    };
    let a = s.create_task(&board(), req.clone()).unwrap();
    let b = s.create_task(&board(), req.clone()).unwrap();
    assert!(!a.deduplicated && b.deduplicated);
    assert_eq!(a.task.id, b.task.id);
    assert!(matches!(
        s.create_task(
            &board(),
            NewTask {
                title: "Different".into(),
                ..req
            }
        ),
        Err(OrgError::Conflict { .. })
    ));
}

#[test]
fn assigning_to_a_paused_agent_warns_but_works() {
    let s = store();
    let o = org(&s, "Kite");
    let paused = s
        .hire_agent(&board(), new_agent(&o, "CTO", None))
        .unwrap()
        .agent
        .id;
    let created = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                title: "Work".into(),
                assignee_agent_id: Some(paused),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(created.task.status, TaskStatus::Todo);
    assert!(created.warning.unwrap().contains("CTO is paused"));
}

#[test]
fn status_changes_follow_the_machine_and_reject_stale_versions() {
    let s = store();
    let o = org(&s, "Kite");
    let t = task(&s, &o, "Work", None);
    assert!(s
        .transition_task(&board(), &t.id, TaskStatus::Done, None)
        .is_err());
    let t = s
        .transition_task(&board(), &t.id, TaskStatus::Todo, Some(t.status_version))
        .unwrap();
    // Someone saw version 0, but it's 1 now.
    assert!(matches!(
        s.transition_task(&board(), &t.id, TaskStatus::InProgress, Some(0)),
        Err(OrgError::Conflict { .. })
    ));
    let t = s
        .transition_task(
            &board(),
            &t.id,
            TaskStatus::InProgress,
            Some(t.status_version),
        )
        .unwrap();
    assert!(t.started_at.is_some());
    let t = s
        .transition_task(&board(), &t.id, TaskStatus::Done, None)
        .unwrap();
    assert!(t.completed_at.is_some());
    let reopened = s
        .transition_task(&board(), &t.id, TaskStatus::Todo, None)
        .unwrap();
    assert_eq!(reopened.status, TaskStatus::Todo);
    assert!(
        reopened.completed_at.is_none(),
        "reopening clears the completion time"
    );
}

#[test]
fn only_the_author_deletes_a_comment() {
    let s = store();
    let o = org(&s, "Kite");
    let t = task(&s, &o, "Work", None);
    let c = s.add_comment(&board(), &t.id, "Draft", None).unwrap();
    let other = Actor::Board("someone-else".into());
    assert!(
        matches!(
            s.delete_comment(&other, &c.id),
            Err(OrgError::Forbidden { .. })
        ),
        "not the author"
    );
    assert_eq!(s.comments(&t.id).unwrap().len(), 1);
    s.delete_comment(&board(), &c.id).unwrap();
    assert!(s.comments(&t.id).unwrap().is_empty());
    assert!(s.delete_comment(&board(), &c.id).is_err(), "already gone");
}

#[test]
fn only_the_board_reopens_done_work() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let t = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                title: "Ship".into(),
                assignee_agent_id: Some(a.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    let t = s
        .transition_task(&board(), &t.id, TaskStatus::InProgress, None)
        .unwrap();
    let t = s
        .transition_task(&board(), &t.id, TaskStatus::Done, None)
        .unwrap();
    assert!(
        matches!(
            s.transition_task(&Actor::Agent(a), &t.id, TaskStatus::Todo, None),
            Err(OrgError::Forbidden { .. })
        ),
        "an agent asks the Board instead"
    );
    assert!(s
        .transition_task(&board(), &t.id, TaskStatus::Todo, None)
        .is_ok());
}

#[test]
fn human_only_review_blocks_agent_signoff() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let t = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                title: "Risky".into(),
                assignee_agent_id: Some(a.clone()),
                review_policy: Some(ReviewPolicy::HumanOnly),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    s.checkout_task(&a, &t.id, &"r1".into(), None).unwrap();
    s.transition_task(&Actor::Agent(a.clone()), &t.id, TaskStatus::InReview, None)
        .unwrap();
    assert!(matches!(
        s.transition_task(&Actor::Agent(a.clone()), &t.id, TaskStatus::Done, None),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(s
        .transition_task(&board(), &t.id, TaskStatus::Done, None)
        .is_ok());
}

#[test]
fn checkout_is_atomic_and_release_follows_the_contract() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "A");
    let b = live_agent(&s, &o, "B");
    let t = task(&s, &o, "Contested", None);

    let got = s.checkout_task(&a, &t.id, &"run-a".into(), None).unwrap();
    assert_eq!(
        (got.status, got.assignee_agent_id.as_deref()),
        (TaskStatus::InProgress, Some(a.as_str()))
    );
    match s.checkout_task(&b, &t.id, &"run-b".into(), None) {
        Err(OrgError::Conflict { holder, .. }) => assert_eq!(holder.as_deref(), Some(a.as_str())),
        other => panic!("expected conflict, got {other:?}"),
    }
    // The owner can re-check out with the run that holds it, but a second run
    // of the same agent can't take over a lock another run still holds.
    let again = s.checkout_task(&a, &t.id, &"run-a".into(), None).unwrap();
    assert_eq!(again.checkout_run_id.as_deref(), Some("run-a"));
    assert_eq!(again.status_version, got.status_version);
    assert!(matches!(
        s.checkout_task(&a, &t.id, &"run-a2".into(), None),
        Err(OrgError::Conflict { .. })
    ));

    // Reassigning checked-out work needs a release first.
    assert!(s
        .update_task(
            &board(),
            &t.id,
            TaskPatch {
                assignee_agent_id: Some(Some(b.clone())),
                ..Default::default()
            }
        )
        .is_err());
    let released = s.release_task(&board(), &t.id).unwrap();
    assert_eq!(
        (
            released.status,
            released.assignee_agent_id,
            released.checkout_run_id
        ),
        (TaskStatus::Todo, None, None)
    );
    assert!(s.checkout_task(&b, &t.id, &"run-b".into(), None).is_ok());

    // Terminal tasks keep their assignee on release.
    let done = s
        .transition_task(&Actor::Agent(b.clone()), &t.id, TaskStatus::Done, None)
        .unwrap();
    let r = s.release_task(&board(), &done.id).unwrap();
    assert_eq!(
        (r.status, r.assignee_agent_id.as_deref()),
        (TaskStatus::Done, Some(b.as_str()))
    );

    // Work assigned to A but not started yet can't be taken by B.
    let mine = task(&s, &o, "Assigned to A", Some(&a));
    assert_eq!(mine.status, TaskStatus::Todo);
    match s.checkout_task(&b, &mine.id, &"run-steal".into(), None) {
        Err(OrgError::Conflict { holder, .. }) => assert_eq!(holder.as_deref(), Some(a.as_str())),
        other => panic!("expected conflict, got {other:?}"),
    }
    assert_eq!(
        s.task(&mine.id).unwrap().assignee_agent_id.as_deref(),
        Some(a.as_str())
    );
    assert!(s
        .checkout_task(&a, &mine.id, &"run-a3".into(), None)
        .is_ok());

    // Agents in another org can't see the task.
    let other_org = org(&s, "Other");
    let stranger = live_agent(&s, &other_org, "X");
    let t2 = task(&s, &o, "Private", None);
    assert!(matches!(
        s.checkout_task(&stranger, &t2.id, &"r".into(), None),
        Err(OrgError::NotFound { .. })
    ));
}

#[test]
fn delegation_tracks_depth_and_inherits_context() {
    let s = store();
    let o = org(&s, "Kite");
    let ceo = live_agent(&s, &o, "CEO");
    let p = s
        .create_project(
            &board(),
            NewProject {
                org_id: o.clone(),
                name: "Launch".into(),
                description: None,
                goal_id: None,
                lead_agent_id: None,
                repo_path: None,
                instructions: None,
                target_date: None,
            },
        )
        .unwrap();
    let parent = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                title: "Launch".into(),
                project_id: Some(p.id.clone()),
                billing_code: Some("LAUNCH".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    let child = s
        .create_task(
            &Actor::Agent(ceo.clone()),
            NewTask {
                org_id: o.clone(),
                title: "Pricing page".into(),
                parent_id: Some(parent.id.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    assert_eq!(
        (
            child.request_depth,
            child.billing_code.as_deref(),
            child.project_id.as_deref()
        ),
        (1, Some("LAUNCH"), Some(p.id.as_str()))
    );
    let page = s
        .tasks(&TaskQuery {
            org_id: o.clone(),
            parent_id: Some(Some(parent.id.clone())),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.tasks.len(), 1);

    // Costs carry the inherited code and group by it; codes are trimmed, blank clears, too long is refused.
    let spend = |task: &str| NewCost {
        agent_id: ceo.clone(),
        run_id: None,
        task_id: Some(task.into()),
        provider: "claude".into(),
        model: "haiku".into(),
        priced: true,
        input_tokens: 1,
        output_tokens: 1,
        cost: Money::from_dollars(2),
        billing: None,
    };
    s.record_cost(&Actor::System, spend(&child.id)).unwrap();
    let loose = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                title: "Loose".into(),
                billing_code: Some("   ".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    assert_eq!(loose.billing_code, None);
    s.record_cost(&Actor::System, spend(&loose.id)).unwrap();
    let by_code = s.spend_by(&o, "code").unwrap();
    let keys: Vec<_> = by_code.iter().map(|r| (r.key.clone(), r.cost)).collect();
    assert!(
        keys.contains(&(Some("LAUNCH".into()), Money::from_dollars(2)))
            && keys.contains(&(None, Money::from_dollars(2))),
        "{keys:?}"
    );
    assert_eq!(
        s.spend_by(&o, "project")
            .unwrap()
            .iter()
            .find(|r| r.key.as_deref() == Some(p.id.as_str()))
            .map(|r| r.cost),
        Some(Money::from_dollars(2))
    );
    let patched = s
        .update_task(
            &board(),
            &loose.id,
            TaskPatch {
                billing_code: Some(Some("  OPS-7 ".into())),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(patched.task.billing_code.as_deref(), Some("OPS-7"));
    assert!(s
        .update_task(
            &board(),
            &loose.id,
            TaskPatch {
                billing_code: Some(Some("x".repeat(65))),
                ..Default::default()
            }
        )
        .is_err());
}

#[test]
fn blockers_reject_cycles_and_report_unblocked_work() {
    let s = store();
    let o = org(&s, "Kite");
    let a = task(&s, &o, "Design", None);
    let b = task(&s, &o, "Build", None);
    let c = task(&s, &o, "Ship", None);
    s.add_blocker(&board(), &b.id, &a.id).unwrap();
    s.add_blocker(&board(), &c.id, &b.id).unwrap();
    assert!(s.add_blocker(&board(), &a.id, &c.id).is_err());
    assert!(s.add_blocker(&board(), &a.id, &a.id).is_err());
    assert_eq!(s.open_blockers(&c.id).unwrap().len(), 1);

    for st in [TaskStatus::Todo, TaskStatus::InProgress, TaskStatus::Done] {
        s.transition_task(&board(), &a.id, st, None).unwrap();
    }
    let ready: Vec<_> = s
        .unblocked_by(&a.id)
        .unwrap()
        .into_iter()
        .map(|t| t.identifier)
        .collect();
    assert_eq!(ready, vec![b.identifier.clone()]);
    assert!(
        s.unblocked_by(&b.id).unwrap().is_empty(),
        "c is still blocked by unfinished b"
    );
}

#[test]
fn task_list_filters_search_and_pages() {
    let s = store();
    let o = org(&s, "Kite");
    for i in 0..5 {
        task(&s, &o, &format!("Task {i}"), None);
    }
    task(&s, &o, "Fix 100% CPU", None);
    let page = s
        .tasks(&TaskQuery {
            org_id: o.clone(),
            limit: Some(4),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.tasks.len(), 4);
    let rest = s
        .tasks(&TaskQuery {
            org_id: o.clone(),
            limit: Some(4),
            after: page.next.clone(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(rest.tasks.len(), 2);
    assert!(rest.next.is_none());
    let hits = s
        .tasks(&TaskQuery {
            org_id: o.clone(),
            search: Some("100%".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.tasks.len(), 1);
    let none = s
        .tasks(&TaskQuery {
            org_id: o.clone(),
            search: Some("1_0".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(
        none.tasks.is_empty(),
        "LIKE wildcards in search are literal"
    );
}

// ─── Goals and projects ──────────────────────────────────────────────────────

#[test]
fn goals_form_a_tree_within_one_org() {
    let s = store();
    let o = org(&s, "Kite");
    let other = org(&s, "Other");
    let mk = |org_id: &str, title: &str, parent: Option<&str>| {
        s.create_goal(
            &board(),
            NewGoal {
                org_id: org_id.into(),
                title: title.into(),
                description: None,
                level: GoalLevel::Company,
                parent_id: parent.map(Into::into),
                owner_agent_id: None,
                due_date: None,
            },
        )
    };
    let top = mk(&o, "Win", None).unwrap();
    let mid = mk(&o, "Launch", Some(&top.id)).unwrap();
    let leaf = mk(&o, "Pricing", Some(&mid.id)).unwrap();
    assert!(mk(&other, "Steal", Some(&top.id)).is_err());
    assert!(s
        .update_goal(
            &board(),
            &top.id,
            GoalPatch {
                parent_id: Some(Some(leaf.id.clone())),
                ..Default::default()
            }
        )
        .is_err());
    let names: Vec<_> = s
        .goal_ancestry(&leaf.id)
        .unwrap()
        .into_iter()
        .map(|g| g.title)
        .collect();
    assert_eq!(names, vec!["Win", "Launch", "Pricing"]);
    let other_goal = mk(&other, "Theirs", None).unwrap();
    assert!(s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                title: "x".into(),
                goal_id: Some(other_goal.id),
                ..Default::default()
            }
        )
        .is_err());
}

// ─── Runs, costs, budgets ────────────────────────────────────────────────────

#[test]
fn runs_move_their_agent_and_failures_surface_as_error() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let q = s
        .queue_run(
            &board(),
            NewRun {
                agent_id: a.clone(),
                task_id: None,
                source: RunSource::Manual,
                estimate: Money::ZERO,
            },
        )
        .unwrap();
    let run = q.run.unwrap();
    s.start_run(&run.id, Some("chat-1")).unwrap();
    assert_eq!(s.agent(&a).unwrap().status, AgentStatus::Running);
    s.finish_run(&run.id, RunStatus::Failed, Some("CLI crashed"))
        .unwrap();
    let agent = s.agent(&a).unwrap();
    assert_eq!(
        (agent.status, agent.error_reason.as_deref()),
        (AgentStatus::Error, Some("CLI crashed"))
    );
    assert!(
        s.finish_run(&run.id, RunStatus::Failed, None).is_ok(),
        "same finish twice is a no-op"
    );
    assert!(s.finish_run(&run.id, RunStatus::Succeeded, None).is_err());
    // Errored agents don't take new runs until the Board looks.
    assert!(s
        .queue_run(
            &board(),
            NewRun {
                agent_id: a.clone(),
                task_id: None,
                source: RunSource::Manual,
                estimate: Money::ZERO
            }
        )
        .is_err());
}

#[test]
fn home_safety_counts_what_the_leash_caught_this_month() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let fresh = s.dashboard(&o).unwrap().safety;
    assert_eq!(fresh.summary, "Nothing needed stopping this month.");
    s.set_budget(
        &board(),
        &o,
        BudgetScope::Org,
        &o,
        BudgetInput { amount: Money::from_dollars(1), warn_percent: None, hard_stop: Some(true) },
    )
    .unwrap();
    let run = |estimate| {
        s.queue_run(
            &board(),
            NewRun { agent_id: a.clone(), task_id: None, source: RunSource::Manual, estimate },
        )
        .unwrap()
        .run
    };
    // The same refused start, tried again after its backoff, counts once.
    assert!(run(Money::from_dollars(2)).is_none());
    assert!(run(Money::from_cents(150)).is_none());
    let capped = run(Money::ZERO).unwrap();
    s.start_run(&capped.id, None).unwrap();
    s.finish_run(&capped.id, RunStatus::TimedOut, Some("time limit")).unwrap();
    let safety = s.dashboard(&o).unwrap().safety;
    assert!(safety.has_budget && safety.hard_stop);
    assert_eq!((safety.runs_refused, safety.stopped, safety.runs_capped), (1, Money::from_dollars(2), 1));
    assert_eq!(
        safety.summary,
        "Kite stopped about $2.00 of runs this month: it kept 1 run from starting and stopped 1 run at the time limit."
    );
}

#[test]
fn pausing_a_running_agent_asks_the_engine_to_stop_it() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let run = s
        .queue_run(
            &board(),
            NewRun {
                agent_id: a.clone(),
                task_id: None,
                source: RunSource::Manual,
                estimate: Money::ZERO,
            },
        )
        .unwrap()
        .run
        .unwrap();
    s.start_run(&run.id, None).unwrap();
    let (agent, effect) = s.pause_agent(&board(), &a, None).unwrap();
    assert_eq!(
        effect,
        org_core::agent_rules::PauseEffect::CancelRunThenPause
    );
    assert_eq!(agent.status, AgentStatus::Paused);
    s.finish_run(&run.id, RunStatus::Cancelled, None).unwrap();
    assert_eq!(
        s.agent(&a).unwrap().status,
        AgentStatus::Paused,
        "a paused agent stays paused when its run ends"
    );
}

#[test]
fn budgets_warn_then_hard_stop_pause_and_resume_after_override() {
    let (s, clock) = store_with_clock();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    s.set_budget(
        &board(),
        &o,
        BudgetScope::Agent,
        &a,
        BudgetInput {
            amount: Money::from_dollars(10),
            warn_percent: None,
            hard_stop: None,
        },
    )
    .unwrap();
    assert!(s
        .set_budget(
            &Actor::Agent(a.clone()),
            &o,
            BudgetScope::Agent,
            &a,
            BudgetInput {
                amount: Money::from_dollars(99),
                warn_percent: None,
                hard_stop: None
            }
        )
        .is_err());

    let run = s
        .queue_run(
            &board(),
            NewRun {
                agent_id: a.clone(),
                task_id: None,
                source: RunSource::Manual,
                estimate: Money::from_dollars(1),
            },
        )
        .unwrap();
    assert_eq!(run.admission, Admission::Allowed);
    let run = run.run.unwrap();
    s.start_run(&run.id, None).unwrap();
    let cost = |dollars: i64| NewCost {
        agent_id: a.clone(),
        run_id: Some(run.id.clone()),
        task_id: None,
        provider: "claude".into(),
        model: "opus".into(),
        priced: true,
        input_tokens: 1000,
        output_tokens: 500,
        cost: Money::from_dollars(dollars),
        billing: None,
    };

    let out = s.record_cost(&Actor::System, cost(8)).unwrap();
    assert_eq!(
        out.incidents
            .iter()
            .map(|i| i.threshold)
            .collect::<Vec<_>>(),
        vec![BudgetThreshold::Warn]
    );
    assert!(
        s.record_cost(&Actor::System, cost(1))
            .unwrap()
            .incidents
            .is_empty(),
        "warn fires once"
    );

    let out = s.record_cost(&Actor::System, cost(2)).unwrap();
    assert_eq!(out.incidents.len(), 1);
    assert_eq!(out.incidents[0].threshold, BudgetThreshold::HardStop);
    assert_eq!(out.agents_to_stop, vec![a.clone()]);
    let agent = s.agent(&a).unwrap();
    assert_eq!(
        (agent.status, agent.pause_reason.as_deref()),
        (
            AgentStatus::Paused,
            Some(org_store::budgets::BUDGET_PAUSE_REASON)
        )
    );
    assert_eq!(s.run(&run.id).unwrap().cost, Money::from_dollars(11));
    s.finish_run(&run.id, RunStatus::Cancelled, None).unwrap();

    let line = &s.budget_overview(&o).unwrap()[0];
    assert_eq!(line.spent, Money::from_dollars(11));
    let override_approval = s
        .approvals(&o, true)
        .unwrap()
        .into_iter()
        .find(|a| a.kind == ApprovalType::BudgetOverrideRequired)
        .unwrap();
    assert_eq!(override_approval.status, ApprovalStatus::Pending);

    // Board approves the override with a higher limit: incident resolved, agent back to idle.
    s.resubmit_approval(&board(), &override_approval.id, None)
        .unwrap_err(); // not in revision
    let raised = serde_json::json!({ "incidentId": out.incidents[0].id, "raiseTo": Money::from_dollars(20).micros() });
    s.request_revision(&board(), &override_approval.id, Some("add the new limit"))
        .unwrap();
    s.resubmit_approval(&Actor::System, &override_approval.id, Some(raised))
        .unwrap();
    s.decide_approval(&board(), &override_approval.id, Decision::Approve, None)
        .unwrap();
    assert_eq!(s.agent(&a).unwrap().status, AgentStatus::Idle);
    assert!(s
        .budget_incidents(&o, true)
        .unwrap()
        .iter()
        .all(|i| i.threshold != BudgetThreshold::HardStop));

    // Admission: $11 spent of $20, a $10 estimate would pass the limit.
    let blocked = s
        .queue_run(
            &board(),
            NewRun {
                agent_id: a.clone(),
                task_id: None,
                source: RunSource::Manual,
                estimate: Money::from_dollars(10),
            },
        )
        .unwrap();
    assert!(blocked.run.is_none());
    assert!(matches!(blocked.admission, Admission::Blocked { .. }));
    assert!(blocked.note.unwrap().contains("Not started"));

    // Next month the window resets.
    clock.store(
        Utc.with_ymd_and_hms(2026, 11, 2, 0, 0, 0)
            .unwrap()
            .timestamp(),
        Ordering::SeqCst,
    );
    let ok = s
        .queue_run(
            &board(),
            NewRun {
                agent_id: a.clone(),
                task_id: None,
                source: RunSource::Manual,
                estimate: Money::from_dollars(10),
            },
        )
        .unwrap();
    assert!(ok.run.is_some());
    assert_eq!(s.budget_overview(&o).unwrap()[0].spent, Money::ZERO);
}

#[test]
fn org_hard_stop_pauses_every_active_agent() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "A");
    let b = live_agent(&s, &o, "B");
    s.set_budget(
        &board(),
        &o,
        BudgetScope::Org,
        &o,
        BudgetInput {
            amount: Money::from_dollars(5),
            warn_percent: Some(100),
            hard_stop: Some(true),
        },
    )
    .unwrap();
    let out = s
        .record_cost(
            &Actor::System,
            NewCost {
                agent_id: a.clone(),
                run_id: None,
                task_id: None,
                provider: "claude".into(),
                model: "opus".into(),
                priced: true,
                input_tokens: 0,
                output_tokens: 0,
                cost: Money::from_dollars(6),
                billing: None,
            },
        )
        .unwrap();
    assert_eq!(
        out.incidents.len(),
        1,
        "warn at 100% folds into the hard stop"
    );
    assert_eq!(s.agent(&b).unwrap().status, AgentStatus::Paused);
    let d = s.dashboard(&o).unwrap();
    assert!(d.all_agents_paused);
    assert_eq!(d.open_incidents, 1);
    assert_eq!(d.pending_approvals, 1);
    assert_eq!(d.month_spend, Money::from_dollars(6));
}

// ─── Ledger ──────────────────────────────────────────────────────────────────

#[test]
fn every_mutation_writes_the_ledger_and_the_ledger_is_append_only() {
    let s = store();
    let o = org(&s, "Kite");
    let mut last = ledger_count(&s, &o);
    let mut step = |what: &str| {
        let now = ledger_count(&s, &o);
        assert!(now > last, "{what} wrote no Ledger entry");
        last = now;
    };
    let a = s
        .hire_agent(&board(), new_agent(&o, "Eng", None))
        .unwrap()
        .agent
        .id;
    step("hire");
    s.resume_agent(&board(), &a).unwrap();
    step("resume");
    s.update_agent(
        &board(),
        &a,
        AgentPatch {
            model: Some(Some("opus".into())),
            ..Default::default()
        },
    )
    .unwrap();
    step("update agent");
    let t = task(&s, &o, "Work", Some(&a));
    step("create task");
    s.add_comment(&board(), &t.id, "Go", None).unwrap();
    step("comment");
    s.checkout_task(&a, &t.id, &"r1".into(), None).unwrap();
    step("checkout");
    s.release_task(&board(), &t.id).unwrap();
    step("release");
    s.set_budget(
        &board(),
        &o,
        BudgetScope::Org,
        &o,
        BudgetInput {
            amount: Money::from_dollars(100),
            warn_percent: None,
            hard_stop: None,
        },
    )
    .unwrap();
    step("budget");
    s.pause_agent(&board(), &a, Some("lunch")).unwrap();
    step("pause");

    // The table itself refuses edits.
    let page = s
        .ledger(&LedgerQuery {
            org_id: o.clone(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.rows[0].entry.action, "agent.paused");
    assert_eq!(page.rows[0].entry.details["reason"], "lunch");
}

#[test]
fn ledger_filters_pages_and_exports() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    for i in 0..5 {
        task(&s, &o, &format!("=cmd {i}"), Some(&a));
    }
    let tasks_only = s
        .ledger(&LedgerQuery {
            org_id: o.clone(),
            action_prefix: Some("task.".into()),
            limit: Some(2),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(tasks_only.rows.len(), 2);
    let more = s
        .ledger(&LedgerQuery {
            org_id: o.clone(),
            action_prefix: Some("task.".into()),
            limit: Some(10),
            before_seq: tasks_only.next_before_seq,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(more.rows.len(), 3);
    let by_agent = s
        .ledger(&LedgerQuery {
            org_id: o.clone(),
            agent_id: Some(a.clone()),
            ..Default::default()
        })
        .unwrap();
    assert!(by_agent
        .rows
        .iter()
        .all(|r| r.entry.agent_id.as_deref() == Some(a.as_str())));
    let csv = s
        .ledger_csv(&LedgerQuery {
            org_id: o.clone(),
            action_prefix: Some("task.created".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(csv.lines().count(), 6);
    assert!(csv.lines().nth(1).unwrap().starts_with("20"));
}

#[test]
fn interrupted_runs_fail_on_reopen() {
    let dir = std::env::temp_dir().join(format!("org-store-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("org.sqlite3");
    let (o, a, run_id) = {
        let s = OrgStore::open(&path).unwrap();
        let o = org(&s, "Kite");
        let a = live_agent(&s, &o, "Eng");
        let run = s
            .queue_run(
                &board(),
                NewRun {
                    agent_id: a.clone(),
                    task_id: None,
                    source: RunSource::Manual,
                    estimate: Money::from_dollars(1),
                },
            )
            .unwrap()
            .run
            .unwrap();
        s.start_run(&run.id, None).unwrap();
        (o, a, run.id)
        // Dropped here, as if Kite quit mid-run.
    };
    let s = OrgStore::open(&path).unwrap();
    let run = s.run(&run_id).unwrap();
    assert_eq!(run.status, RunStatus::Failed);
    assert!(run.error.unwrap().contains("Kite closed"));
    assert_eq!(s.agent(&a).unwrap().status, AgentStatus::Idle);
    let page = s
        .ledger(&LedgerQuery {
            org_id: o,
            action_prefix: Some("run.interrupted".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(page.rows.len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ledger_rejects_update_and_delete_at_the_database_level() {
    let dir = std::env::temp_dir().join(format!("org-store-ledger-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("org.sqlite3");
    {
        let s = OrgStore::open(&path).unwrap();
        org(&s, "Kite");
    }
    let conn = rusqlite::Connection::open(&path).unwrap();
    let upd = conn.execute("UPDATE ledger SET action = 'forged'", []);
    let del = conn.execute("DELETE FROM ledger", []);
    assert!(upd.unwrap_err().to_string().contains("append-only"));
    assert!(del.unwrap_err().to_string().contains("append-only"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn json_null_in_a_patch_clears_the_field() {
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let t = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                title: "x".into(),
                description: Some("d".into()),
                assignee_agent_id: Some(a),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    let patch: TaskPatch =
        serde_json::from_str(r#"{"assigneeAgentId": null, "description": null}"#).unwrap();
    let t = s.update_task(&board(), &t.id, patch).unwrap().task;
    assert_eq!((t.assignee_agent_id, t.description), (None, None));
    let untouched: TaskPatch = serde_json::from_str(r#"{"title": "y"}"#).unwrap();
    assert!(
        untouched.assignee_agent_id.is_none(),
        "missing means leave alone"
    );
}

#[test]
fn setup_checklist_tracks_what_is_missing() {
    let s = store();
    let o = org(&s, "Kite");
    let id = s
        .hire_agent(
            &board(),
            NewAgent {
                instructions: String::new(),
                ..new_agent(&o, "Eng", None)
            },
        )
        .unwrap()
        .agent
        .id;
    let todo = |s: &OrgStore| {
        s.agent_setup(&id)
            .unwrap()
            .into_iter()
            .filter(|i| !i.done)
            .map(|i| i.key)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        todo(&s),
        vec!["instructions", "capabilities", "budget", "resumed"]
    );
    s.update_agent(
        &board(),
        &id,
        AgentPatch {
            instructions: Some("Ship".into()),
            capabilities: Some(Some("Rust".into())),
            ..Default::default()
        },
    )
    .unwrap();
    s.set_budget(
        &board(),
        &o,
        BudgetScope::Agent,
        &id,
        BudgetInput {
            amount: Money::from_dollars(20),
            warn_percent: None,
            hard_stop: None,
        },
    )
    .unwrap();
    s.resume_agent(&board(), &id).unwrap();
    assert!(todo(&s).is_empty());
}

#[test]
fn commentary_follows_the_contract() {
    use org_store::commentary::{CommentaryKind, CommentaryQuery};
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let other = live_agent(&s, &o, "Other");
    let run = s
        .queue_run(
            &board(),
            NewRun {
                agent_id: a.clone(),
                task_id: None,
                source: RunSource::Manual,
                estimate: Money::ZERO,
            },
        )
        .unwrap()
        .run
        .unwrap();
    let me = Actor::Agent(a.clone());

    let first = s
        .submit_commentary(
            &me,
            &run.id,
            CommentaryKind::Suggestion,
            "Wait for the write before returning success.",
            "write-1",
        )
        .unwrap();
    assert!(!first.replayed);
    let again = s
        .submit_commentary(
            &me,
            &run.id,
            CommentaryKind::Suggestion,
            "Wait for the write before returning success.",
            "write-1",
        )
        .unwrap();
    assert!(again.replayed);
    assert_eq!(again.commentary.id, first.commentary.id);
    assert!(matches!(
        s.submit_commentary(
            &me,
            &run.id,
            CommentaryKind::Suggestion,
            "different",
            "write-1"
        ),
        Err(OrgError::Conflict { .. })
    ));

    assert!(
        matches!(
            s.submit_commentary(&board(), &run.id, CommentaryKind::Complaint, "x", "k"),
            Err(OrgError::Forbidden { .. })
        ),
        "the Board can't impersonate agents"
    );
    assert!(matches!(
        s.submit_commentary(
            &Actor::Agent(other),
            &run.id,
            CommentaryKind::Complaint,
            "x",
            "k"
        ),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(s
        .submit_commentary(&me, &run.id, CommentaryKind::Complaint, "   ", "k")
        .is_err());
    assert!(s
        .submit_commentary(
            &me,
            &run.id,
            CommentaryKind::Complaint,
            "x",
            &"k".repeat(241)
        )
        .is_err());
    let big = "x".repeat(org_store::commentary::MAX_BODY_CHARS);
    assert!(
        s.submit_commentary(&me, &run.id, CommentaryKind::Complaint, &big, "big")
            .is_ok(),
        "no truncation at the limit"
    );
    assert!(s
        .submit_commentary(
            &me,
            &run.id,
            CommentaryKind::Complaint,
            &format!("{big}x"),
            "big2"
        )
        .is_err());

    let all = s
        .commentary(&CommentaryQuery {
            org_id: o.clone(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all.len(), 2);
    let complaints = s
        .commentary(&CommentaryQuery {
            org_id: o.clone(),
            kind: Some(CommentaryKind::Complaint),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(complaints.len(), 1);
    let hits = s
        .commentary(&CommentaryQuery {
            org_id: o,
            search: Some("WRITE".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits.len(), 1);
}

#[test]
fn timeline_groups_by_local_day() {
    let (s, clock) = store_with_clock();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let t = task(&s, &o, "Ship", Some(&a));
    // 2026-10-15 12:00 UTC → move to the next day and finish the task.
    clock.store(
        Utc.with_ymd_and_hms(2026, 10, 16, 20, 0, 0)
            .unwrap()
            .timestamp(),
        Ordering::SeqCst,
    );
    for st in [TaskStatus::InProgress, TaskStatus::Done] {
        s.transition_task(&board(), &t.id, st, None).unwrap();
    }
    let days = s.timeline(&o, 30, 0).unwrap();
    assert_eq!(
        days.iter().map(|d| d.date.as_str()).collect::<Vec<_>>(),
        vec!["2026-10-16", "2026-10-15"]
    );
    assert_eq!((days[0].tasks_done, days[1].tasks_created), (1, 1));
    assert!(days[0]
        .highlights
        .iter()
        .any(|h| h.entry.action == "task.status_changed"));
    // In UTC+5:30, 20:00 UTC on the 16th is already the 17th.
    assert_eq!(s.timeline(&o, 30, 330).unwrap()[0].date, "2026-10-17");
}

#[test]
fn recovery_escalates_after_five_attempts() {
    use org_core::recovery::{self, Cause};
    let (s, clock) = store_with_clock();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let t = task(&s, &o, "x", Some(&a));
    for attempt in 1..=6u32 {
        let plan = recovery::plan(Cause::Transient, attempt, false, &t.id);
        let rec = s
            .record_failure(
                &t.id,
                &a,
                &"r".into(),
                Cause::Transient,
                "crash",
                None,
                plan,
                None,
            )
            .unwrap();
        assert_eq!(rec.attempts, attempt);
        if attempt <= 5 {
            assert_eq!(rec.status, "retrying", "attempt {attempt}");
            // Not ready before its time, ready after.
            let due = rec.next_attempt_at.unwrap();
            if due > s.now() {
                assert!(s.ready_work(10).unwrap().is_empty());
            }
            clock.store(due.timestamp() + 1, Ordering::SeqCst);
            assert_eq!(
                s.ready_work(10).unwrap().len(),
                1,
                "attempt {attempt} becomes ready"
            );
        } else {
            assert_eq!(
                rec.status, "needs_board",
                "the sixth failure goes to the Board"
            );
            assert!(s.ready_work(10).unwrap().is_empty());
        }
    }
}

/// A row written before the classifier knew a cause is named on read, so the
/// Inbox shows the real problem instead of "couldn't classify".
#[test]
fn an_old_unknown_failure_is_reclassified_on_read() {
    use org_core::recovery::{self, Cause};
    let s = store();
    let o = org(&s, "Kite");
    let a = live_agent(&s, &o, "Eng");
    let t = task(&s, &o, "x", Some(&a));
    s.record_failure(
        &t.id,
        &a,
        &"r".into(),
        Cause::Unknown,
        "Insufficient account funds",
        None,
        recovery::Plan::Escalate,
        None,
    )
    .unwrap();
    let rec = s.open_recovery(&t.id).unwrap().unwrap();
    assert_eq!(rec.cause, Cause::Billing);
    assert!(
        rec.explanation.contains("out of funds"),
        "{}",
        rec.explanation
    );
}

/// The `companies/archive` shape: data stays, nothing new starts, restore picks it back up.
#[test]
fn an_archived_org_starts_nothing_until_restored() {
    let s = store();
    let o = org(&s, "Acme");
    let a = live_agent(&s, &o, "Dev");
    task(&s, &o, "Ship it", Some(&a));
    s.create_channel(
        &board(),
        org_store::channels::NewChannel {
            org_id: o.clone(),
            provider: Some(org_core::channels::Provider::Slack),
            name: "support".into(),
            target: "C1".into(),
            agent_id: a.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.ready_work(10).unwrap().len(), 1);
    assert_eq!(s.enabled_channels().unwrap().len(), 1);

    assert!(
        s.set_org_archived(&Actor::Agent(a.clone()), &o, true)
            .is_err(),
        "Board only"
    );
    let archived = s.set_org_archived(&board(), &o, true).unwrap();
    assert!(archived.archived_at.is_some());
    assert!(s.ready_work(10).unwrap().is_empty());
    assert!(s.enabled_channels().unwrap().is_empty());
    assert_eq!(
        s.tasks(&TaskQuery {
            org_id: o.clone(),
            ..Default::default()
        })
        .unwrap()
        .tasks
        .len(),
        1,
        "data is kept"
    );

    let before = ledger_count(&s, &o);
    s.set_org_archived(&board(), &o, true).unwrap();
    assert_eq!(
        ledger_count(&s, &o),
        before,
        "archiving twice records nothing"
    );
    assert!(s
        .set_org_archived(&board(), &o, false)
        .unwrap()
        .archived_at
        .is_none());
    assert_eq!(s.ready_work(10).unwrap().len(), 1);
}

/// `navigation-preferences/announcements` + `developer-labs/route-gates`: dismissals per person
/// (not per company), flags per Mac and off by default; unknown ids are refused.
#[test]
fn announcements_are_dismissed_per_person_and_flags_start_off() {
    let s = store();
    let id = org_core::announcements::announcements()[0].id.clone();
    s.dismiss_announcement("ann", &id).unwrap();
    s.dismiss_announcement("ann", &id).unwrap();
    assert_eq!(s.dismissed_announcements("ann").unwrap(), vec![id.clone()]);
    assert!(
        s.dismissed_announcements("bob").unwrap().is_empty(),
        "each person has their own"
    );
    assert!(s.dismiss_announcement("ann", "nope").is_err());

    assert!(s.flag_states().unwrap().iter().all(|f| !f.enabled));
    assert!(s.require_flag("dev.performance").is_err());
    assert!(
        s.set_flag(&Actor::Agent("a".into()), "dev.performance", true)
            .is_err(),
        "Board only"
    );
    assert!(
        s.set_flag(&board(), "dev.performance", true)
            .unwrap()
            .enabled
    );
    assert!(s.require_flag("dev.performance").is_ok());
    assert!(s.set_flag(&board(), "nope", true).is_err());
}

#[test]
fn claiming_the_board_binds_an_account_and_is_in_every_ledger() {
    use org_core::board::ClaimState;
    use org_store::members::Person;
    let s = store();
    let (a, b) = (org(&s, "Kite"), org(&s, "Side"));
    assert_eq!(
        s.board_claim(Some(("u1", "ada@x.com"))).unwrap().state,
        ClaimState::Unclaimed
    );
    let ada = Person {
        user_id: "u1".into(),
        email: "ada@x.com".into(),
    };
    assert_eq!(s.claim_board(&ada).unwrap().state, ClaimState::Yours);
    assert_eq!(
        s.claim_board(&ada).unwrap().state,
        ClaimState::Yours,
        "again is a no-op"
    );
    // Another account sees whose it is, and claims it on purpose.
    let bo = Person {
        user_id: "u2".into(),
        email: "bo@x.com".into(),
    };
    assert_eq!(
        s.board_claim(Some(("u2", "bo@x.com"))).unwrap().state,
        ClaimState::Theirs
    );
    s.claim_board(&bo).unwrap();
    assert_eq!(s.board_owner().unwrap().unwrap().email, "bo@x.com");
    for org_id in [a, b] {
        let rows = s
            .ledger(&LedgerQuery {
                org_id,
                action_prefix: Some("board.claimed".into()),
                ..Default::default()
            })
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 2, "one per claim, not per repeat");
        assert_eq!(rows[0].entry.details["previous"], "ada@x.com");
    }
}

#[test]
fn a_blocker_cannot_close_a_loop_through_a_delegation() {
    let s = store();
    let o = org(&s, "Kite");
    let lead = live_agent(&s, &o, "Lead");
    let eng = live_agent(&s, &o, "Engineer");
    // The lead parks on work it delegated to the engineer.
    let parent = task(&s, &o, "Ship the release", Some(&lead));
    let child = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                parent_id: Some(parent.id.clone()),
                title: "Fix the bug".into(),
                assignee_agent_id: Some(eng.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    s.park_on_children(&Actor::System, &parent.id).unwrap();

    // Waiting on the parent too would loop: parent → child → parent.
    let err = s.add_blocker(&board(), &child.id, &parent.id).unwrap_err();
    assert!(err.to_string().contains("would deadlock"), "{err}");
    assert_eq!(s.task(&parent.id).unwrap().status, TaskStatus::Blocked);
}

#[test]
fn a_blocker_cannot_close_a_loop_through_a_review() {
    let s = store();
    let o = org(&s, "Kite");
    let lead = live_agent(&s, &o, "Lead");
    let eng = live_agent(&s, &o, "Engineer");
    let parent = task(&s, &o, "Ship the release", Some(&lead));
    // The lead's own child is in review: its parent's run must review it.
    let review = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                parent_id: Some(parent.id.clone()),
                title: "Write the notes".into(),
                assignee_agent_id: Some(lead.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    for st in [TaskStatus::InProgress, TaskStatus::InReview] {
        s.transition_task(&board(), &review.id, st, None).unwrap();
    }
    // A report's task that the cycle would route through.
    let delegated = s
        .create_task(
            &board(),
            NewTask {
                org_id: o.clone(),
                parent_id: Some(parent.id.clone()),
                title: "Fix the bug".into(),
                assignee_agent_id: Some(eng.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    s.park_on_children(&Actor::System, &parent.id).unwrap();

    // delegated → review → parent → delegated would loop.
    let err = s
        .add_blocker(&board(), &delegated.id, &review.id)
        .unwrap_err();
    assert!(err.to_string().contains("would deadlock"), "{err}");
}
