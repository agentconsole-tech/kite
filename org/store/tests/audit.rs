//! Regression tests for the 2026-11-13 orchestration audit (`audit/kite-org-audit.md`).
//! Each started as a reproduction of the unsafe behaviour and now asserts the fix:
//! one live run per task (P1-1/P1-2), sign-off on every way into Done (P1-4),
//! crash re-runs counted as recovery attempts (P1-5), and team finishes in one
//! transaction (P2-3).

use org_core::{Actor, AgentRole, Money, OrgError, ReviewPolicy, RunSource, RunStatus, TaskStatus};
use org_store::agents::NewAgent;
use org_store::orgs::NewOrg;
use org_store::runs::NewRun;
use org_store::tasks::{NewTask, TaskPatch};
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("user-1".into())
}

fn setup(s: &OrgStore) -> (String, String, String) {
    let org = s.create_org(&board(), NewOrg { name: "Acme".into(), ..Default::default() }).unwrap().id;
    let a = s
        .hire_agent(
            &board(),
            NewAgent {
                org_id: org.clone(),
                name: "Eng".into(),
                role: AgentRole::Engineer,
                title: None,
                icon: None,
                reports_to: None,
                capabilities: None,
                provider: "claude".into(),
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
    s.resume_agent(&board(), &a).unwrap();
    let t = s
        .create_task(&board(), NewTask { org_id: org.clone(), title: "T".into(), assignee_agent_id: Some(a.clone()), ..Default::default() })
        .unwrap()
        .task
        .id;
    (org, a, t)
}

fn queue(s: &OrgStore, a: &str, t: &str) -> org_core::Result<String> {
    Ok(s.queue_run(&Actor::System, NewRun { agent_id: a.into(), task_id: Some(t.into()), source: RunSource::Scheduler, estimate: Money::ZERO })?
        .run
        .unwrap()
        .id)
}

/// P1-2: a second run of the same agent can't be queued on, or take over, a task a live run holds.
#[test]
fn a_live_run_keeps_its_task() {
    let s = OrgStore::open_in_memory().unwrap();
    let (_o, a, t) = setup(&s);
    let r1 = queue(&s, &a, &t).unwrap();
    s.checkout_task(&a, &t, &r1, None).unwrap();
    s.start_run(&r1, Some("chat-1")).unwrap();
    assert!(matches!(queue(&s, &a, &t), Err(OrgError::Conflict { .. })), "second live run refused");
    assert!(matches!(s.checkout_task(&a, &t, &"run-x".into(), None), Err(OrgError::Conflict { .. })));
    assert_eq!(s.task(&t).unwrap().execution_run_id.as_deref(), Some(r1.as_str()));
    // While it runs, the Board can't release it out from under the run either (P2-4).
    assert!(matches!(s.release_task(&board(), &t), Err(OrgError::Conflict { .. })));
    // Once it ends, the next run may start.
    s.finish_run(&r1, RunStatus::Succeeded, None).unwrap();
    assert!(queue(&s, &a, &t).is_ok());
}

/// P1-4: the review policy applies however the task reaches Done.
#[test]
fn review_policy_holds_on_every_way_to_done() {
    let s = OrgStore::open_in_memory().unwrap();
    let (_o, a, t) = setup(&s);
    s.update_task(&board(), &t, TaskPatch { review_policy: Some(Some(ReviewPolicy::NotCreator)), ..Default::default() }).unwrap();
    let r1 = queue(&s, &a, &t).unwrap();
    s.checkout_task(&a, &t, &r1, None).unwrap();
    s.transition_task(&Actor::Agent(a.clone()), &t, TaskStatus::InReview, None).unwrap();
    assert!(s.transition_task(&board(), &t, TaskStatus::Done, None).is_err());
    s.transition_task(&board(), &t, TaskStatus::InProgress, None).unwrap();
    assert!(s.transition_task(&board(), &t, TaskStatus::Done, None).is_err(), "creator can't sign off via in_progress");
    assert_eq!(s.task(&t).unwrap().status, TaskStatus::InProgress);
}

/// P1-5: a run interrupted by a crash is a counted, backed-off attempt; repeated
/// crashes end with the Board instead of looping.
#[test]
fn crash_reruns_are_bounded() {
    let dir = std::env::temp_dir().join(format!("kite-audit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("org.sqlite3");
    let (a, t) = {
        let s = OrgStore::open(&path).unwrap();
        let (_o, a, t) = setup(&s);
        (a, t)
    };
    let mut last = 0;
    for crash in 1..=12 {
        let s = OrgStore::open(&path).unwrap();
        let Some(rec) = s.open_recovery(&t).unwrap() else {
            assert_eq!(crash, 1, "a recovery row from the second open on");
            let r = queue(&s, &a, &t).unwrap();
            s.checkout_task(&a, &t, &r, None).unwrap();
            s.start_run(&r, Some(&format!("chat-{crash}"))).unwrap();
            continue;
        };
        assert!(rec.attempts > last, "attempts grow across crashes");
        last = rec.attempts;
        if rec.status == "needs_board" {
            assert!(s.ready_work(10).unwrap().iter().all(|w| w.task.id != t), "the Board owns it now");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        // Simulate the scheduler starting it again (skipping the back-off wait), then crash.
        let r = queue(&s, &a, &t).unwrap();
        s.checkout_task(&a, &t, &r, None).unwrap();
        s.start_run(&r, Some(&format!("chat-{crash}"))).unwrap();
    }
    panic!("crash loop never escalated (last attempt {last})");
}

/// P1-8: a new company starts with a warn-only monthly budget (nothing pauses).
#[test]
fn new_companies_start_with_a_warn_only_budget() {
    let s = OrgStore::open_in_memory().unwrap();
    let (o, a, t) = setup(&s);
    let lines = s.budget_overview(&o).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].policy.amount, org_core::budget::DEFAULT_ORG_BUDGET);
    assert!(!lines[0].policy.hard_stop);
    // Spend well past it still admits runs: the default only warns.
    s.record_cost(
        &Actor::System,
        org_store::budgets::NewCost {
            agent_id: a.clone(),
            run_id: None,
            task_id: Some(t.clone()),
            provider: "claude".into(),
            model: "m".into(),
            priced: true,
            billing: None,
            input_tokens: 1,
            output_tokens: 1,
            cost: Money::from_dollars(500),
        },
    )
    .unwrap();
    assert!(queue(&s, &a, &t).is_ok());
    assert_eq!(s.agent(&a).unwrap().status, org_core::AgentStatus::Idle);
}

/// P1-8: agents can't delegate deeper than MAX_REQUEST_DEPTH, nor pile up open children.
#[test]
fn delegation_is_bounded() {
    let s = OrgStore::open_in_memory().unwrap();
    let (o, a, t) = setup(&s);
    let me = Actor::Agent(a.clone());
    let child = |parent: &str, title: &str| {
        s.create_task(&me, NewTask { org_id: o.clone(), title: title.into(), parent_id: Some(parent.into()), assignee_agent_id: Some(a.clone()), ..Default::default() })
    };
    let mut parent = t.clone();
    for depth in 1..=org_core::task_rules::MAX_REQUEST_DEPTH {
        let c = child(&parent, &format!("level {depth}")).unwrap().task;
        assert_eq!(c.request_depth, depth);
        parent = c.id;
    }
    assert!(matches!(child(&parent, "one more"), Err(OrgError::Invalid { .. })), "too deep");
    // The Board can still add work anywhere.
    assert!(s.create_task(&board(), NewTask { org_id: o.clone(), title: "board".into(), parent_id: Some(parent.clone()), ..Default::default() }).is_ok());

    for n in 1..org_core::task_rules::MAX_OPEN_CHILDREN {
        child(&t, &format!("fan {n}")).unwrap();
    }
    assert!(matches!(child(&t, "too many"), Err(OrgError::Invalid { .. })), "fan-out capped");
}

/// P2-6: the Ledger's hash chain catches an edit made outside Kite, and an
/// anchor kept elsewhere catches a rewrite that recomputes the hashes.
#[test]
fn ledger_tampering_is_detected() {
    let dir = std::env::temp_dir().join(format!("kite-chain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("org.sqlite3");
    let s = OrgStore::open(&path).unwrap();
    setup(&s);
    let clean = s.verify_ledger(None).unwrap();
    assert!(clean.ok() && clean.checked > 3 && clean.unchained == 0, "{clean:?}");
    let anchor = s.ledger_head().unwrap().unwrap();
    assert!(s.chain_holds_since(Some(&anchor)).unwrap());
    assert_eq!(org_store::ledger::LedgerHead::decode(&anchor.encode()), Some(anchor.clone()));

    // Another process edits a row (dropping the append-only trigger first).
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute_batch("DROP TRIGGER ledger_no_update; UPDATE ledger SET details = '{\"forged\":true}' WHERE seq = 2;").unwrap();
    let broken = s.verify_ledger(Some(&anchor)).unwrap();
    assert_eq!(broken.broken_at, Some(2));
    assert!(!broken.ok());

    // Recomputing every hash after the edit makes the chain hold again, but
    // the anchored head no longer matches.
    let rows: Vec<(i64, Vec<String>)> = raw
        .prepare("SELECT seq, id, org_id, actor_type, actor_id, action, entity_type, entity_id, COALESCE(agent_id, ''), COALESCE(run_id, ''), details, created_at FROM ledger ORDER BY seq")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, (1..=11).map(|i| r.get::<_, String>(i)).collect::<rusqlite::Result<Vec<_>>>()?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let mut prev = org_store::ledger::CHAIN_GENESIS.to_string();
    for (seq, f) in rows {
        let h = org_store::ledger::chain_hash(&prev, [&f[0], &f[1], &f[2], &f[3], &f[4], &f[5], &f[6], &f[7], &f[8], &f[9], &f[10]]);
        raw.execute("UPDATE ledger SET hash = ?2 WHERE seq = ?1", rusqlite::params![seq, h]).unwrap();
        prev = h;
    }
    let rewritten = s.verify_ledger(Some(&anchor)).unwrap();
    assert_eq!(rewritten.broken_at, None, "the chain alone can be recomputed");
    assert_eq!(rewritten.anchor_ok, Some(false), "the anchor catches it");
    assert!(!s.chain_holds_since(Some(&anchor)).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

/// P2-5: an agent whose stored status disagrees with its runs is put right.
#[test]
fn agent_status_follows_its_runs() {
    let dir = std::env::temp_dir().join(format!("kite-status-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("org.sqlite3");
    let s = OrgStore::open(&path).unwrap();
    let (_o, a, t) = setup(&s);
    let raw = rusqlite::Connection::open(&path).unwrap();
    assert!(s.reconcile_agent_status().unwrap().is_empty(), "nothing to fix");

    // Marked running with no run: idle again (ready_work would skip it forever).
    raw.execute("UPDATE agents SET status = 'running' WHERE id = ?1", [&a]).unwrap();
    assert_eq!(s.reconcile_agent_status().unwrap(), vec![a.clone()]);
    assert_eq!(s.agent(&a).unwrap().status, org_core::AgentStatus::Idle);

    // Idle with a running run: running.
    let r = queue(&s, &a, &t).unwrap();
    s.checkout_task(&a, &t, &r, None).unwrap();
    s.start_run(&r, Some("chat")).unwrap();
    raw.execute("UPDATE agents SET status = 'idle' WHERE id = ?1", [&a]).unwrap();
    assert_eq!(s.reconcile_agent_status().unwrap(), vec![a.clone()]);
    assert_eq!(s.agent(&a).unwrap().status, org_core::AgentStatus::Running);

    // Paused is the Board's call, whatever the runs say.
    raw.execute("UPDATE agents SET status = 'paused' WHERE id = ?1", [&a]).unwrap();
    assert!(s.reconcile_agent_status().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// P3-4: notifications continue from the saved cursor after a restart, so what
/// happened while Kite was closed still notifies (bounded catch-up).
#[test]
fn notifications_resume_where_they_stopped() {
    let s = OrgStore::open_in_memory().unwrap();
    let (o, _a, _t) = setup(&s);
    let end = s.latest_ledger_seq().unwrap();
    assert_eq!(s.notify_start().unwrap(), end, "nothing saved: start at the end");
    s.save_notify_cursor(end).unwrap();
    // Kite is closed; work happens (say, from the CLI or a team server).
    s.create_task(&board(), NewTask { org_id: o.clone(), title: "while away".into(), ..Default::default() }).unwrap();
    assert_eq!(s.notify_start().unwrap(), end, "resumes before the new entries");
    let (_batch, next) = s.notifications_after(end).unwrap();
    assert!(next > end, "the new entries are read");
    // A long absence is capped.
    s.save_notify_cursor(0).unwrap();
    for n in 0..(org_store::notify::NOTIFY_CATCH_UP + 10) {
        s.create_task(&board(), NewTask { org_id: o.clone(), title: format!("t{n}"), ..Default::default() }).unwrap();
    }
    let latest = s.latest_ledger_seq().unwrap();
    assert_eq!(s.notify_start().unwrap(), latest - org_store::notify::NOTIFY_CATCH_UP);
}
