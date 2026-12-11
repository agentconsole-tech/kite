//! Routines (M2 slice 5): definition + revisions, Run now with inputs,
//! overlap policies, schedules (claimed once, catch-up, pause/re-enable),
//! history and the Ledger.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use agent_core::Recurrence;
use chrono::{TimeZone, Utc};
use org_core::routines::{
    CatchUpPolicy, ConcurrencyPolicy, RoutineRunStatus, RoutineSource, RoutineStatus, VariableType,
};
use org_core::{Actor, AgentRole, OrgError, TaskOrigin, TaskStatus};
use org_store::agents::NewAgent;
use org_store::ledger::LedgerQuery;
use org_store::orgs::NewOrg;
use org_store::routines::RoutineDef;
use org_store::OrgStore;
use serde_json::{json, Value};

fn board() -> Actor {
    Actor::Board("board".into())
}

struct Fx {
    s: OrgStore,
    clock: Arc<AtomicI64>,
    org: String,
    agent: String,
}

fn fx_with(open: impl FnOnce(org_store::Clock) -> OrgStore) -> Fx {
    let clock = Arc::new(AtomicI64::new(
        Utc.with_ymd_and_hms(2026, 10, 29, 12, 0, 0)
            .unwrap()
            .timestamp(),
    ));
    let c = clock.clone();
    let s = open(Box::new(move || {
        Utc.timestamp_opt(c.load(Ordering::SeqCst), 0).unwrap()
    }));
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
                name: "Ops".into(),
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
        .id;
    Fx {
        s,
        clock,
        org,
        agent,
    }
}

fn fx() -> Fx {
    fx_with(|clock| OrgStore::open_in_memory_with_clock(clock).unwrap())
}

impl Fx {
    fn def(&self, title: &str) -> RoutineDef {
        RoutineDef {
            title: title.into(),
            description: Some("Check {{repo}} and report by {{date}}.".into()),
            assignee_agent_id: Some(self.agent.clone()),
            project_id: None,
            goal_id: None,
            priority: org_core::TaskPriority::High,
            concurrency_policy: ConcurrencyPolicy::CoalesceIfActive,
            catch_up_policy: CatchUpPolicy::SkipMissed,
            variables: vec![],
            folder: Some("Ops".into()),
        }
    }
    fn advance_hours(&self, h: i64) {
        self.clock.fetch_add(h * 3600, Ordering::SeqCst);
    }
    fn inputs(&self, repo: &str) -> BTreeMap<String, Value> {
        BTreeMap::from([("repo".to_string(), json!(repo))])
    }
}

#[test]
fn definitions_sync_variables_and_keep_revisions() {
    let f = fx();
    let r =
        f.s.create_routine(&board(), &f.org, f.def("Weekly audit of {{repo}}"))
            .unwrap();
    assert_eq!(r.revision, 1);
    assert_eq!(
        r.def
            .variables
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        ["repo"],
        "{{date}} is built in"
    );
    assert_eq!(r.status, RoutineStatus::Active);

    let mut d = r.def.clone();
    d.variables[0].kind = VariableType::Select;
    d.variables[0].options = vec!["kite".into(), "landing".into()];
    let r2 =
        f.s.update_routine(&board(), &r.id, d.clone(), Some(1))
            .unwrap();
    assert_eq!(r2.revision, 2);
    assert!(
        matches!(
            f.s.update_routine(&board(), &r.id, d.clone(), Some(1)),
            Err(OrgError::Conflict { .. })
        ),
        "stale editor"
    );
    assert_eq!(
        f.s.update_routine(&board(), &r.id, r2.def.clone(), Some(2))
            .unwrap()
            .revision,
        2,
        "no-op save adds no revision"
    );

    let restored = f.s.restore_routine_revision(&board(), &r.id, 1).unwrap();
    assert_eq!(restored.revision, 3);
    assert_eq!(restored.def.variables[0].kind, VariableType::Text);
    let revs = f.s.routine_revisions(&r.id).unwrap();
    assert_eq!(
        revs.iter()
            .map(|v| (v.revision, v.restored_from))
            .collect::<Vec<_>>(),
        [(3, Some(1)), (2, None), (1, None)]
    );

    // Rules: title, same-org agent, Board only, valid variables.
    assert!(f
        .s
        .create_routine(
            &board(),
            &f.org,
            RoutineDef {
                title: "  ".into(),
                ..f.def("x")
            }
        )
        .is_err());
    let other =
        f.s.create_org(
            &board(),
            NewOrg {
                name: "Other".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    assert!(
        f.s.create_routine(&board(), &other, f.def("x")).is_err(),
        "agent from another org"
    );
    assert!(matches!(
        f.s.create_routine(&Actor::Agent(f.agent.clone()), &f.org, f.def("x")),
        Err(OrgError::Forbidden { .. })
    ));
    let mut bad = f.def("{{level}}");
    bad.variables = vec![org_core::routines::Variable {
        name: "level".into(),
        label: None,
        kind: VariableType::Select,
        default_value: None,
        required: true,
        options: vec![],
    }];
    assert!(
        f.s.create_routine(&board(), &f.org, bad).is_err(),
        "select needs options"
    );
}

#[test]
fn run_now_checks_inputs_then_creates_the_task() {
    let f = fx();
    let r =
        f.s.create_routine(&board(), &f.org, f.def("Audit {{repo}}"))
            .unwrap();
    assert!(f
        .s
        .fire_routine(&board(), &r.id, &BTreeMap::new())
        .unwrap_err()
        .to_string()
        .contains("repo is required"));
    assert!(
        f.s.routine_runs(&r.id, 10).unwrap().is_empty(),
        "nothing saved"
    );

    let run =
        f.s.fire_routine(&board(), &r.id, &f.inputs("kite"))
            .unwrap();
    assert_eq!(
        (run.status, run.source),
        (RoutineRunStatus::TaskCreated, RoutineSource::Manual)
    );
    let task = f.s.task(run.task_id.as_deref().unwrap()).unwrap();
    assert_eq!(task.title, "Audit kite");
    assert_eq!(
        task.description.as_deref(),
        Some("Check kite and report by 2026-10-29.")
    );
    assert_eq!(
        (task.origin, task.status, task.assignee_agent_id.as_deref()),
        (
            TaskOrigin::Routine,
            TaskStatus::Todo,
            Some(f.agent.as_str())
        )
    );
    assert_eq!(
        run.task_identifier.as_deref(),
        Some(task.identifier.as_str())
    );
    assert_eq!(run.inputs["repo"], "kite");

    // History shows the task's outcome as it moves.
    f.s.transition_task(&board(), &task.id, TaskStatus::Cancelled, None)
        .unwrap();
    let hist = f.s.routine_runs(&r.id, 10).unwrap();
    assert_eq!(hist[0].task_status, Some(TaskStatus::Cancelled));
    assert_eq!(f.s.routine(&r.id).unwrap().last_run.unwrap().id, run.id);

    // Paused routines still run now; archived ones don't, and leave the list.
    f.s.set_routine_status(&board(), &r.id, RoutineStatus::Paused)
        .unwrap();
    f.s.fire_routine(&board(), &r.id, &f.inputs("kite"))
        .unwrap();
    f.s.set_routine_status(&board(), &r.id, RoutineStatus::Archived)
        .unwrap();
    assert!(f
        .s
        .fire_routine(&board(), &r.id, &f.inputs("kite"))
        .is_err());
    assert!(f.s.routines(&f.org, false).unwrap().is_empty());
    assert_eq!(f.s.routines(&f.org, true).unwrap().len(), 1);
}

#[test]
fn overlap_policies_while_the_previous_task_is_open() {
    let f = fx();
    let coalesce =
        f.s.create_routine(&board(), &f.org, f.def("A {{repo}}"))
            .unwrap();
    let first =
        f.s.fire_routine(&board(), &coalesce.id, &f.inputs("x"))
            .unwrap();
    let second =
        f.s.fire_routine(&board(), &coalesce.id, &f.inputs("x"))
            .unwrap();
    assert_eq!(second.status, RoutineRunStatus::Coalesced);
    assert_eq!(second.task_id, first.task_id);
    // Once the task closes, the next firing creates a new one.
    f.s.transition_task(
        &board(),
        first.task_id.as_ref().unwrap(),
        TaskStatus::Cancelled,
        None,
    )
    .unwrap();
    assert_eq!(
        f.s.fire_routine(&board(), &coalesce.id, &f.inputs("x"))
            .unwrap()
            .status,
        RoutineRunStatus::TaskCreated
    );

    let skip =
        f.s.create_routine(
            &board(),
            &f.org,
            RoutineDef {
                concurrency_policy: ConcurrencyPolicy::SkipIfActive,
                ..f.def("B {{repo}}")
            },
        )
        .unwrap();
    f.s.fire_routine(&board(), &skip.id, &f.inputs("x"))
        .unwrap();
    assert_eq!(
        f.s.fire_routine(&board(), &skip.id, &f.inputs("x"))
            .unwrap()
            .status,
        RoutineRunStatus::Skipped
    );

    let always =
        f.s.create_routine(
            &board(),
            &f.org,
            RoutineDef {
                concurrency_policy: ConcurrencyPolicy::AlwaysEnqueue,
                ..f.def("C {{repo}}")
            },
        )
        .unwrap();
    let a =
        f.s.fire_routine(&board(), &always.id, &f.inputs("x"))
            .unwrap();
    let b =
        f.s.fire_routine(&board(), &always.id, &f.inputs("x"))
            .unwrap();
    assert_ne!(a.task_id, b.task_id);
}

fn scheduled(
    f: &Fx,
    policy: CatchUpPolicy,
    concurrency: ConcurrencyPolicy,
) -> org_store::routines::Routine {
    let mut d = f.def("Hourly check");
    d.description = Some("Look at the queue.".into());
    d.catch_up_policy = policy;
    d.concurrency_policy = concurrency;
    let r = f.s.create_routine(&board(), &f.org, d).unwrap();
    f.s.add_routine_trigger(
        &board(),
        &r.id,
        Recurrence::EveryHours { hours: 1 },
        Some("hourly"),
    )
    .unwrap()
}

#[test]
fn schedules_fire_once_per_due_time_and_move_on() {
    let f = fx();
    let r = scheduled(
        &f,
        CatchUpPolicy::SkipMissed,
        ConcurrencyPolicy::AlwaysEnqueue,
    );
    let t = &r.triggers[0];
    assert_eq!(t.description, "Every hour");
    assert_eq!(r.next_run_at, t.next_run_at);
    assert!(f.s.fire_due_routines().unwrap().is_empty(), "not due yet");

    f.advance_hours(1);
    let fired = f.s.fire_due_routines().unwrap();
    assert_eq!(fired.len(), 1);
    assert_eq!(
        (fired[0].source, fired[0].status),
        (RoutineSource::Schedule, RoutineRunStatus::TaskCreated)
    );
    assert!(
        f.s.fire_due_routines().unwrap().is_empty(),
        "claimed: a second tick doesn't fire it again"
    );

    // Kite was closed for 5 hours: skip_missed fires once.
    f.advance_hours(5);
    assert_eq!(f.s.fire_due_routines().unwrap().len(), 1);
    let after = f.s.routine(&r.id).unwrap();
    assert!(
        after.next_run_at.unwrap()
            > Utc
                .timestamp_opt(f.clock.load(Ordering::SeqCst), 0)
                .unwrap()
    );
    assert_eq!(
        after.triggers[0].last_result,
        Some(RoutineRunStatus::TaskCreated)
    );
}

#[test]
fn catch_up_replays_missed_occurrences_up_to_the_cap() {
    let f = fx();
    scheduled(
        &f,
        CatchUpPolicy::EnqueueMissedWithCap,
        ConcurrencyPolicy::AlwaysEnqueue,
    );
    f.advance_hours(5);
    assert_eq!(f.s.fire_due_routines().unwrap().len(), 5);
    f.advance_hours(100);
    assert_eq!(f.s.fire_due_routines().unwrap().len(), 25, "capped");
    assert!(
        f.s.fire_due_routines().unwrap().is_empty(),
        "the rest are skipped, not replayed"
    );
}

#[test]
fn paused_and_disabled_schedules_dont_fire_or_catch_up() {
    let f = fx();
    let r = scheduled(
        &f,
        CatchUpPolicy::EnqueueMissedWithCap,
        ConcurrencyPolicy::AlwaysEnqueue,
    );
    f.s.set_routine_status(&board(), &r.id, RoutineStatus::Paused)
        .unwrap();
    assert_eq!(
        f.s.routine(&r.id).unwrap().next_run_at,
        None,
        "paused shows no next run"
    );
    f.advance_hours(3);
    assert!(f.s.fire_due_routines().unwrap().is_empty());
    // Reactivating starts from now: nothing fires for the paused hours.
    f.s.set_routine_status(&board(), &r.id, RoutineStatus::Active)
        .unwrap();
    assert!(f.s.fire_due_routines().unwrap().is_empty());

    let trigger = r.triggers[0].id.clone();
    let off =
        f.s.update_routine_trigger(&board(), &trigger, Some(false), None)
            .unwrap();
    assert_eq!(off.triggers[0].next_run_at, None);
    f.advance_hours(2);
    assert!(f.s.fire_due_routines().unwrap().is_empty());
    f.s.update_routine_trigger(&board(), &trigger, Some(true), None)
        .unwrap();
    assert!(
        f.s.fire_due_routines().unwrap().is_empty(),
        "re-enabled from now"
    );
    f.advance_hours(1);
    assert_eq!(f.s.fire_due_routines().unwrap().len(), 1);

    // A past one-off can't be added; deleting a trigger keeps history.
    let past = Utc
        .timestamp_opt(f.clock.load(Ordering::SeqCst) - 60, 0)
        .unwrap();
    assert!(f
        .s
        .add_routine_trigger(&board(), &r.id, Recurrence::Once { at: past }, None)
        .is_err());
    assert!(f
        .s
        .add_routine_trigger(&board(), &r.id, Recurrence::EveryHours { hours: 0 }, None)
        .is_err());
    f.s.delete_routine_trigger(&board(), &trigger).unwrap();
    assert!(f.s.routine(&r.id).unwrap().triggers.is_empty());
    assert!(!f.s.routine_runs(&r.id, 50).unwrap().is_empty());
}

#[test]
fn scheduled_firings_record_failures_and_paused_companies() {
    let dir = std::env::temp_dir().join(format!("org-routines-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("org.sqlite3");
    let f = fx_with(|clock| {
        // File database so a second connection can pause the org (no API for that yet).
        let s = OrgStore::open(&path).unwrap();
        drop(clock);
        s
    });
    // A required variable with no default can't be filled by a schedule.
    let mut d = f.def("Audit {{repo}}");
    d.catch_up_policy = CatchUpPolicy::SkipMissed;
    let r = f.s.create_routine(&board(), &f.org, d).unwrap();
    let past_due = || {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE routine_triggers SET next_run_at = '2000-01-01T00:00:00.000000Z'",
            [],
        )
        .unwrap();
    };
    f.s.add_routine_trigger(&board(), &r.id, Recurrence::EveryHours { hours: 1 }, None)
        .unwrap();
    past_due();
    let failed = f.s.fire_due_routines().unwrap();
    assert_eq!(failed[0].status, RoutineRunStatus::Failed);
    assert!(failed[0]
        .reason
        .as_deref()
        .unwrap()
        .contains("repo is required"));

    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE orgs SET paused_at = '2026-10-29T12:00:00.000000Z'",
            [],
        )
        .unwrap();
    past_due();
    let skipped = f.s.fire_due_routines().unwrap();
    assert_eq!(
        (
            skipped.len(),
            skipped[0].status,
            skipped[0].reason.as_deref()
        ),
        (1, RoutineRunStatus::Skipped, Some("The company is paused"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn routine_activity_is_in_the_ledger() {
    let f = fx();
    let r = scheduled(
        &f,
        CatchUpPolicy::SkipMissed,
        ConcurrencyPolicy::AlwaysEnqueue,
    );
    f.s.fire_routine(&board(), &r.id, &BTreeMap::new()).unwrap();
    f.advance_hours(1);
    f.s.fire_due_routines().unwrap();
    f.s.set_routine_status(&board(), &r.id, RoutineStatus::Paused)
        .unwrap();
    let rows =
        f.s.ledger(&LedgerQuery {
            org_id: f.org.clone(),
            action_prefix: Some("routine.".into()),
            limit: Some(100),
            ..Default::default()
        })
        .unwrap()
        .rows;
    let actions: Vec<&str> = rows.iter().map(|r| r.entry.action.as_str()).collect();
    assert_eq!(
        actions,
        [
            "routine.paused",
            "routine.fired",
            "routine.fired",
            "routine.trigger_added",
            "routine.created"
        ]
    );
    assert_eq!(rows[1].entry.actor, Actor::System, "schedules fire as Kite");
}
