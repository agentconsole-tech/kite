//! Sprints: the planning window, status moves, carry-over, progress and the
//! task filters. Every write is expected to leave the Ledger record behind,
//! and no mutation may touch a task's status or assignee.

use std::sync::{Arc, Mutex};

use chrono::{Duration, Local, NaiveDate, TimeZone, Utc};
use org_core::notify::{NotifyKind, NotifyTarget};
use org_core::preferences::TaskLayout;
use org_core::{Actor, Money, TaskOrigin, TaskStatus, Timestamp};
use org_store::agents::NewAgent;
use org_store::budgets::NewCost;
use org_store::orgs::NewOrg;
use org_store::sprints::{NewSprint, SprintPatch};
use org_store::task_views::TaskViewFilter;
use org_core::SprintStatus;
use org_store::tasks::{NewTask, TaskPatch};
use org_store::work::NewGoal;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("board".into())
}

struct Fx {
    s: OrgStore,
    org: String,
    agent: String,
    today: NaiveDate,
}

fn fx() -> Fx {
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
    let agent = s
        .hire_agent(
            &board(),
            NewAgent {
                org_id: org.clone(),
                name: "Ada".into(),
                role: org_core::AgentRole::Engineer,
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
    Fx {
        s,
        org,
        agent,
        today: Local::now().date_naive(),
    }
}

impl Fx {
    fn task(&self, title: &str) -> String {
        self.s
            .create_task(
                &board(),
                NewTask {
                    org_id: self.org.clone(),
                    title: title.into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .task
            .id
    }

    fn sprint(&self, name: &str) -> org_core::Sprint {
        self.s
            .create_sprint(
                &board(),
                NewSprint {
                    org_id: self.org.clone(),
                    name: name.into(),
                    goal: Some("Ship the paid plan".into()),
                    goal_id: None,
                    starts_on: self.today - Duration::days(1),
                    ends_on: self.today + Duration::days(12),
                    spend_cap: Some(Money::from_dollars(40)),
                },
            )
            .unwrap()
    }

    fn done(&self, task_id: &str) {
        self.s
            .transition_task(&board(), &task_id.into(), TaskStatus::Todo, None)
            .unwrap();
        self.s
            .transition_task(&board(), &task_id.into(), TaskStatus::InProgress, None)
            .unwrap();
        self.s
            .transition_task(&board(), &task_id.into(), TaskStatus::Done, None)
            .unwrap();
    }
}

#[test]
fn a_sprint_plans_work_without_touching_it() {
    let f = fx();
    let a = f.task("Write the pricing page");
    let b = f.task("Fix the invoice total");
    let c = f.task("Review the launch email");
    let sprint = f.sprint("Sprint 1");
    assert_eq!(f.s.sprint(&sprint.id).unwrap().status, SprintStatus::Planned);

    assert_eq!(
        f.s
            .add_tasks_to_sprint(&board(), &sprint.id, &[a.clone(), b.clone(), c.clone()])
            .unwrap(),
        3
    );
    let view = f
        .s
        .sprint_progress(&sprint.id)
        .expect("progress is derived");
    assert_eq!((view.counts.total, view.counts.backlog), (3, 3));
    assert_eq!(view.percent_done, 0);
    assert_eq!(view.burndown.len(), 14);

    // Planning never moves work.
    for id in [&a, &b, &c] {
        assert_eq!(
            f.s.task(id).unwrap().status,
            TaskStatus::Backlog,
            "adding to a sprint is a label"
        );
    }

    f.s.start_sprint(&board(), &sprint.id).unwrap();
    assert_eq!(f.s.sprint(&sprint.id).unwrap().status, SprintStatus::Active);
    f.done(&a);

    let view = f.s.sprint_progress(&sprint.id).unwrap();
    assert_eq!((view.counts.total, view.counts.done), (3, 1));
    assert_eq!(view.percent_done, 33);
    assert_eq!(view.days_left, 12);

    f.s.complete_sprint(&board(), &sprint.id, None).unwrap();
    let closed = f.s.sprint(&sprint.id).unwrap();
    assert_eq!(closed.status, SprintStatus::Completed);
    assert_eq!(closed.result_total, Some(3));
    assert_eq!(closed.result_done, Some(1));
    assert_eq!(closed.result_cancelled, Some(0));
    assert_eq!(closed.result_carried, Some(2));
    // Done work keeps its sprint; open work goes back to no sprint.
    assert_eq!(f.s.task(&a).unwrap().sprint_id, Some(sprint.id.clone()));
    assert_eq!(f.s.task(&b).unwrap().sprint_id, None);
    assert_eq!(f.s.task(&c).unwrap().sprint_id, None);
    // The closed sprint still reports the commitment it had, not just what stayed.
    let closed_view = f.s.sprint_progress(&sprint.id).unwrap();
    assert_eq!((closed_view.counts.total, closed_view.counts.done), (3, 1));
}

#[test]
fn only_one_sprint_runs_at_a_time() {
    let f = fx();
    let s1 = f.sprint("Sprint 1");
    let s2 = f.sprint("Sprint 2");
    let a = f.task("A");
    let b = f.task("B");
    f.s.add_tasks_to_sprint(&board(), &s1.id, &[a]).unwrap();
    f.s.add_tasks_to_sprint(&board(), &s2.id, &[b]).unwrap();
    f.s.start_sprint(&board(), &s1.id).unwrap();
    let err = f.s.start_sprint(&board(), &s2.id).unwrap_err();
    assert!(err.to_string().contains("already the active sprint"), "{err}");
    f.s.complete_sprint(&board(), &s1.id, None).unwrap();
    f.s.start_sprint(&board(), &s2.id).unwrap();
}

#[test]
fn closing_can_carry_unfinished_work_into_a_planned_sprint() {
    let f = fx();
    let first = f.sprint("Sprint 1");
    let next = f.sprint("Sprint 2");
    let a = f.task("A");
    let b = f.task("B");
    f.s
        .add_tasks_to_sprint(&board(), &first.id, &[a.clone(), b.clone()])
        .unwrap();
    f.s.start_sprint(&board(), &first.id).unwrap();
    f.done(&a);
    f.s
        .complete_sprint(&board(), &first.id, Some(&next.id))
        .unwrap();
    assert_eq!(f.s.task(&a).unwrap().sprint_id, Some(first.id.clone()));
    assert_eq!(f.s.task(&b).unwrap().sprint_id, Some(next.id.clone()));
    assert_eq!(f.s.sprint(&first.id).unwrap().result_carried, Some(1));
}

#[test]
fn starting_and_carrying_check_their_preconditions() {
    let f = fx();
    let empty = f.sprint("Empty");
    let err = f.s.start_sprint(&board(), &empty.id).unwrap_err();
    assert!(err.to_string().contains("at least one task"), "{err}");

    let past = f
        .s
        .create_sprint(
            &board(),
            NewSprint {
                org_id: f.org.clone(),
                name: "Old".into(),
                goal: None,
                goal_id: None,
                starts_on: f.today - Duration::days(10),
                ends_on: f.today - Duration::days(1),
                spend_cap: None,
            },
        )
        .unwrap();
    let t = f.task("Late");
    f.s.add_tasks_to_sprint(&board(), &past.id, &[t]).unwrap();
    let err = f.s.start_sprint(&board(), &past.id).unwrap_err();
    assert!(err.to_string().contains("already ended"), "{err}");

    let running = f.sprint("Running");
    let a = f.task("A");
    f.s.add_tasks_to_sprint(&board(), &running.id, &[a]).unwrap();
    f.s.start_sprint(&board(), &running.id).unwrap();
    let err = f
        .s
        .complete_sprint(&board(), &running.id, Some(&running.id))
        .unwrap_err();
    assert!(err.to_string().contains("itself"), "{err}");

    let abandoned = f.sprint("Abandoned");
    let b = f.task("B");
    f.s.add_tasks_to_sprint(&board(), &abandoned.id, &[b])
        .unwrap();
    f.s.cancel_sprint(&board(), &abandoned.id).unwrap();
    let err = f
        .s
        .complete_sprint(&board(), &running.id, Some(&abandoned.id))
        .unwrap_err();
    assert!(err.to_string().contains("hasn't started"), "{err}");
}

#[test]
fn closed_sprints_are_history() {
    let f = fx();
    let sprint = f.sprint("Sprint 1");
    let a = f.task("A");
    f.s.add_tasks_to_sprint(&board(), &sprint.id, &[a]).unwrap();
    f.s.start_sprint(&board(), &sprint.id).unwrap();
    f.s.complete_sprint(&board(), &sprint.id, None).unwrap();

    let err = f
        .s
        .update_sprint(
            &board(),
            &sprint.id,
            SprintPatch {
                name: Some("Renamed".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(err.to_string().contains("can't be changed"), "{err}");

    let err = f.s.delete_sprint(&board(), &sprint.id).unwrap_err();
    assert!(err.to_string().contains("history"), "{err}");

    let other = f.task("Other");
    let err = f
        .s
        .add_tasks_to_sprint(&board(), &sprint.id, &[other])
        .unwrap_err();
    assert!(err.to_string().contains("closed"), "{err}");
}

#[test]
fn cancelling_releases_tasks_and_can_be_deleted() {
    let f = fx();
    let sprint = f.sprint("Sprint 1");
    let a = f.task("A");
    f.s.add_tasks_to_sprint(&board(), &sprint.id, std::slice::from_ref(&a))
        .unwrap();
    f.s.cancel_sprint(&board(), &sprint.id).unwrap();
    assert_eq!(
        f.s.sprint(&sprint.id).unwrap().status,
        SprintStatus::Cancelled
    );
    assert_eq!(f.s.task(&a).unwrap().sprint_id, None);
    assert_eq!(f.s.delete_sprint(&board(), &sprint.id).unwrap(), 0);
}

#[test]
fn hidden_tasks_cannot_be_planned() {
    let f = fx();
    let sprint = f.sprint("Sprint 1");
    let hidden = f
        .s
        .create_task(
            &board(),
            NewTask {
                org_id: f.org.clone(),
                title: "Refresh the card".into(),
                origin: Some(TaskOrigin::StatusCard),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    let err = f
        .s
        .add_tasks_to_sprint(&board(), &sprint.id, &[hidden])
        .unwrap_err();
    assert!(err.to_string().contains("bookkeeping"), "{err}");
}

#[test]
fn a_task_can_only_join_an_open_sprint() {
    let f = fx();
    let sprint = f.sprint("Sprint 1");
    let a = f.task("A");
    f.s.add_tasks_to_sprint(&board(), &sprint.id, std::slice::from_ref(&a))
        .unwrap();
    f.s.remove_tasks_from_sprint(&board(), &f.org, std::slice::from_ref(&a))
        .unwrap();
    assert_eq!(f.s.task(&a).unwrap().sprint_id, None);

    // Moving a task by hand through the task patch works while the sprint is open.
    f.s
        .update_task(
            &board(),
            &a,
            TaskPatch {
                sprint_id: Some(Some(sprint.id.clone())),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(f.s.task(&a).unwrap().sprint_id, Some(sprint.id.clone()));

    f.s.start_sprint(&board(), &sprint.id).unwrap();
    // Done work stays with the sprint after it closes, so its history is real.
    f.done(&a);
    f.s.complete_sprint(&board(), &sprint.id, None).unwrap();
    let err = f
        .s
        .update_task(
            &board(),
            &a,
            TaskPatch {
                sprint_id: Some(None),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert!(err.to_string().contains("closed"), "{err}");
}

#[test]
fn progress_counts_spend_on_the_sprints_tasks() {
    let f = fx();
    let sprint = f.sprint("Sprint 1");
    let a = f.task("A");
    f.s.add_tasks_to_sprint(&board(), &sprint.id, std::slice::from_ref(&a))
        .unwrap();
    f.s.start_sprint(&board(), &sprint.id).unwrap();
    f.s
        .record_cost(
            &board(),
            NewCost {
                agent_id: f.agent.clone(),
                run_id: None,
                task_id: Some(a.clone()),
                provider: "claude".into(),
                model: "haiku".into(),
                priced: true,
                billing: None,
                input_tokens: 10,
                output_tokens: 10,
                cost: Money::from_dollars(2),
            },
        )
        .unwrap();
    let view = f.s.sprint_progress(&sprint.id).unwrap();
    assert_eq!(view.spend, Money::from_dollars(2));
    assert_eq!(view.sprint.spend_cap, Some(Money::from_dollars(40)));
}

#[test]
fn the_task_view_filters_by_sprint_and_names_it() {
    let f = fx();
    let sprint = f.sprint("Sprint 1");
    let inside = f.task("Inside");
    let outside = f.task("Outside");
    f.s
        .add_tasks_to_sprint(&board(), &sprint.id, std::slice::from_ref(&inside))
        .unwrap();

    let in_sprint = f
        .s
        .task_view(
            &board(),
            &f.org,
            &TaskViewFilter {
                sprint_id: Some(Some(sprint.id.clone())),
                ..Default::default()
            },
        )
        .unwrap();
    let rows: Vec<_> = in_sprint.groups.iter().flat_map(|g| &g.rows).collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].row.task.id, inside);
    assert_eq!(rows[0].row.sprint_name.as_deref(), Some("Sprint 1"));

    let backlog = f
        .s
        .task_view(
            &board(),
            &f.org,
            &TaskViewFilter {
                sprint_id: Some(None),
                ..Default::default()
            },
        )
        .unwrap();
    let rows: Vec<_> = backlog.groups.iter().flat_map(|g| &g.rows).collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].row.task.id, outside);

    // The sprint review board forces its layout and asks for finished work,
    // even though the saved prefs hide it by default.
    f.done(&inside);
    let board = f
        .s
        .task_view(
            &board(),
            &f.org,
            &TaskViewFilter {
                sprint_id: Some(Some(sprint.id)),
                layout: Some(TaskLayout::Board),
                include_finished: true,
                ..Default::default()
            },
        )
        .unwrap();
    let done = board.groups.iter().find(|g| g.key == "done").unwrap();
    assert_eq!(done.rows.len(), 1);
    assert_eq!(done.rows[0].row.task.id, inside);
    assert!(board.groups.iter().any(|g| g.key == "blocked"), "empty columns stay on a board");
}

#[test]
fn a_sprint_can_link_a_goal_and_gets_a_default_name() {
    let f = fx();
    let goal = f
        .s
        .create_goal(
            &board(),
            NewGoal {
                org_id: f.org.clone(),
                title: "Launch paid plans".into(),
                description: None,
                level: org_core::GoalLevel::Company,
                parent_id: None,
                owner_agent_id: Some(f.agent.clone()),
                due_date: None,
            },
        )
        .unwrap();
    let sprint = f
        .s
        .create_sprint(
            &board(),
            NewSprint {
                org_id: f.org.clone(),
                name: String::new(),
                goal: None,
                goal_id: Some(goal.id.clone()),
                starts_on: f.today,
                ends_on: f.today + Duration::days(6),
                spend_cap: None,
            },
        )
        .unwrap();
    assert_eq!(sprint.name, "Sprint 1", "a blank name is generated");
    assert_eq!(sprint.goal_id, Some(goal.id));
}

#[test]
fn an_ended_sprint_is_reported_once() {
    let clock: Arc<Mutex<Timestamp>> = Arc::new(Mutex::new(
        Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap(),
    ));
    let tick = clock.clone();
    let s = OrgStore::open_in_memory_with_clock(Box::new(move || *tick.lock().unwrap())).unwrap();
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
    let sprint = s
        .create_sprint(
            &board(),
            NewSprint {
                org_id: org.clone(),
                name: "Sprint 1".into(),
                goal: Some("Ship it".into()),
                goal_id: None,
                starts_on: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
                ends_on: NaiveDate::from_ymd_opt(2026, 12, 3).unwrap(),
                spend_cap: None,
            },
        )
        .unwrap();
    let task = s
        .create_task(
            &board(),
            NewTask {
                org_id: org,
                title: "A".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    s.add_tasks_to_sprint(&board(), &sprint.id, &[task])
        .unwrap();
    s.start_sprint(&board(), &sprint.id).unwrap();
    assert!(s.sprints_ended().unwrap().is_empty(), "still running");

    *clock.lock().unwrap() = Utc.with_ymd_and_hms(2026, 12, 10, 12, 0, 0).unwrap();
    let ended = s.sprints_ended().unwrap();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].id, sprint.id);
    assert!(s.record_sprint_ended(&sprint).unwrap(), "first report");
    assert!(!s.record_sprint_ended(&sprint).unwrap(), "second is quiet");
    assert!(s.sprints_ended().unwrap().is_empty(), "reported once");

    let (notes, _) = s.notifications_after(0).unwrap();
    let note = notes
        .iter()
        .find(|n| n.title.contains("Sprint 1 ended"))
        .expect("a sprint note");
    assert_eq!(note.kind, NotifyKind::NeedsYou);
    assert_eq!(note.target, NotifyTarget::Sprint(sprint.id));
}

#[test]
fn ledger_has_the_sprint_history() {
    let f = fx();
    let sprint = f.sprint("Sprint 1");
    let a = f.task("A");
    f.s.add_tasks_to_sprint(&board(), &sprint.id, &[a]).unwrap();
    f.s.start_sprint(&board(), &sprint.id).unwrap();
    f.s.complete_sprint(&board(), &sprint.id, None).unwrap();
    let actions: Vec<String> = f
        .s
        .ledger(&org_store::ledger::LedgerQuery {
            org_id: f.org.clone(),
            limit: Some(50),
            ..Default::default()
        })
        .unwrap()
        .rows
        .into_iter()
        .map(|e| e.entry.action)
        .filter(|a| a.starts_with("sprint."))
        .collect();
    for action in [
        "sprint.created",
        "sprint.tasks_added",
        "sprint.started",
        "sprint.completed",
    ] {
        assert!(actions.contains(&action.to_string()), "missing {action}: {actions:?}");
    }
}
