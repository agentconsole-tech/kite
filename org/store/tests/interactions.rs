//! Questions and confirmations (M2 slice 3): one answer settles once, the
//! audience is enforced, dismissal isn't an answer, and each answer reaches
//! exactly one run.

use org_core::interactions::{
    ContinuationPolicy, InteractionStatus, Request, Resolver, ResolverPolicy, Response,
};
use org_core::{Actor, AgentRole, OrgError, TaskStatus};
use org_store::agents::NewAgent;
use org_store::interactions::NewInteraction;
use org_store::ledger::LedgerQuery;
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::OrgStore;
use serde_json::json;

const BOARD: Resolver<'static> = Resolver::Board("board");

fn board() -> Actor {
    Actor::Board("board".into())
}

struct Fx {
    s: OrgStore,
    org: String,
    agent: String,
    task: String,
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
    s.resume_agent(&board(), &agent).unwrap();
    let task = s
        .create_task(
            &board(),
            NewTask {
                org_id: org.clone(),
                title: "Build billing".into(),
                assignee_agent_id: Some(agent.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    // The agent is working on it, then asks and waits.
    s.checkout_task(&agent, &task, &"run-1".into(), None)
        .unwrap();
    Fx {
        s,
        org,
        agent,
        task,
    }
}

fn questions() -> Request {
    serde_json::from_value(json!({ "kind": "ask_user_questions", "questions": [
        { "id": "db", "prompt": "Which database?", "mode": "single", "options": [{ "id": "pg", "label": "Postgres" }, { "id": "lite", "label": "SQLite" }] }
    ] }))
    .unwrap()
}

fn pick(id: &str) -> Response {
    serde_json::from_value(
        json!({ "action": "answer", "answers": [{ "questionId": "db", "optionIds": [id] }] }),
    )
    .unwrap()
}

impl Fx {
    fn me(&self) -> Actor {
        Actor::Agent(self.agent.clone())
    }

    fn ask_with(
        &self,
        request: Request,
        f: impl FnOnce(&mut NewInteraction),
    ) -> org_store::interactions::Interaction {
        let mut n = NewInteraction {
            task_id: self.task.clone(),
            request,
            continuation: ContinuationPolicy::WakeAssignee,
            resolver_policy: ResolverPolicy::Anyone,
            supersede_on_board_comment: false,
            addressee: None,
            source_run_id: Some("run-1".into()),
            idempotency_key: None,
        };
        f(&mut n);
        self.s
            .create_interaction(&self.me(), n)
            .unwrap()
            .interaction
    }

    /// Ask and block the task, as the engine's tool does.
    fn ask(&self) -> org_store::interactions::Interaction {
        let i = self.ask_with(questions(), |_| {});
        self.s
            .transition_task(&self.me(), &self.task, TaskStatus::Blocked, None)
            .unwrap();
        i
    }

    fn status(&self) -> TaskStatus {
        self.s.task(&self.task).unwrap().status
    }
}

#[test]
fn an_answer_settles_once_and_reaches_exactly_one_run() {
    let f = fx();
    let i = f.ask();
    assert!(f.s.interaction(&board(), &i.id).unwrap().actionable);
    assert_eq!(
        f.s.open_interactions(&board(), &f.org, false)
            .unwrap()
            .len(),
        1
    );

    let done = f.s.resolve_interaction(BOARD, &i.id, &pick("pg")).unwrap();
    assert!(done.applied && done.wakes);
    assert_eq!(done.interaction.status, InteractionStatus::Answered);
    assert_eq!(
        done.interaction.summary.as_deref(),
        Some("- Which database? → Postgres")
    );
    assert_eq!(done.interaction.delivery.as_deref(), Some("pending"));
    // Nothing else waits, so the task goes back to work.
    assert_eq!(f.status(), TaskStatus::InProgress);

    // Double click / second tab: the same answer replays, a different one conflicts.
    let again = f.s.resolve_interaction(BOARD, &i.id, &pick("pg")).unwrap();
    assert!(!again.applied && !again.wakes);
    assert!(matches!(
        f.s.resolve_interaction(BOARD, &i.id, &pick("lite")),
        Err(OrgError::Conflict { .. })
    ));

    // Two runs race for the answer: only the first gets it.
    let first = f.s.claim_deliveries(&f.task, "run-2").unwrap();
    assert_eq!(first.len(), 1);
    assert!(first[0].text.contains("Postgres"));
    assert!(f.s.claim_deliveries(&f.task, "run-3").unwrap().is_empty());
    assert_eq!(f.s.confirm_deliveries("run-2").unwrap(), 1);
    assert_eq!(f.s.confirm_deliveries("run-2").unwrap(), 0);
    assert!(f.s.claim_deliveries(&f.task, "run-4").unwrap().is_empty());
    assert_eq!(
        f.s.interaction(&board(), &i.id)
            .unwrap()
            .delivery
            .as_deref(),
        Some("delivered")
    );
    assert!(f
        .s
        .open_interactions(&board(), &f.org, false)
        .unwrap()
        .is_empty());
}

#[test]
fn a_run_that_could_not_start_releases_the_answer() {
    let f = fx();
    let i = f.ask();
    f.s.resolve_interaction(BOARD, &i.id, &pick("lite"))
        .unwrap();
    assert_eq!(f.s.claim_deliveries(&f.task, "run-2").unwrap().len(), 1);
    f.s.release_deliveries("run-2").unwrap();
    let next = f.s.claim_deliveries(&f.task, "run-3").unwrap();
    assert_eq!(next.len(), 1);
    assert!(next[0].text.contains("SQLite"));
}

#[test]
fn claims_left_by_a_closed_app_return_on_open() {
    let dir = std::env::temp_dir().join(format!("org-interactions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("org.sqlite3");
    let task_id;
    {
        let s = OrgStore::open(&path).unwrap();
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
        let t = s
            .create_task(
                &board(),
                NewTask {
                    org_id: org,
                    title: "T".into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .task;
        task_id = t.id.clone();
        let created = s
            .create_interaction(
                &board(),
                NewInteraction {
                    task_id: t.id.clone(),
                    request: questions(),
                    continuation: ContinuationPolicy::WakeAssignee,
                    resolver_policy: ResolverPolicy::Anyone,
                    supersede_on_board_comment: false,
                    addressee: None,
                    source_run_id: None,
                    idempotency_key: None,
                },
            )
            .unwrap();
        s.resolve_interaction(BOARD, &created.interaction.id, &pick("pg"))
            .unwrap();
        assert_eq!(s.claim_deliveries(&t.id, "run-x").unwrap().len(), 1);
    }
    let s = OrgStore::open(&path).unwrap();
    assert_eq!(s.claim_deliveries(&task_id, "run-y").unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn invalid_answers_save_nothing() {
    let f = fx();
    let i = f.ask();
    let bad = serde_json::from_value(json!({ "action": "answer", "answers": [] })).unwrap();
    assert!(matches!(
        f.s.resolve_interaction(BOARD, &i.id, &bad),
        Err(OrgError::Invalid { .. })
    ));
    assert!(f
        .s
        .resolve_interaction(BOARD, &i.id, &Response::Accept { selected: vec![] })
        .is_err());
    let still = f.s.interaction(&board(), &i.id).unwrap();
    assert_eq!(still.status, InteractionStatus::Pending);
    assert_eq!(f.status(), TaskStatus::Blocked);
    // A malformed request is refused before it's saved.
    let empty: Request =
        serde_json::from_value(json!({ "kind": "ask_user_questions", "questions": [] })).unwrap();
    let n = NewInteraction {
        task_id: f.task.clone(),
        request: empty,
        continuation: ContinuationPolicy::None,
        resolver_policy: ResolverPolicy::Anyone,
        supersede_on_board_comment: false,
        addressee: None,
        source_run_id: None,
        idempotency_key: None,
    };
    assert!(f.s.create_interaction(&f.me(), n).is_err());
}

#[test]
fn dismiss_is_not_an_answer_and_reopen_restores_it() {
    let f = fx();
    let i = f.ask();
    assert!(matches!(
        f.s.dismiss_interaction(&f.me(), &i.id),
        Err(OrgError::Forbidden { .. })
    ));
    let d = f.s.dismiss_interaction(&board(), &i.id).unwrap();
    assert!(d.dismissed_at.is_some());
    assert_eq!(d.status, InteractionStatus::Pending);
    assert!(f
        .s
        .open_interactions(&board(), &f.org, false)
        .unwrap()
        .is_empty());
    assert_eq!(
        f.s.open_interactions(&board(), &f.org, true).unwrap().len(),
        1
    );
    // Nothing was delivered, the task still waits.
    assert!(f.s.claim_deliveries(&f.task, "run-2").unwrap().is_empty());
    assert_eq!(f.status(), TaskStatus::Blocked);
    // A plain Board comment doesn't answer it either.
    f.s.add_comment(&board(), &f.task, "Looking at this tomorrow", None)
        .unwrap();
    assert_eq!(
        f.s.interaction(&board(), &i.id).unwrap().status,
        InteractionStatus::Pending
    );

    let r = f.s.reopen_interaction(&board(), &i.id).unwrap();
    assert!(r.dismissed_at.is_none());
    assert_eq!(r.request, i.request);
    // Answering a dismissed request works and clears the dismissal.
    let done = f.s.resolve_interaction(BOARD, &i.id, &pick("pg")).unwrap();
    assert!(done.interaction.dismissed_at.is_none());
    assert!(matches!(
        f.s.dismiss_interaction(&board(), &i.id),
        Err(OrgError::Conflict { .. })
    ));
}

#[test]
fn confirmations_accept_decline_and_wake_on_accept_only() {
    let f = fx();
    let confirm: Request =
        serde_json::from_value(json!({ "kind": "request_confirmation", "prompt": "Drop the legacy table?", "rejectRequiresReason": true })).unwrap();
    let a = f.ask_with(confirm.clone(), |n| {
        n.continuation = ContinuationPolicy::WakeAssigneeOnAccept
    });
    assert!(f
        .s
        .resolve_interaction(BOARD, &a.id, &Response::Reject { reason: None })
        .is_err());
    let declined =
        f.s.resolve_interaction(
            BOARD,
            &a.id,
            &Response::Reject {
                reason: Some("keep it a week".into()),
            },
        )
        .unwrap();
    assert_eq!(declined.interaction.status, InteractionStatus::Rejected);
    assert!(!declined.wakes);
    assert_eq!(declined.interaction.delivery, None);
    assert!(
        f.s.resolve_interaction(BOARD, &a.id, &Response::Accept { selected: vec![] })
            .is_err(),
        "can't flip a decision"
    );

    let b = f.ask_with(confirm, |n| {
        n.continuation = ContinuationPolicy::WakeAssigneeOnAccept
    });
    let accepted =
        f.s.resolve_interaction(BOARD, &b.id, &Response::Accept { selected: vec![] })
            .unwrap();
    assert!(accepted.wakes);
    assert_eq!(
        f.s.claim_deliveries(&f.task, "run-2").unwrap()[0].text,
        "Accepted: “Drop the legacy table?”"
    );

    let boxes: Request = serde_json::from_value(json!({
        "kind": "request_checkbox_confirmation", "prompt": "Which to migrate?",
        "options": [{ "id": "u", "label": "Users" }, { "id": "o", "label": "Orders" }]
    }))
    .unwrap();
    let c = f.ask_with(boxes, |_| {});
    assert!(f
        .s
        .resolve_interaction(
            BOARD,
            &c.id,
            &Response::Accept {
                selected: vec!["x".into()]
            }
        )
        .is_err());
    let ok =
        f.s.resolve_interaction(
            BOARD,
            &c.id,
            &Response::Accept {
                selected: vec!["o".into()],
            },
        )
        .unwrap();
    assert_eq!(
        ok.interaction.summary.as_deref(),
        Some("Accepted “Which to migrate?” for: Orders")
    );
}

#[test]
fn audience_is_enforced_at_resolve_time() {
    let f = fx();
    let human = f.ask_with(questions(), |n| {
        n.resolver_policy = ResolverPolicy::HumanOnly
    });
    let other = Resolver::Agent {
        id: "someone",
        run_id: Some("run-9"),
    };
    assert!(matches!(
        f.s.resolve_interaction(other, &human.id, &pick("pg")),
        Err(OrgError::Forbidden { .. })
    ));
    // The asking agent's view says why it can't act.
    let seen = f.s.interaction(&f.me(), &human.id).unwrap();
    assert!(!seen.actionable);
    assert_eq!(
        seen.not_actionable_reason.as_deref(),
        Some("Only a person can answer this")
    );

    let nc = f.ask_with(
        serde_json::from_value(
            json!({ "kind": "request_confirmation", "prompt": "Review my plan" }),
        )
        .unwrap(),
        |n| n.resolver_policy = ResolverPolicy::NotCreator,
    );
    let me = Resolver::Agent {
        id: &f.agent,
        run_id: Some("run-7"),
    };
    assert!(matches!(
        f.s.resolve_interaction(me, &nc.id, &Response::Accept { selected: vec![] }),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(matches!(
        f.s.resolve_interaction(
            Resolver::Agent {
                id: &f.agent,
                run_id: None
            },
            &nc.id,
            &Response::Accept { selected: vec![] }
        ),
        Err(OrgError::Invalid { .. })
    ));
    f.s.resolve_interaction(BOARD, &nc.id, &Response::Accept { selected: vec![] })
        .unwrap();
    assert!(f.s.interaction(&board(), &nc.id).unwrap().resolved_by == Some(board()));
}

#[test]
fn newer_requests_comments_and_closing_supersede() {
    let f = fx();
    // Idempotent create: same key + same payload replays; different payload conflicts.
    let k = |n: &mut NewInteraction| n.idempotency_key = Some("ask-db".into());
    let first = f.ask_with(questions(), k);
    let replay =
        f.s.create_interaction(
            &f.me(),
            NewInteraction {
                task_id: f.task.clone(),
                request: questions(),
                continuation: ContinuationPolicy::WakeAssignee,
                resolver_policy: ResolverPolicy::Anyone,
                supersede_on_board_comment: false,
                addressee: None,
                source_run_id: Some("run-1".into()),
                idempotency_key: Some("ask-db".into()),
            },
        )
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.interaction.id, first.id);

    // A newer question from the same agent replaces the older one.
    let newer = f.ask_with(
        serde_json::from_value(json!({ "kind": "ask_user_questions", "questions": [{ "id": "q", "prompt": "Region?", "mode": "text" }] })).unwrap(),
        |n| n.supersede_on_board_comment = true,
    );
    let old = f.s.interaction(&board(), &first.id).unwrap();
    assert_eq!(old.status, InteractionStatus::Expired);
    assert_eq!(old.outcome.as_deref(), Some("superseded_by_newer_request"));
    assert_eq!(old.outcome_ref.as_deref(), Some(newer.id.as_str()));
    assert!(matches!(
        f.s.resolve_interaction(BOARD, &old.id, &pick("pg")),
        Err(OrgError::Conflict { .. })
    ));

    // The Board answers in the thread instead: it expires, wakes the agent, unblocks the task.
    f.s.transition_task(&f.me(), &f.task, TaskStatus::Blocked, None)
        .unwrap();
    let c =
        f.s.add_comment(&board(), &f.task, "eu-west-1, and keep it cheap", None)
            .unwrap();
    let gone = f.s.interaction(&board(), &newer.id).unwrap();
    assert_eq!(gone.status, InteractionStatus::Expired);
    assert_eq!(gone.outcome_ref.as_deref(), Some(c.id.as_str()));
    assert_eq!(f.status(), TaskStatus::InProgress);
    assert_eq!(f.s.claim_deliveries(&f.task, "run-2").unwrap().len(), 1);
    f.s.release_deliveries("run-2").unwrap();

    // Closing the task closes what's open and drops undelivered answers.
    let open = f.ask_with(
        serde_json::from_value(json!({ "kind": "request_confirmation", "prompt": "Deploy?" }))
            .unwrap(),
        |_| {},
    );
    f.s.transition_task(&board(), &f.task, TaskStatus::Cancelled, None)
        .unwrap();
    let closed = f.s.interaction(&board(), &open.id).unwrap();
    assert_eq!(closed.status, InteractionStatus::Cancelled);
    assert_eq!(closed.outcome.as_deref(), Some("task_closed"));
    assert!(f.s.claim_deliveries(&f.task, "run-3").unwrap().is_empty());
    assert!(f
        .s
        .create_interaction(
            &f.me(),
            NewInteraction {
                task_id: f.task.clone(),
                request: questions(),
                continuation: ContinuationPolicy::None,
                resolver_policy: ResolverPolicy::Anyone,
                supersede_on_board_comment: false,
                addressee: None,
                source_run_id: None,
                idempotency_key: None,
            }
        )
        .is_err());
}

#[test]
fn every_interaction_change_is_in_the_ledger() {
    let f = fx();
    let count = |prefix: &str| {
        f.s.ledger(&LedgerQuery {
            org_id: f.org.clone(),
            action_prefix: Some(prefix.into()),
            limit: Some(100),
            ..Default::default()
        })
        .unwrap()
        .rows
        .len()
    };
    let i = f.ask();
    f.s.dismiss_interaction(&board(), &i.id).unwrap();
    f.s.reopen_interaction(&board(), &i.id).unwrap();
    f.s.resolve_interaction(BOARD, &i.id, &pick("pg")).unwrap();
    f.s.claim_deliveries(&f.task, "run-2").unwrap();
    f.s.confirm_deliveries("run-2").unwrap();
    for action in [
        "interaction.created",
        "interaction.dismissed",
        "interaction.reopened",
        "interaction.resolved",
        "interaction.delivered",
    ] {
        assert_eq!(count(action), 1, "{action}");
    }
}
