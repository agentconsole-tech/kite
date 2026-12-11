//! Search, notifications, preferences and task views (M2 slice 7): the index
//! stays current through triggers, stays inside its org, can't be broken by what
//! a person types; notifications follow personal participation; saved
//! arrangements come back normalized.

use org_core::notify::{NotifyKind, NotifyTarget};
use org_core::preferences::{
    SidebarChange, TaskColumn, TaskGrouping, TaskLayout, TaskSort, TaskViewPrefs,
};
use org_core::{Actor, AgentRole, TaskOrigin, TaskPriority, TaskStatus};
use org_store::agents::NewAgent;
use org_store::documents::DocumentInput;
use org_store::ledger::LedgerQuery;
use org_store::orgs::NewOrg;
use org_store::search::{SearchQuery, SearchResults};
use org_store::task_views::TaskViewFilter;
use org_store::tasks::{NewTask, TaskPatch};
use org_store::work::NewProject;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("board".into())
}

struct Fx {
    s: OrgStore,
    org: String,
    agent: String,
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
    let agent = hire(&s, &org, "Ada");
    Fx { s, org, agent }
}

fn hire(s: &OrgStore, org: &str, name: &str) -> String {
    s.hire_agent(
        &board(),
        NewAgent {
            org_id: org.into(),
            name: name.into(),
            role: AgentRole::Engineer,
            title: None,
            icon: None,
            reports_to: None,
            capabilities: Some("payments".into()),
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
    fn search(&self, text: &str) -> SearchResults {
        self.s
            .search(&SearchQuery {
                org_id: self.org.clone(),
                text: text.into(),
                ..Default::default()
            })
            .unwrap()
    }
    fn kinds(&self, text: &str) -> Vec<String> {
        self.search(text).hits.into_iter().map(|h| h.kind).collect()
    }
    fn agent_actor(&self) -> Actor {
        Actor::Agent(self.agent.clone())
    }
    /// Everything said since `after`, and the new position.
    fn said(&self, after: i64) -> (Vec<org_core::notify::Notification>, i64) {
        self.s.notifications_after(after).unwrap()
    }
}

#[test]
fn every_kind_of_record_is_found_and_leads_back_to_its_task() {
    let f = fx();
    let t = f.task("Rotate the zebra credentials");
    f.s.add_comment(&board(), &t, "The giraffe log shows the failure", None)
        .unwrap();
    let doc =
        f.s.put_document(
            &board(),
            &t,
            DocumentInput {
                key: "plan".into(),
                title: Some("Rollout".into()),
                body: "Migrate the okapi tables".into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    let thread =
        f.s.create_annotation(
            &board(),
            &doc.id,
            doc.revision,
            0,
            7,
            "Why the lemur?",
            None,
        )
        .unwrap();
    f.s.create_project(
        &board(),
        NewProject {
            org_id: f.org.clone(),
            name: "Walrus site".into(),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(f.kinds("zebra"), ["task"]);
    assert_eq!(f.kinds("giraffe"), ["comment"]);
    assert_eq!(f.kinds("okapi"), ["document"]);
    assert_eq!(f.kinds("lemur"), ["annotation"]);
    assert_eq!(f.kinds("walrus"), ["project"]);
    assert_eq!(f.kinds("payments"), ["agent"]);
    assert_eq!(f.kinds("Ada"), ["agent"]);
    assert!(!thread.id.is_empty());

    let hit = f.search("giraffe").hits.remove(0);
    assert_eq!(
        (hit.task_id.as_deref(), hit.identifier.as_deref()),
        (Some(t.as_str()), Some("KITE-1"))
    );
    assert_eq!(hit.title, "Rotate the zebra credentials");
    assert_eq!(hit.task_status, Some(TaskStatus::Backlog));
    assert!(
        hit.snippet.iter().any(|p| p.hit && p.text == "giraffe"),
        "{:?}",
        hit.snippet
    );
    assert_eq!(f.search("Rollout").hits[0].title, "Rollout");
}

#[test]
fn the_index_follows_edits() {
    let f = fx();
    let t = f.task("Old heron title");
    assert_eq!(f.kinds("heron").len(), 1);
    f.s.update_task(
        &board(),
        &t,
        TaskPatch {
            title: Some("New ibis title".into()),
            description: Some(Some("about cranes".into())),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(f.kinds("heron").is_empty(), "the old title is gone");
    assert_eq!(f.kinds("ibis").len(), 1);
    assert_eq!(f.kinds("cranes").len(), 1);

    let d =
        f.s.put_document(
            &board(),
            &t,
            DocumentInput {
                key: "plan".into(),
                body: "first puffin".into(),
                ..Default::default()
            },
            None,
        )
        .unwrap();
    assert_eq!(f.kinds("puffin"), ["document"]);
    f.s.put_document(
        &board(),
        &t,
        DocumentInput {
            key: "plan".into(),
            body: "second tern".into(),
            base_revision: Some(d.revision),
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert!(
        f.kinds("puffin").is_empty(),
        "search covers the current revision only"
    );
    assert_eq!(f.kinds("tern"), ["document"]);
}

#[test]
fn identifiers_prefixes_and_phrases() {
    let f = fx();
    for i in 0..11 {
        f.task(&format!("Filler task {i}"));
    }
    let hits = f.search("kite-1").hits;
    assert_eq!(
        hits[0].identifier.as_deref(),
        Some("KITE-1"),
        "exact identifier first"
    );
    assert!(
        hits.iter()
            .any(|h| h.identifier.as_deref() == Some("KITE-10")),
        "prefix also matches"
    );
    assert_eq!(f.search("fill").hits.len(), 11, "prefix");
    assert_eq!(
        f.search("\"task filler\"").hits.len(),
        0,
        "a phrase keeps its order"
    );
    assert_eq!(f.search("\"filler task\"").hits.len(), 11);
    assert_eq!(
        f.search(r#"filler "task 3""#).hits.len(),
        1,
        "all terms are required"
    );
    assert_eq!(
        f.search("filler 3").hits.len(),
        2,
        "a bare number also matches the identifier: KITE-3 is Filler task 2"
    );
}

#[test]
fn titles_outrank_bodies() {
    let f = fx();
    let body = f.task("Something else");
    f.s.add_comment(&board(), &body, "mentions a narwhal in passing", None)
        .unwrap();
    f.task("Narwhal migration");
    let hits = f.search("narwhal").hits;
    assert_eq!(
        hits.iter().map(|h| h.kind.as_str()).collect::<Vec<_>>(),
        ["task", "comment"]
    );
}

#[test]
fn what_people_type_cannot_break_the_query() {
    let f = fx();
    f.task("Fix C++ (again) AND ship");
    for q in [
        "\"",
        "\"\"",
        "(",
        ")",
        "*",
        "AND",
        "OR NOT",
        "NEAR(",
        "title:x",
        "-",
        "^a",
        "{a}",
        "a\"b",
        "c++",
        "'; DROP TABLE tasks;--",
        "\u{1}",
        "日本語",
    ] {
        f.search(q); // `search` unwraps: any FTS5 syntax error fails the test
    }
    assert_eq!(f.search("c++").hits.len(), 1);
    assert_eq!(f.search("(again)").hits.len(), 1);
    assert_eq!(f.search("AND").hits.len(), 1, "a keyword is just a word");
    assert!(f.search("   ").hits.is_empty());
}

#[test]
fn results_stay_inside_their_org() {
    let f = fx();
    f.task("Shared secret wombat");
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
    f.s.create_task(
        &board(),
        NewTask {
            org_id: other.clone(),
            title: "Other wombat".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(f.search("wombat").hits.len(), 1);
    assert_eq!(f.search("wombat").hits[0].title, "Shared secret wombat");
    assert_eq!(f.search("is:open").hits.len(), 1, "operators too");
}

#[test]
fn operators_narrow_to_tasks() {
    let f = fx();
    let p =
        f.s.create_project(
            &board(),
            NewProject {
                org_id: f.org.clone(),
                name: "Acme App".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let mine =
        f.s.create_task(
            &board(),
            NewTask {
                org_id: f.org.clone(),
                title: "Mine tapir".into(),
                assignee_user_id: Some("me".into()),
                priority: Some(TaskPriority::High),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    let adas =
        f.s.create_task(
            &board(),
            NewTask {
                org_id: f.org.clone(),
                title: "Adas tapir".into(),
                assignee_agent_id: Some(f.agent.clone()),
                project_id: Some(p.id.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    f.s.add_comment(&board(), &adas, "tapir note", None)
        .unwrap();

    let ids = |q: &str| {
        f.search(q)
            .hits
            .into_iter()
            .filter_map(|h| h.task_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("assignee:me"), std::slice::from_ref(&mine));
    assert_eq!(
        ids("assignee:ada"),
        std::slice::from_ref(&adas),
        "operator alone lists tasks, not their comments"
    );
    assert_eq!(
        ids(r#"project:"acme app""#),
        std::slice::from_ref(&adas)
    );
    assert_eq!(ids("priority:high"), std::slice::from_ref(&mine));
    assert_eq!(ids("status:done").len(), 0);
    assert_eq!(ids("is:closed").len(), 0);
    assert_eq!(ids("updated:>1d").len(), 2);
    assert_eq!(ids("tapir assignee:me"), std::slice::from_ref(&mine));
    assert_eq!(
        f.search("tapir assignee:ada").hits.len(),
        2,
        "text matches a task and its comment"
    );
    assert_eq!(f.search("assignee:ada").pills[0].value, "ada");

    let none = f.search("assignee:nobody");
    assert!(none.hits.is_empty());
    assert_eq!(none.note.as_deref(), Some("No agent is called nobody"));

    let only_comments =
        f.s.search(&SearchQuery {
            org_id: f.org.clone(),
            text: "tapir".into(),
            kinds: vec!["comment".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(only_comments.hits.len(), 1);
}

#[test]
fn old_records_are_indexed_by_the_migration() {
    let dir = std::env::temp_dir().join(format!("org-store-search-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("org.sqlite3");
    let _ = std::fs::remove_file(&path);
    let (org, task);
    {
        let s = OrgStore::open(&path).unwrap();
        org = s
            .create_org(
                &board(),
                NewOrg {
                    name: "Kite".into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .id;
        task = s
            .create_task(
                &board(),
                NewTask {
                    org_id: org.clone(),
                    title: "Backfilled quokka".into(),
                    ..Default::default()
                },
            )
            .unwrap()
            .task
            .id;
        s.add_comment(&board(), &task, "old numbat comment", None)
            .unwrap();
    }
    {
        // Back to a database from before v9, as if this version never ran.
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(
            "DROP TABLE IF EXISTS approval_waits; DROP TABLE IF EXISTS repo_agents; DROP TABLE IF EXISTS first_wins; DROP INDEX IF EXISTS tasks_sprint; ALTER TABLE tasks DROP COLUMN plan_sprint_id; ALTER TABLE tasks DROP COLUMN sprint_id; DROP TABLE IF EXISTS sprints; DROP TABLE IF EXISTS map_builds; DROP TABLE notify_cursor; ALTER TABLE ledger DROP COLUMN hash; ALTER TABLE company_runtime_settings DROP COLUMN sandbox; DROP INDEX runs_one_live_per_task; DROP TABLE managed_agent_profiles; DROP TABLE plugin_config; DROP TABLE plugins; DROP TABLE ai_subscriptions; DROP TABLE channel_files; ALTER TABLE channel_messages DROP COLUMN subject; DROP TABLE account_pool_pins; DROP TABLE agent_account_pools; DROP TABLE account_pools; DROP TABLE skill_sources; DROP TABLE routine_webhook_receipts; DROP TABLE routine_webhooks; DROP TABLE board_owner; DROP TABLE workspace_services; ALTER TABLE secrets DROP COLUMN external_ref; DROP TABLE guard_events; DROP TABLE company_runtime_settings; DROP TABLE environment_bindings; DROP TABLE environments; DROP TABLE cli_tokens; DROP TABLE gateway_activity; DROP TABLE gateways; DROP TABLE tool_profiles; DROP TABLE cli_logins; DROP TABLE feedback_votes; DROP TABLE conference_waits; DROP TABLE conference_messages; DROP TABLE ai_invocations; DROP TABLE company_ai_settings; DROP TABLE instance_flags; DROP TABLE announcement_dismissals; DROP TABLE skill_test_runs; DROP TABLE skill_versions; DROP TABLE project_members; DROP TABLE task_grants; ALTER TABLE projects DROP COLUMN private_owner; ALTER TABLE tasks DROP COLUMN private_owner; ALTER TABLE cost_events DROP COLUMN recovered_at; ALTER TABLE cost_events DROP COLUMN billing; DROP TABLE channel_messages; DROP TABLE channel_threads; DROP TABLE channel_identities; DROP TABLE channels; ALTER TABLE orgs DROP COLUMN logo_type; ALTER TABLE orgs DROP COLUMN logo_sha256; DROP TABLE task_tree_cancel_members; DROP TABLE task_tree_cancels; DROP TABLE task_holds; DROP TABLE task_inbox_archives; DROP TABLE task_read_states; DROP TABLE hosted_secrets; DROP TABLE run_leases; DROP TABLE agent_hosts; DROP TABLE org_devices; DROP TABLE org_invites; DROP TABLE org_members; DROP TABLE org_template_installs; DROP TABLE flow_runs; DROP TABLE flows; DROP TABLE app_connection_policies; DROP TABLE app_connection_grants; DROP TABLE app_connection_apps; DROP TABLE app_connections; DROP TABLE case_handoff_queue; DROP TABLE status_card_updates; DROP TABLE status_cards; DROP TABLE case_handoffs; DROP TABLE case_tasks; DROP TABLE cases; DROP TABLE first_run; DROP TABLE map_proposals; DROP TABLE findings; DROP TABLE map_owners; DROP TABLE map_snapshots; DROP TABLE autonomy_dismissals; DROP INDEX tasks_goal_origin; DROP TABLE agent_skill_policies; DROP TABLE org_skills; DROP TABLE agent_api_keys; DROP TABLE secret_bindings; DROP TABLE secret_versions; DROP TABLE secrets; DROP TABLE user_secret_definitions;
             DROP TABLE search_fts; DROP TABLE search_docs; DROP TABLE preferences;
             DROP TRIGGER search_tasks_ai; DROP TRIGGER search_tasks_au; DROP TRIGGER search_tasks_ad;
             DROP TRIGGER search_comments_ai; DROP TRIGGER search_comments_au; DROP TRIGGER search_comments_ad;
             DROP TRIGGER search_documents_ai; DROP TRIGGER search_documents_au; DROP TRIGGER search_documents_ad;
             DROP TRIGGER search_annotation_comments_ai; DROP TRIGGER search_annotation_comments_au; DROP TRIGGER search_annotation_comments_ad;
             DROP TRIGGER search_projects_ai; DROP TRIGGER search_projects_au; DROP TRIGGER search_projects_ad;
             DROP TRIGGER search_agents_ai; DROP TRIGGER search_agents_au; DROP TRIGGER search_agents_ad;
             DROP INDEX tasks_one_conversation; DROP INDEX tasks_handoff_from;
             ALTER TABLE tasks DROP COLUMN conversation_agent_id; ALTER TABLE tasks DROP COLUMN conversation_user_id;
             ALTER TABLE tasks DROP COLUMN conversation_reset_at; ALTER TABLE tasks DROP COLUMN handoff_from_id;
             ALTER TABLE tasks DROP COLUMN delegation_wait_at;
             ALTER TABLE documents DROP COLUMN search_text;
             DROP TABLE diagram_links;
             DROP TABLE document_previews;
             DROP TABLE agent_notes;
             DROP TABLE task_intake;
             UPDATE schema_version SET version = 8;",
        )
        .unwrap();
    }
    let s = OrgStore::open(&path).unwrap();
    let q = |t: &str| {
        s.search(&SearchQuery {
            org_id: org.clone(),
            text: t.into(),
            ..Default::default()
        })
        .unwrap()
        .hits
        .len()
    };
    assert_eq!((q("quokka"), q("numbat")), (1, 1));
    // A deleted comment leaves the index.
    drop(s);
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute("DELETE FROM comments WHERE task_id = ?1", [&task])
        .unwrap();
    drop(c);
    let s = OrgStore::open(&path).unwrap();
    assert_eq!(
        s.search(&SearchQuery {
            org_id: org,
            text: "numbat".into(),
            ..Default::default()
        })
        .unwrap()
        .hits
        .len(),
        0
    );
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

// ─── Notifications ───────────────────────────────────────────────────────────

#[test]
fn the_boards_own_actions_say_nothing_and_participation_decides_the_rest() {
    let f = fx();
    let start = f.s.latest_ledger_seq().unwrap();
    let mine =
        f.s.create_task(
            &board(),
            NewTask {
                org_id: f.org.clone(),
                title: "Mine".into(),
                assignee_agent_id: Some(f.agent.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    f.s.add_comment(&board(), &mine, "go", None).unwrap();
    let (said, pos) = f.said(start);
    assert!(said.is_empty(), "own actions are quiet: {said:?}");

    f.s.add_comment(&f.agent_actor(), &mine, "started", None)
        .unwrap();
    let (said, pos) = f.said(pos);
    assert_eq!(said.len(), 1);
    assert_eq!(
        (said[0].kind, said[0].title.as_str(), said[0].body.as_str()),
        (NotifyKind::Comment, "Ada commented", "KITE-1 · Mine")
    );
    assert_eq!(said[0].target, NotifyTarget::Task(mine.clone()));

    // A task an agent made: quiet until the Board joins in.
    let sub =
        f.s.create_task(
            &f.agent_actor(),
            NewTask {
                org_id: f.org.clone(),
                title: "Sub".into(),
                origin: Some(TaskOrigin::Agent),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    f.s.add_comment(&f.agent_actor(), &sub, "note", None)
        .unwrap();
    let (said, pos) = f.said(pos);
    assert!(said.is_empty(), "{said:?}");
    f.s.add_comment(&f.agent_actor(), &sub, "really @board, look", None)
        .unwrap();
    let (said, pos) = f.said(pos);
    assert_eq!(
        (said[0].kind, said[0].title.as_str()),
        (NotifyKind::Mention, "Ada mentioned you")
    );
    f.s.add_comment(&board(), &sub, "looking", None).unwrap();
    f.s.add_comment(&f.agent_actor(), &sub, "thanks", None)
        .unwrap();
    let (said, pos) = f.said(pos);
    assert_eq!(said.len(), 1, "a comment joins the Board in");

    // A routine's task doesn't count as the Board's, even when the Board's action started it.
    let routine =
        f.s.create_task(
            &board(),
            NewTask {
                org_id: f.org.clone(),
                title: "Fired".into(),
                origin: Some(TaskOrigin::Routine),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    f.s.add_comment(&f.agent_actor(), &routine, "ran", None)
        .unwrap();
    let (said, _) = f.said(pos);
    assert!(said.is_empty(), "{said:?}");
}

#[test]
fn status_changes_notify_only_when_they_matter() {
    let f = fx();
    let t =
        f.s.create_task(
            &board(),
            NewTask {
                org_id: f.org.clone(),
                title: "Ship".into(),
                assignee_agent_id: Some(f.agent.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    let pos = f.s.latest_ledger_seq().unwrap();
    f.s.transition_task(&f.agent_actor(), &t, TaskStatus::InProgress, None)
        .unwrap();
    let (said, pos) = f.said(pos);
    assert!(said.is_empty(), "starting is quiet: {said:?}");
    f.s.transition_task(&f.agent_actor(), &t, TaskStatus::InReview, None)
        .unwrap();
    let (said, _) = f.said(pos);
    assert_eq!(
        (said[0].kind, said[0].title.as_str(), said[0].body.as_str()),
        (NotifyKind::Status, "KITE-1 is ready for review", "Ship")
    );
}

#[test]
fn a_cursor_never_repeats() {
    let f = fx();
    let t = f.task("Keep");
    let pos = f.s.latest_ledger_seq().unwrap();
    f.s.add_comment(&f.agent_actor(), &t, "one", None).unwrap();
    let (said, next) = f.said(pos);
    assert_eq!(said.len(), 1);
    let (again, same) = f.said(next);
    assert!(again.is_empty());
    assert_eq!(same, next);
}

// ─── Preferences ─────────────────────────────────────────────────────────────

#[test]
fn preferences_are_per_person_per_org_and_ledgered_only_when_they_change() {
    let f = fx();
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
    let b = board();
    let p =
        f.s.update_sidebar(
            &b,
            &f.org,
            &SidebarChange::Move {
                item: "projects".into(),
                delta: -7,
            },
        )
        .unwrap();
    assert_eq!(p.records[0], "projects");
    assert_eq!(
        f.s.sidebar_prefs(&b, &f.org).unwrap().records[0],
        "projects",
        "saved"
    );
    assert_eq!(
        f.s.sidebar_prefs(&b, &other).unwrap().records[0],
        "goals",
        "another org"
    );
    assert_eq!(
        f.s.sidebar_prefs(&Actor::Board("someone".into()), &f.org)
            .unwrap()
            .records[0],
        "goals",
        "another person"
    );
    assert!(f
        .s
        .update_sidebar(
            &b,
            &f.org,
            &SidebarChange::Toggle {
                group: "nope".into()
            }
        )
        .is_err());

    let count = || {
        f.s.ledger(&LedgerQuery {
            org_id: f.org.clone(),
            action_prefix: Some("preference.".into()),
            ..Default::default()
        })
        .unwrap()
        .rows
        .len()
    };
    assert_eq!(count(), 1);
    f.s.update_sidebar(
        &b,
        &f.org,
        &SidebarChange::Move {
            item: "projects".into(),
            delta: -1,
        },
    )
    .unwrap();
    assert_eq!(count(), 1, "already first: nothing changed");
    let prefs = TaskViewPrefs {
        layout: TaskLayout::Timeline,
        sort: TaskSort::Priority,
        group: TaskGrouping::Assignee,
        columns: vec![TaskColumn::Project],
        show_finished: true,
    };
    f.s.set_task_view_prefs(&b, &f.org, prefs.clone()).unwrap();
    f.s.set_task_view_prefs(&b, &f.org, prefs.clone()).unwrap();
    assert_eq!(count(), 2);
    assert_eq!(f.s.task_view_prefs(&b, &f.org).unwrap(), prefs);
    assert!(f
        .s
        .set_task_view_prefs(&b, &"missing".to_string(), prefs)
        .is_err());
}

// ─── Task views ──────────────────────────────────────────────────────────────

#[test]
fn the_task_view_applies_saved_arrangement_and_resolves_names() {
    let f = fx();
    let b = board();
    let p =
        f.s.create_project(
            &b,
            NewProject {
                org_id: f.org.clone(),
                name: "App".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let parent =
        f.s.create_task(
            &b,
            NewTask {
                org_id: f.org.clone(),
                title: "Parent".into(),
                assignee_agent_id: Some(f.agent.clone()),
                project_id: Some(p.id),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    f.s.create_task(
        &f.agent_actor(),
        NewTask {
            org_id: f.org.clone(),
            title: "Child".into(),
            parent_id: Some(parent.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let done = f.task("Finished");
    f.s.transition_task(&b, &done, TaskStatus::Cancelled, None)
        .unwrap();

    let none = TaskViewFilter::default();
    let v = f.s.task_view(&b, &f.org, &none).unwrap();
    assert_eq!((v.total, v.truncated, v.axis.is_none()), (2, false, true));
    let rows = &v.groups[0].rows;
    let child = rows.iter().find(|r| r.row.task.title == "Child").unwrap();
    assert_eq!(
        (
            child.row.parent_identifier.as_deref(),
            child.row.created_by_name.as_str(),
            child.row.assignee_name.as_str()
        ),
        (Some("KITE-1"), "Ada", "Unassigned")
    );
    let par = rows.iter().find(|r| r.row.task.title == "Parent").unwrap();
    assert_eq!(
        (
            par.row.project_name.as_deref(),
            par.row.assignee_name.as_str(),
            par.row.created_by_name.as_str()
        ),
        (Some("App"), "Ada", "Board")
    );

    f.s.set_task_view_prefs(
        &b,
        &f.org,
        TaskViewPrefs {
            layout: TaskLayout::Timeline,
            group: TaskGrouping::Assignee,
            show_finished: true,
            ..Default::default()
        },
    )
    .unwrap();
    let v = f.s.task_view(&b, &f.org, &none).unwrap();
    assert_eq!(v.total, 3);
    assert!(v.axis.is_some());
    assert!(v
        .groups
        .iter()
        .flat_map(|g| &g.rows)
        .all(|r| r.bar.is_some()));
    assert_eq!(
        v.groups
            .iter()
            .map(|g| g.label.as_str())
            .collect::<Vec<_>>(),
        ["Ada", "Unassigned"]
    );

    let filtered =
        f.s.task_view(
            &b,
            &f.org,
            &TaskViewFilter {
                search: Some("chil".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(filtered.total, 1);
    assert_eq!(
        f.s.task_view(
            &b,
            &f.org,
            &TaskViewFilter {
                assignee_agent_id: Some(f.agent.clone()),
                ..Default::default()
            }
        )
        .unwrap()
        .total,
        1
    );
}
