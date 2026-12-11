//! Documents and artifacts (M2 slice 6): revisions with stale-edit
//! protection and restore, annotations that follow edits, attachments stored
//! once per content, work products, and the library's stacks.

use org_core::documents::{AnchorConfidence, AnchorState, ThreadStatus, WorkProductKind};
use org_core::{Actor, OrgError};
use org_store::documents::{ArtifactKind, ArtifactQuery, DocumentInput};
use org_store::ledger::LedgerQuery;
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::OrgStore;
use serde_json::json;

fn board() -> Actor {
    Actor::Board("board".into())
}

struct Fx {
    s: OrgStore,
    org: String,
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
    let task = s
        .create_task(
            &board(),
            NewTask {
                org_id: org.clone(),
                title: "Plan the migration".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    Fx { s, org, task }
}

fn put(f: &Fx, body: &str, base: Option<i64>) -> Result<org_store::documents::Document, OrgError> {
    f.s.put_document(
        &board(),
        &f.task,
        DocumentInput {
            key: "plan".into(),
            title: Some("Migration plan".into()),
            format: None,
            body: body.into(),
            base_revision: base,
            summary: None,
        },
        None,
    )
}

/// Character offsets of `q` in `body`.
fn range(body: &str, q: &str) -> (usize, usize) {
    let start = body[..body.find(q).unwrap()].chars().count();
    (start, start + q.chars().count())
}

const V1: &str = "We migrate the users table first.\nThen orders.";

#[test]
fn revisions_refuse_stale_edits_and_restore() {
    let f = fx();
    let d = put(&f, V1, None).unwrap();
    assert_eq!(d.revision, 1);
    assert!(
        matches!(put(&f, "other", None), Err(OrgError::Conflict { .. })),
        "creating again needs the base"
    );
    let d2 = put(&f, "We migrate users, then orders.", Some(1)).unwrap();
    assert_eq!(d2.revision, 2);
    assert!(
        matches!(
            put(&f, "late edit", Some(1)),
            Err(OrgError::Conflict { .. })
        ),
        "stale base"
    );
    assert_eq!(
        put(&f, "We migrate users, then orders.", Some(2))
            .unwrap()
            .revision,
        2,
        "same content adds no revision"
    );

    let restored = f.s.restore_document_revision(&board(), &d.id, 1).unwrap();
    assert_eq!((restored.revision, restored.body.as_str()), (3, V1));
    let revs = f.s.document_revisions(&d.id).unwrap();
    assert_eq!(
        revs.iter()
            .map(|r| (r.revision, r.restored_from))
            .collect::<Vec<_>>(),
        [(3, Some(1)), (2, None), (1, None)]
    );
    assert!(f
        .s
        .put_document(
            &board(),
            &f.task,
            DocumentInput {
                key: "Bad Key".into(),
                body: "x".into(),
                ..Default::default()
            },
            None
        )
        .is_err());
    assert_eq!(f.s.document_by_key(&f.task, "plan").unwrap().id, d.id);
}

#[test]
fn annotations_follow_the_quote_across_edits() {
    let f = fx();
    let d = put(&f, V1, None).unwrap();
    let (a, b) = range(V1, "the users table");
    let t =
        f.s.create_annotation(&board(), &d.id, 1, a, b, "Do we need a backup first?", None)
            .unwrap();
    assert_eq!(
        (t.status, t.anchor_state, t.anchor.selected_text.as_str()),
        (ThreadStatus::Open, AnchorState::Active, "the users table")
    );
    assert!(
        matches!(
            f.s.create_annotation(&board(), &d.id, 9, a, b, "x", None),
            Err(OrgError::Conflict { .. })
        ),
        "selection from an old revision"
    );

    // Text inserted above: still exact, the range moves.
    let v2 = format!("Intro.\n\n{V1}");
    put(&f, &v2, Some(1)).unwrap();
    let t2 = &f.s.annotations(&d.id).unwrap()[0];
    assert_eq!(
        (t2.anchor_state, t2.anchor_confidence, t2.current_revision),
        (AnchorState::Active, AnchorConfidence::Exact, 2)
    );
    let shown: String = v2
        .chars()
        .skip(t2.anchor.source_start)
        .take(t2.anchor.source_end - t2.anchor.source_start)
        .collect();
    assert_eq!(shown, "the users table");

    // The quote disappears: orphaned, last place kept.
    put(&f, "Only orders now.", Some(2)).unwrap();
    let t3 = &f.s.annotations(&d.id).unwrap()[0];
    assert_eq!(
        (t3.anchor_state, t3.anchor.selected_text.as_str()),
        (AnchorState::Orphaned, "the users table")
    );
    assert_eq!(f.s.document(&d.id).unwrap().open_threads, 1);

    // Reply, resolve (stops following), reopen (re-anchors).
    f.s.reply_annotation(
        &Actor::Agent("ag".into()),
        &t.id,
        "Backup is in the plan now.",
        Some("run-1"),
    )
    .unwrap();
    let r = f.s.set_annotation_resolved(&board(), &t.id, true).unwrap();
    assert_eq!((r.status, r.comments.len()), (ThreadStatus::Resolved, 2));
    put(&f, V1, Some(3)).unwrap();
    assert_eq!(
        f.s.annotations(&d.id).unwrap()[0].current_revision,
        3,
        "resolved threads don't move"
    );
    let reopened = f.s.set_annotation_resolved(&board(), &t.id, false).unwrap();
    assert_eq!(
        (
            reopened.status,
            reopened.anchor_state,
            reopened.current_revision
        ),
        (ThreadStatus::Open, AnchorState::Active, 4)
    );
    assert!(
        f.s.create_annotation(&board(), &d.id, 4, 0, 0, "x", None)
            .is_err(),
        "empty selection"
    );
}

#[test]
fn attachments_are_stored_once_per_content() {
    let f = fx();
    let sha = "a".repeat(64);
    let a =
        f.s.add_attachment(&board(), &f.task, "screenshot.png", &sha, 2048, None)
            .unwrap();
    let b =
        f.s.add_attachment(&board(), &f.task, "same-again.png", &sha, 2048, None)
            .unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(
        (a.sha256.as_str(), a.content_type.as_str()),
        (sha.as_str(), "image/png")
    );
    assert_eq!(f.s.attachments(&f.task).unwrap().len(), 2);
    assert!(f
        .s
        .add_attachment(&board(), &f.task, "x.bin", "nothex", 1, None)
        .is_err());
    assert!(f
        .s
        .add_attachment(&board(), &f.task, "huge.zip", &sha, 26 * 1024 * 1024, None)
        .is_err());
}

#[test]
fn an_attachment_from_another_company_is_not_found() {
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
    let a =
        f.s.add_attachment(&board(), &f.task, "notes.txt", &"b".repeat(64), 12, None)
            .unwrap();
    assert_eq!(f.s.attachment_in_org(&f.org, &a.id).unwrap().id, a.id);
    assert!(
        matches!(
            f.s.attachment_in_org(&other, &a.id),
            Err(OrgError::NotFound { .. })
        ),
        "another company's attachment id is not found"
    );
}

#[test]
fn work_products_and_the_library() {
    let f = fx();
    let branch =
        f.s.add_work_product(
            &board(),
            &f.task,
            WorkProductKind::Branch,
            "kite/cto/kite-1",
            None,
            Some("3 files, +42 −7"),
            json!({ "files": 3 }),
            None,
        )
        .unwrap();
    let again =
        f.s.add_work_product(
            &board(),
            &f.task,
            WorkProductKind::Branch,
            "kite/cto/kite-1",
            None,
            Some("4 files, +50 −7"),
            json!({ "files": 4 }),
            None,
        )
        .unwrap();
    assert_eq!(branch.id, again.id, "one branch product per task, updated");
    f.s.add_work_product(
        &board(),
        &f.task,
        WorkProductKind::Link,
        "PR #12",
        Some("https://github.com/x/y/pull/12"),
        None,
        json!({}),
        None,
    )
    .unwrap();
    assert!(f
        .s
        .add_work_product(
            &board(),
            &f.task,
            WorkProductKind::Link,
            "bad",
            Some("ftp://x"),
            None,
            json!({}),
            None
        )
        .is_err());
    assert_eq!(f.s.work_products(&f.task).unwrap().len(), 2);

    put(&f, V1, None).unwrap();
    f.s.add_attachment(&board(), &f.task, "notes.txt", &"b".repeat(64), 100, None)
        .unwrap();
    let other =
        f.s.create_task(
            &board(),
            NewTask {
                org_id: f.org.clone(),
                title: "Pricing page".into(),
                ..Default::default()
            },
        )
        .unwrap()
        .task
        .id;
    f.s.put_document(
        &board(),
        &other,
        DocumentInput {
            key: "copy".into(),
            body: "Hello".into(),
            ..Default::default()
        },
        None,
    )
    .unwrap();

    let all =
        f.s.artifacts(&ArtifactQuery {
            org_id: f.org.clone(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all.len(), 2, "one stack per task");
    assert_eq!(all[0].task_title, "Pricing page", "newest activity first");
    assert_eq!(all[1].items.len(), 4);
    let docs =
        f.s.artifacts(&ArtifactQuery {
            org_id: f.org.clone(),
            kind: Some(ArtifactKind::Document),
            search: None,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(docs.iter().map(|s| s.items.len()).sum::<usize>(), 2);
    let found =
        f.s.artifacts(&ArtifactQuery {
            org_id: f.org.clone(),
            kind: None,
            search: Some("pull/12".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        (found.len(), found[0].items[0].title.as_str()),
        (1, "PR #12")
    );
    let by_task =
        f.s.artifacts(&ArtifactQuery {
            org_id: f.org.clone(),
            kind: None,
            search: Some("migration".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        by_task[0].items.len(),
        4,
        "a task match keeps its whole stack"
    );
}

#[test]
fn diagram_search_uses_labels_not_the_body() {
    use org_core::documents::DocFormat;
    use org_core::rich::ArtifactMedia;
    use org_store::search::SearchQuery;

    let f = fx();
    let spec = json!({
        "title": "Checkout",
        "nodes": [
            { "id": "api", "label": "Orders API", "kind": "service", "tech": "axum" },
            { "id": "db", "label": "Postgres", "kind": "database" }
        ],
        "edges": [{ "from": "api", "to": "db", "verb": "writes" }]
    });
    let diagram = org_core::diagram::parse_spec(&spec).unwrap();
    f.s.put_document(
        &board(),
        &f.task,
        DocumentInput {
            key: "architecture".into(),
            title: Some("Checkout".into()),
            format: Some(DocFormat::Excalidraw),
            body: org_core::diagram::body(&diagram),
            base_revision: None,
            summary: None,
        },
        None,
    )
    .unwrap();

    let hit = |text: &str| {
        f.s.search(&SearchQuery {
            org_id: f.org.clone(),
            text: text.into(),
            kinds: vec!["document".into()],
            limit: None,
        })
        .unwrap()
    };
    assert!(hit("Orders API").hits.iter().any(|h| h.kind == "document"));
    assert!(
        hit("kiteApiNode").hits.is_empty(),
        "raw scene JSON must not be searchable"
    );
    let library = f
        .s
        .artifacts(&ArtifactQuery {
            org_id: f.org.clone(),
            kind: Some(ArtifactKind::Document),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(library[0].items[0].media, ArtifactMedia::Diagram);
}

#[test]
fn assets_are_deduped_per_company() {
    let f = fx();
    let sha = "a".repeat(64);
    let one = f.s.put_asset(&f.org, &sha, 120, "image/png").unwrap();
    let two = f.s.put_asset(&f.org, &sha, 120, "image/png").unwrap();
    assert_eq!(one.id, two.id);
    assert_eq!(f.s.asset_in_org(&f.org, &one.id).unwrap().byte_size, 120);
    assert!(f.s.put_asset(&f.org, "not-a-hash", 1, "image/png").is_err());
    assert!(f.s.put_asset(&f.org, &sha, 0, "image/png").is_err());
}

#[test]
fn diagram_links_follow_the_scene() {
    use org_core::documents::DocFormat;

    let f = fx();
    let with_ref = |label: &str, reference: bool| {
        let node = if reference {
            json!({
                "id": "api", "label": label, "kind": "service",
                "ref": { "type": "task", "id": f.task.clone() }
            })
        } else {
            json!({ "id": "api", "label": label, "kind": "service" })
        };
        org_core::diagram::parse_spec(&json!({
            "title": "Checkout", "nodes": [node], "edges": []
        }))
        .unwrap()
    };
    let mut base = None;
    for (label, reference) in [("first", true), ("second", false)] {
        let doc = f
            .s
            .put_document(
                &board(),
                &f.task,
                DocumentInput {
                    key: "architecture".into(),
                    title: Some("Checkout".into()),
                    format: Some(DocFormat::Excalidraw),
                    body: org_core::diagram::body(&with_ref(label, reference)),
                    base_revision: base,
                    summary: None,
                },
                None,
            )
            .unwrap();
        base = Some(doc.revision);
        let links = f.s.diagram_links(&f.org, "task", &f.task).unwrap();
        assert_eq!(links.len(), usize::from(reference), "revision {}", doc.revision);
        if reference {
            assert_eq!((links[0].key.as_str(), links[0].element_id.as_str()), ("architecture", "n-api"));
            f.s.put_document_preview(&f.org, &doc.id, doc.revision, "<svg/>").unwrap();
            assert_eq!(
                f.s.document_preview(&f.org, &doc.id, doc.revision).unwrap().as_deref(),
                Some("<svg/>")
            );
            assert_eq!(
                f.s.document_preview(&f.org, &doc.id, 0).unwrap().as_deref(),
                Some("<svg/>")
            );
        }
    }
}

#[test]
fn document_activity_is_in_the_ledger() {
    let f = fx();
    let d = put(&f, V1, None).unwrap();
    put(&f, "v2", Some(1)).unwrap();
    f.s.restore_document_revision(&board(), &d.id, 1).unwrap();
    let (a, b) = range(V1, "users");
    let t =
        f.s.create_annotation(&board(), &d.id, 3, a, b, "?", None)
            .unwrap();
    f.s.reply_annotation(&board(), &t.id, "!", None).unwrap();
    f.s.set_annotation_resolved(&board(), &t.id, true).unwrap();
    f.s.add_attachment(&board(), &f.task, "a.txt", &"c".repeat(64), 1, None)
        .unwrap();
    f.s.add_work_product(
        &board(),
        &f.task,
        WorkProductKind::Merge,
        "Merged abc123",
        None,
        None,
        json!({}),
        None,
    )
    .unwrap();
    let actions: Vec<String> =
        f.s.ledger(&LedgerQuery {
            org_id: f.org.clone(),
            limit: Some(100),
            ..Default::default()
        })
        .unwrap()
        .rows
        .into_iter()
        .map(|r| r.entry.action)
        .collect();
    for a in [
        "document.created",
        "document.saved",
        "document.restored",
        "annotation.created",
        "annotation.replied",
        "annotation.resolved",
        "attachment.added",
        "work_product.recorded",
    ] {
        assert!(actions.iter().any(|x| x == a), "{a}");
    }
}
