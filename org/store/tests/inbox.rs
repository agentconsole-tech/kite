//! Personal task Inbox (store v25): views, read state, archive, snooze and
//! what brings an archived task back, against a real in-memory store.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use chrono::{Duration, TimeZone, Utc};
use org_core::inbox::InboxView;
use org_core::{Actor, AgentRole, TaskStatus};
use org_store::agents::NewAgent;
use org_store::ledger::LedgerQuery;
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("user-1".into())
}

struct World {
    s: OrgStore,
    clock: Arc<AtomicI64>,
    org: String,
    agent: String,
}

impl World {
    fn new() -> Self {
        let clock = Arc::new(AtomicI64::new(
            Utc.with_ymd_and_hms(2026, 11, 7, 12, 0, 0)
                .unwrap()
                .timestamp(),
        ));
        let c = clock.clone();
        let s = OrgStore::open_in_memory_with_clock(Box::new(move || {
            Utc.timestamp_opt(c.load(Ordering::SeqCst), 0).unwrap()
        }))
        .unwrap();
        let org = s
            .create_org(
                &board(),
                NewOrg {
                    name: "Acme".into(),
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
                    instructions: String::new(),
                    autonomy: None,
                    built_in: false,
                },
            )
            .unwrap()
            .agent
            .id;
        World {
            s,
            clock,
            org,
            agent,
        }
    }

    /// Move the clock on, so each step has its own timestamp.
    fn tick(&self) {
        self.clock.fetch_add(60, Ordering::SeqCst);
    }

    fn view(&self, v: InboxView) -> Vec<String> {
        self.s
            .inbox_tasks(&board(), &self.org, v)
            .unwrap()
            .rows
            .into_iter()
            .map(|r| r.identifier)
            .collect()
    }

    fn row(&self, v: InboxView, ident: &str) -> org_core::inbox::InboxTask {
        self.s
            .inbox_tasks(&board(), &self.org, v)
            .unwrap()
            .rows
            .into_iter()
            .find(|r| r.identifier == ident)
            .unwrap()
    }
}

#[test]
fn mine_unread_read_and_tabs() {
    let w = World::new();
    let mine =
        w.s.create_task(
            &board(),
            NewTask {
                org_id: w.org.clone(),
                title: "Fix login".into(),
                assignee_agent_id: Some(w.agent.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    let agents =
        w.s.create_task(
            &Actor::Agent(w.agent.clone()),
            NewTask {
                org_id: w.org.clone(),
                title: "Agent's own".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .task;

    assert_eq!(
        w.view(InboxView::Mine),
        vec![mine.identifier.clone()],
        "an agent's own task isn't mine"
    );
    assert_eq!(w.view(InboxView::All).len(), 2);
    assert_eq!(
        w.row(InboxView::Mine, &mine.identifier).reason.as_deref(),
        Some("You created it")
    );
    assert!(!w.row(InboxView::Mine, &mine.identifier).unread);

    w.tick();
    w.s.add_comment(
        &Actor::Agent(w.agent.clone()),
        &mine.id,
        "Done the first part",
        None,
    )
    .unwrap();
    assert_eq!(w.view(InboxView::Unread), vec![mine.identifier.clone()]);
    let view = w.s.inbox_tasks(&board(), &w.org, InboxView::Mine).unwrap();
    assert_eq!(
        view.tabs
            .iter()
            .find(|t| t.view == InboxView::Unread)
            .unwrap()
            .count,
        1
    );

    let before =
        w.s.ledger(&LedgerQuery {
            org_id: w.org.clone(),
            limit: Some(1000),
            ..Default::default()
        })
        .unwrap()
        .rows
        .len();
    w.tick();
    w.s.set_task_read(&board(), &mine.id, true).unwrap();
    assert!(w.view(InboxView::Unread).is_empty());
    let after =
        w.s.ledger(&LedgerQuery {
            org_id: w.org.clone(),
            limit: Some(1000),
            ..Default::default()
        })
        .unwrap()
        .rows
        .len();
    assert_eq!(before, after, "reading leaves no Ledger row");

    w.s.set_task_read(&board(), &mine.id, false).unwrap();
    assert_eq!(
        w.view(InboxView::Unread),
        vec![mine.identifier.clone()],
        "mark unread brings it back"
    );
    assert!(
        w.s.set_task_read(&Actor::Agent(w.agent.clone()), &mine.id, true)
            .is_err(),
        "agents have no Inbox"
    );
    let _ = agents;
}

#[test]
fn archive_hides_until_the_task_needs_me_and_snooze_ends() {
    let w = World::new();
    let t =
        w.s.create_task(
            &board(),
            NewTask {
                org_id: w.org.clone(),
                title: "Ship it".into(),
                assignee_agent_id: Some(w.agent.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    w.tick();
    w.s.archive_inbox_task(&board(), &t.id, None).unwrap();
    assert!(w.view(InboxView::Mine).is_empty());
    assert!(w.view(InboxView::All).is_empty());
    assert_eq!(w.view(InboxView::Archived), vec![t.identifier.clone()]);
    let task_after = w.s.task(&t.id).unwrap();
    assert_eq!(
        task_after.status, t.status,
        "archiving never changes the task"
    );

    w.tick();
    w.s.add_comment(&Actor::Agent(w.agent.clone()), &t.id, "still going", None)
        .unwrap();
    assert!(
        w.view(InboxView::Mine).is_empty(),
        "an ordinary agent comment doesn't bring it back"
    );

    w.tick();
    w.s.transition_task(&board(), &t.id, TaskStatus::Blocked, None)
        .unwrap();
    assert_eq!(
        w.view(InboxView::Mine),
        vec![t.identifier.clone()],
        "moving to blocked brings it back"
    );
    assert_eq!(w.view(InboxView::Blocked), vec![t.identifier.clone()]);

    // Snooze: hidden until the time, then back without anyone touching it.
    w.tick();
    let until = w.s.now() + Duration::hours(3);
    w.s.archive_inbox_task(&board(), &t.id, Some(until))
        .unwrap();
    let row = w.row(InboxView::Archived, &t.identifier);
    assert_eq!(row.snoozed_until, Some(until));
    w.clock.fetch_add(3 * 3600, Ordering::SeqCst);
    assert_eq!(
        w.view(InboxView::Mine),
        vec![t.identifier.clone()],
        "the snooze ended"
    );
    assert!(
        w.s.archive_inbox_task(&board(), &t.id, Some(w.s.now() - Duration::minutes(1)))
            .is_err(),
        "a snooze must end in the future"
    );

    // Restore, with Ledger entries for the deliberate actions only.
    w.tick();
    w.s.archive_inbox_task(&board(), &t.id, None).unwrap();
    w.s.restore_inbox_task(&board(), &t.id).unwrap();
    assert_eq!(w.view(InboxView::Mine), vec![t.identifier.clone()]);
    let actions: Vec<String> =
        w.s.ledger(&LedgerQuery {
            org_id: w.org.clone(),
            action_prefix: Some("inbox.".into()),
            ..Default::default()
        })
        .unwrap()
        .rows
        .into_iter()
        .map(|r| r.entry.action)
        .collect();
    assert_eq!(
        actions,
        [
            "inbox.restored",
            "inbox.archived",
            "inbox.snoozed",
            "inbox.archived"
        ]
    );
}

#[test]
fn stars_and_recents_for_the_sidebar() {
    let w = World::new();
    let a =
        w.s.create_task(
            &board(),
            NewTask {
                org_id: w.org.clone(),
                title: "First".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .task;
    let b =
        w.s.create_task(
            &board(),
            NewTask {
                org_id: w.org.clone(),
                title: "Second".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .task;

    let links =
        w.s.toggle_star(&board(), &w.org, "agent", &w.agent)
            .unwrap();
    assert_eq!(links.starred.len(), 1);
    assert_eq!(links.starred[0].label, "Eng");
    let links = w.s.toggle_star(&board(), &w.org, "task", &a.id).unwrap();
    assert_eq!(links.starred[1].label, format!("{} First", a.identifier));
    assert!(w
        .s
        .toggle_star(&board(), &w.org, "task", &"missing".to_string())
        .is_err());
    let links =
        w.s.toggle_star(&board(), &w.org, "agent", &w.agent)
            .unwrap();
    assert_eq!(links.starred.len(), 1, "a second toggle unstars");

    // Recent = the tasks I opened, newest first.
    w.s.set_task_read(&board(), &a.id, true).unwrap();
    w.tick();
    w.s.set_task_read(&board(), &b.id, true).unwrap();
    let recent: Vec<String> =
        w.s.nav_links(&board(), &w.org)
            .unwrap()
            .recent
            .into_iter()
            .map(|l| l.id)
            .collect();
    assert_eq!(recent, vec![b.id.clone(), a.id.clone()]);

    // A terminated agent's star drops out without an error.
    w.s.toggle_star(&board(), &w.org, "agent", &w.agent)
        .unwrap();
    w.s.terminate_agent(&board(), &w.agent).unwrap();
    assert!(w
        .s
        .nav_links(&board(), &w.org)
        .unwrap()
        .starred
        .iter()
        .all(|l| l.kind != "agent"));
}
