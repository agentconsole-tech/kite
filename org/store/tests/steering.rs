//! Queued follow-ups (M2 slice 4): order, edit/reorder/discard guards,
//! exactly-once delivery that joins the thread in order, and closing.

use org_core::steering::QueuedStatus;
use org_core::{Actor, AgentRole, OrgError, TaskStatus};
use org_store::agents::NewAgent;
use org_store::ledger::LedgerQuery;
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("board".into())
}

struct Fx {
    s: OrgStore,
    org: String,
    agent: String,
    task: String,
}

fn new_agent(org: &str) -> NewAgent {
    NewAgent {
        org_id: org.into(),
        name: "CTO".into(),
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
    }
}

fn fx_at(s: OrgStore) -> Fx {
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
    let agent = s.hire_agent(&board(), new_agent(&org)).unwrap().agent.id;
    s.resume_agent(&board(), &agent).unwrap();
    let task = s
        .create_task(
            &board(),
            NewTask {
                org_id: org.clone(),
                title: "Ship billing".into(),
                assignee_agent_id: Some(agent.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    Fx {
        s,
        org,
        agent,
        task,
    }
}

fn fx() -> Fx {
    fx_at(OrgStore::open_in_memory().unwrap())
}

impl Fx {
    fn q(&self, body: &str) -> String {
        self.s.queue_message(&board(), &self.task, body).unwrap().id
    }
    fn bodies(&self) -> Vec<String> {
        self.s
            .task_queue(&self.task)
            .unwrap()
            .messages
            .into_iter()
            .map(|m| m.body)
            .collect()
    }
}

#[test]
fn messages_queue_in_order_and_explain_the_wait() {
    let f = fx();
    f.q("first");
    f.q("  second \n");
    assert_eq!(f.bodies(), ["first", "second"]);
    let q = f.s.task_queue(&f.task).unwrap();
    assert!(q.wait_reason.contains("Next in line"), "{}", q.wait_reason);
    assert!(!q.can_interrupt && q.live_run_id.is_none());

    f.s.pause_agent(&board(), &f.agent, None).unwrap();
    assert!(f
        .s
        .task_queue(&f.task)
        .unwrap()
        .wait_reason
        .contains("CTO is paused"));
    // Only the Board queues; empty messages are refused.
    assert!(matches!(
        f.s.queue_message(&Actor::Agent(f.agent.clone()), &f.task, "x"),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(f.s.queue_message(&board(), &f.task, "   ").is_err());
}

#[test]
fn edit_reorder_and_discard_are_guarded() {
    let f = fx();
    let a = f.q("a");
    let b = f.q("b");
    let c = f.q("c");

    let edited =
        f.s.edit_message(&board(), &a, "a, but in **Markdown**", Some(1))
            .unwrap();
    assert_eq!(edited.revision, 2);
    // A second tab with the old revision is refused.
    assert!(matches!(
        f.s.edit_message(&board(), &a, "stale", Some(1)),
        Err(OrgError::Conflict { .. })
    ));
    assert!(matches!(
        f.s.discard_message(&board(), &a, Some(1)),
        Err(OrgError::Conflict { .. })
    ));

    f.s.reorder_messages(&board(), &f.task, &[c.clone(), a.clone(), b.clone()])
        .unwrap();
    assert_eq!(f.bodies(), ["c", "a, but in **Markdown**", "b"]);
    // A list missing one (or with an extra) is stale.
    assert!(matches!(
        f.s.reorder_messages(&board(), &f.task, &[c.clone(), a.clone()]),
        Err(OrgError::Conflict { .. })
    ));

    f.s.discard_message(&board(), &b, Some(1)).unwrap();
    assert_eq!(f.bodies(), ["c", "a, but in **Markdown**"]);
    assert!(matches!(
        f.s.edit_message(&board(), &b, "back?", None),
        Err(OrgError::Conflict { .. })
    ));
}

#[test]
fn a_run_delivers_the_queue_once_and_it_joins_the_thread_in_order() {
    let f = fx();
    let a = f.q("use Stripe Checkout");
    f.q("and keep the old plans");
    let claimed = f.s.claim_messages(&f.task, "run-1").unwrap();
    assert_eq!(
        claimed.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
        ["use Stripe Checkout", "and keep the old plans"]
    );
    // On its way: no edits, no second run gets it.
    assert!(matches!(
        f.s.edit_message(&board(), &a, "x", None),
        Err(OrgError::Conflict { .. })
    ));
    assert!(f.s.claim_messages(&f.task, "run-2").unwrap().is_empty());
    // Still listed (claimed) until confirmed.
    assert_eq!(f.bodies().len(), 2);

    assert_eq!(f.s.confirm_messages("run-1").unwrap(), 2);
    assert_eq!(f.s.confirm_messages("run-1").unwrap(), 0);
    assert!(f.bodies().is_empty());
    let thread: Vec<String> =
        f.s.comments(&f.task)
            .unwrap()
            .into_iter()
            .map(|c| c.body)
            .collect();
    assert_eq!(thread, ["use Stripe Checkout", "and keep the old plans"]);
    let sent = f.s.queued_message(&a).unwrap();
    assert_eq!(
        (
            sent.status,
            sent.delivery.as_deref(),
            sent.run_id.as_deref()
        ),
        (QueuedStatus::Dispatched, Some("prompt"), Some("run-1"))
    );
    assert!(sent.comment_id.is_some());
}

#[test]
fn a_run_that_could_not_start_puts_messages_back() {
    let f = fx();
    f.q("hello");
    assert_eq!(f.s.claim_messages(&f.task, "run-1").unwrap().len(), 1);
    f.s.release_messages("run-1").unwrap();
    let m = f.s.task_queue(&f.task).unwrap().messages.remove(0);
    assert_eq!((m.status, m.run_id), (QueuedStatus::Queued, None));
    assert!(
        f.s.comments(&f.task).unwrap().is_empty(),
        "nothing joins the thread until it's sent"
    );
}

#[test]
fn steering_marks_one_message_sent_against_the_live_run() {
    let f = fx();
    let a = f.q("stop using floats for money");
    let b = f.q("later");
    f.s.check_queued(&a, Some(1)).unwrap();
    let m = f.s.mark_steered(&a, "run-live").unwrap();
    assert_eq!(m.delivery.as_deref(), Some("steered"));
    assert!(f.s.mark_steered(&a, "run-live").is_err(), "once");
    assert!(f.s.check_queued(&a, None).is_err());
    assert_eq!(f.bodies(), ["later"]);
    let _ = b;
}

#[test]
fn closing_the_task_drops_what_waits_and_reopen_after_restart_requeues_claims() {
    let f = fx();
    let a = f.q("one");
    f.s.transition_task(&board(), &f.task, TaskStatus::Cancelled, None)
        .unwrap();
    assert_eq!(
        f.s.queued_message(&a).unwrap().status,
        QueuedStatus::Dropped
    );
    assert!(f.s.queue_message(&board(), &f.task, "too late").is_err());

    let dir = std::env::temp_dir().join(format!("org-steering-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("org.sqlite3");
    let task;
    {
        let g = fx_at(OrgStore::open(&path).unwrap());
        g.q("survives a restart");
        assert_eq!(g.s.claim_messages(&g.task, "run-x").unwrap().len(), 1);
        task = g.task.clone();
    }
    let s = OrgStore::open(&path).unwrap();
    assert_eq!(s.claim_messages(&task, "run-y").unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn queue_changes_are_in_the_ledger() {
    let f = fx();
    let count = |p: &str| {
        f.s.ledger(&LedgerQuery {
            org_id: f.org.clone(),
            action_prefix: Some(p.into()),
            limit: Some(100),
            ..Default::default()
        })
        .unwrap()
        .rows
        .len()
    };
    let a = f.q("a");
    let b = f.q("b");
    f.s.edit_message(&board(), &a, "a2", None).unwrap();
    f.s.reorder_messages(&board(), &f.task, &[b.clone(), a.clone()])
        .unwrap();
    f.s.discard_message(&board(), &b, None).unwrap();
    f.s.claim_messages(&f.task, "r").unwrap();
    f.s.confirm_messages("r").unwrap();
    for (action, n) in [
        ("message.queued", 2),
        ("message.edited", 1),
        ("message.reordered", 1),
        ("message.discarded", 1),
        ("message.delivered", 1),
    ] {
        assert_eq!(count(action), n, "{action}");
    }
}
