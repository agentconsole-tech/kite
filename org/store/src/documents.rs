//! Task documents, annotation threads, attachments, work products and the
//! Artifacts library (`documents`, `document_revisions`,
//! `document_annotation_threads/comments`, `assets`, `issue_attachments`,
//! `issue_work_products`; features `documents-artifacts/*`). Rules are
//! `org_core::documents`; this module keeps them:
//!
//! - **Documents**: one per (task, key). [`OrgStore::put_document`] creates
//!   or saves the next revision, refusing a save based on an older revision
//!   (two writers can't overwrite each other); restoring is a new revision.
//!   Every save re-anchors the document's open annotation threads in the same
//!   transaction.
//! - **Annotations**: a thread is anchored to a quote of the revision it was
//!   made on and carries comments; resolving and reopening are recorded.
//! - **Attachments**: an asset per (org, content hash), so the same file
//!   attached twice is stored once; the engine copies the bytes.
//! - **Work products**: the task's branch (one, updated as it changes), the
//!   merge commit, and links.
//! - **Library** ([`OrgStore::artifacts`]): everything above for an org,
//!   filtered by kind or text, grouped into one stack per task.

use org_core::documents::{
    self, Anchor, AnchorConfidence, AnchorState, DocFormat, ThreadStatus, WorkProductKind,
};
use org_core::rich::{media_of, ArtifactMedia};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ledger::{self, Entry};
use crate::sql;
use crate::tasks::load_task;
use crate::OrgStore;

/// A task document at its latest revision.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub id: Id,
    pub org_id: Id,
    pub task_id: Id,
    pub key: String,
    pub title: Option<String>,
    pub format: DocFormat,
    pub body: String,
    pub revision: i64,
    pub created_by: Actor,
    pub updated_by: Actor,
    /// Open annotation threads.
    pub open_threads: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// One saved version of a document.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentRevision {
    pub id: Id,
    pub document_id: Id,
    pub revision: i64,
    pub title: Option<String>,
    pub format: DocFormat,
    pub body: String,
    pub summary: Option<String>,
    pub actor: Actor,
    pub run_id: Option<Id>,
    /// Set when this revision restored an older one.
    pub restored_from: Option<i64>,
    pub created_at: Timestamp,
}

/// What saving a document takes.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentInput {
    pub key: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub format: Option<DocFormat>,
    pub body: String,
    /// The revision this edit started from (`None` only to create).
    #[serde(default)]
    pub base_revision: Option<i64>,
    /// One line on what changed.
    #[serde(default)]
    pub summary: Option<String>,
}

/// A comment on an annotation thread.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationComment {
    pub id: Id,
    pub body: String,
    pub author: Actor,
    pub run_id: Option<Id>,
    pub created_at: Timestamp,
}

/// A comment thread anchored to a quote of a document.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationThread {
    pub id: Id,
    pub task_id: Id,
    pub document_id: Id,
    pub status: ThreadStatus,
    pub anchor_state: AnchorState,
    pub anchor_confidence: AnchorConfidence,
    /// The quote's last known place (in `current_revision`).
    pub anchor: Anchor,
    pub original_revision: i64,
    pub current_revision: i64,
    pub created_by: Actor,
    pub resolved_by: Option<Actor>,
    pub resolved_at: Option<Timestamp>,
    pub comments: Vec<AnnotationComment>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// One content-addressed file in the assets store, with or without an
/// attachment row. Canvas images use this primitive directly.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub id: Id,
    pub org_id: Id,
    pub sha256: String,
    pub byte_size: i64,
    pub content_type: String,
    pub created_at: Timestamp,
}

/// A file attached to a task.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: Id,
    pub org_id: Id,
    pub task_id: Id,
    pub file_name: String,
    pub content_type: String,
    pub byte_size: i64,
    /// Content hash; the file is `<assets dir>/<sha256>`.
    pub sha256: String,
    pub created_by: Actor,
    pub run_id: Option<Id>,
    pub created_at: Timestamp,
}

/// A deliverable linked to a task.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkProduct {
    pub id: Id,
    pub org_id: Id,
    pub task_id: Id,
    pub kind: WorkProductKind,
    pub title: String,
    pub url: Option<String>,
    pub summary: Option<String>,
    pub metadata: Value,
    pub created_by: Actor,
    pub run_id: Option<Id>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// What a library item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Document,
    Attachment,
    WorkProduct,
}

/// One item in the Artifacts library.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub kind: ArtifactKind,
    pub id: Id,
    pub title: String,
    /// Kind-specific line: `Revision 3 · 2 open comments`, `PNG · 120 KB`, `Branch · 3 files`.
    pub detail: String,
    /// How it's shown, and which gallery filter it's under.
    pub media: ArtifactMedia,
    pub updated_at: Timestamp,
}

/// A task's artifacts (one stack in the library).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactStack {
    pub task_id: Id,
    pub task_identifier: String,
    pub task_title: String,
    pub items: Vec<Artifact>,
    pub updated_at: Timestamp,
}

/// Library filters.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ArtifactQuery {
    pub org_id: Id,
    pub kind: Option<ArtifactKind>,
    /// Matches titles, file names, keys and task identifiers/titles (case-insensitive).
    pub search: Option<String>,
    /// Gallery filter: only these kinds of media. Empty means all.
    pub media: Vec<ArtifactMedia>,
}

/// One diagram that shows a linked record (`customData.kiteRef`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramLink {
    pub document_id: Id,
    pub element_id: String,
    pub entity_type: String,
    pub entity_id: Id,
    pub key: String,
    pub title: Option<String>,
    pub task_id: Id,
    pub updated_at: Timestamp,
}

fn bad_json(col: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        format!("bad JSON in {col}").into(),
    )
}

const DOC_SELECT: &str = "SELECT d.*, (SELECT COUNT(*) FROM annotation_threads t WHERE t.document_id = d.id AND t.status = 'open') AS open_threads FROM documents d";

fn row_to_doc(r: &Row<'_>) -> rusqlite::Result<Document> {
    Ok(Document {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        key: r.get("key")?,
        title: r.get("title")?,
        format: sql::get_enum(r, "format", DocFormat::parse)?,
        body: r.get("body")?,
        revision: r.get("revision")?,
        created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
        updated_by: sql::get_actor(r, "updated_by_type", "updated_by_id")?,
        open_threads: r.get("open_threads")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

fn load_doc(c: &Connection, id: &str) -> Result<Document> {
    c.query_row(&format!("{DOC_SELECT} WHERE d.id = ?1"), [id], row_to_doc)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Document"))
}

fn row_to_thread(r: &Row<'_>) -> rusqlite::Result<AnnotationThread> {
    Ok(AnnotationThread {
        id: r.get("id")?,
        task_id: r.get("task_id")?,
        document_id: r.get("document_id")?,
        status: sql::get_enum(r, "status", ThreadStatus::parse)?,
        anchor_state: sql::get_enum(r, "anchor_state", AnchorState::parse)?,
        anchor_confidence: sql::get_enum(r, "anchor_confidence", AnchorConfidence::parse)?,
        anchor: serde_json::from_value(sql::get_json(r, "anchor")?)
            .map_err(|_| bad_json("anchor"))?,
        original_revision: r.get("original_revision")?,
        current_revision: r.get("current_revision")?,
        created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
        resolved_by: match r.get::<_, Option<String>>("resolved_by_type")? {
            Some(_) => Some(sql::get_actor(r, "resolved_by_type", "resolved_by_id")?),
            None => None,
        },
        resolved_at: sql::get_ts_opt(r, "resolved_at")?,
        comments: Vec::new(),
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

fn with_comments(c: &Connection, mut t: AnnotationThread) -> Result<AnnotationThread> {
    let mut stmt = c
        .prepare(
            "SELECT * FROM annotation_comments WHERE thread_id = ?1 ORDER BY created_at, rowid",
        )
        .map_err(sql::err)?;
    t.comments = stmt
        .query_map([&t.id], |r| {
            Ok(AnnotationComment {
                id: r.get("id")?,
                body: r.get("body")?,
                author: sql::get_actor(r, "author_type", "author_id")?,
                run_id: r.get("run_id")?,
                created_at: sql::get_ts(r, "created_at")?,
            })
        })
        .map_err(sql::err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql::err)?;
    Ok(t)
}

fn load_thread(c: &Connection, id: &str) -> Result<AnnotationThread> {
    let t = c
        .query_row(
            "SELECT * FROM annotation_threads WHERE id = ?1",
            [id],
            row_to_thread,
        )
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Comment thread"))?;
    with_comments(c, t)
}

const ATTACHMENT_SELECT: &str = "SELECT a.*, s.sha256, s.byte_size, s.content_type FROM attachments a JOIN assets s ON s.id = a.asset_id";

fn row_to_attachment(r: &Row<'_>) -> rusqlite::Result<Attachment> {
    Ok(Attachment {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        file_name: r.get("file_name")?,
        content_type: r.get("content_type")?,
        byte_size: r.get("byte_size")?,
        sha256: r.get("sha256")?,
        created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
        run_id: r.get("run_id")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn row_to_product(r: &Row<'_>) -> rusqlite::Result<WorkProduct> {
    Ok(WorkProduct {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        task_id: r.get("task_id")?,
        kind: sql::get_enum(r, "kind", WorkProductKind::parse)?,
        title: r.get("title")?,
        url: r.get("url")?,
        summary: r.get("summary")?,
        metadata: sql::get_json(r, "metadata")?,
        created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
        run_id: r.get("run_id")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

fn clean(s: Option<String>) -> Option<String> {
    s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}

/// Replace a diagram's derived entity links (`customData.kiteRef`). The scene
/// is the truth; this table is only the reverse lookup.
fn sync_diagram_links(
    tx: &Transaction<'_>,
    now: Timestamp,
    org_id: &str,
    document_id: &str,
    body: &str,
) -> Result<()> {
    tx.execute("DELETE FROM diagram_links WHERE document_id = ?1", [document_id])
        .map_err(sql::err)?;
    for link in org_core::diagram::refs(body) {
        tx.execute(
            "INSERT OR IGNORE INTO diagram_links (org_id, document_id, element_id, entity_type, entity_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![org_id, document_id, link.element_id, link.kind, link.id, sql::ts(now)],
        )
        .map_err(sql::err)?;
    }
    Ok(())
}

/// Write the next revision of `doc` and re-anchor its open threads.
#[allow(clippy::too_many_arguments)]
fn save_revision(
    tx: &Transaction<'_>,
    now: Timestamp,
    actor: &Actor,
    doc: &Document,
    title: Option<String>,
    format: DocFormat,
    body: &str,
    summary: Option<String>,
    run_id: Option<&str>,
    restored_from: Option<i64>,
) -> Result<()> {
    let revision = doc.revision + 1;
    let search_text = if format == DocFormat::Excalidraw {
        org_core::diagram::search_text(body)
    } else {
        None
    };
    let rows = tx
        .execute(
            "UPDATE documents SET title = ?3, format = ?4, body = ?5, revision = ?6, updated_by_type = ?7, updated_by_id = ?8, updated_at = ?9, search_text = ?10
             WHERE id = ?1 AND revision = ?2",
            params![doc.id, doc.revision, title, format.as_str(), body, revision, actor.type_str(), actor.id_str(), sql::ts(now), search_text],
        )
        .map_err(sql::err)?;
    if rows == 0 {
        return Err(OrgError::conflict(
            "This document changed while saving; reload and try again",
            None,
        ));
    }
    sync_diagram_links(tx, now, &doc.org_id, &doc.id, body)?;
    tx.execute(
        "INSERT INTO document_revisions (id, org_id, document_id, revision, title, format, body, summary, actor_type, actor_id, run_id, restored_from, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![sql::new_id(), doc.org_id, doc.id, revision, title, format.as_str(), body, summary, actor.type_str(), actor.id_str(), run_id, restored_from, sql::ts(now)],
    )
    .map_err(sql::err)?;
    let open: Vec<AnnotationThread> = {
        let mut stmt = tx
            .prepare("SELECT * FROM annotation_threads WHERE document_id = ?1 AND status = 'open'")
            .map_err(sql::err)?;
        let rows = stmt.query_map([&doc.id], row_to_thread).map_err(sql::err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
    };
    for t in open {
        let r = documents::remap(&t.anchor, body);
        // An orphaned thread keeps the last place it was seen.
        let anchor = r.anchor.unwrap_or(t.anchor);
        tx.execute(
            "UPDATE annotation_threads SET anchor_state = ?2, anchor_confidence = ?3, anchor = ?4, current_revision = ?5, updated_at = ?6 WHERE id = ?1",
            params![t.id, r.state.as_str(), r.confidence.as_str(), serde_json::to_string(&anchor).unwrap_or_default(), revision, sql::ts(now)],
        )
        .map_err(sql::err)?;
    }
    Ok(())
}

impl OrgStore {
    /// Create a task document, or save its next revision. `base_revision`
    /// must be the latest (a stale edit is a conflict, nothing is lost).
    /// Saving the same body and title again adds no revision.
    pub fn put_document(
        &self,
        actor: &Actor,
        task_id: &Id,
        input: DocumentInput,
        run_id: Option<&str>,
    ) -> Result<Document> {
        documents::check_key(&input.key)?;
        documents::check_body(&input.body)?;
        self.write(|tx, now| {
            let task = load_task(tx, task_id)?;
            let existing = tx
                .query_row(&format!("{DOC_SELECT} WHERE d.task_id = ?1 AND d.key = ?2"), params![task_id, input.key], row_to_doc)
                .optional()
                .map_err(sql::err)?;
            documents::check_base(existing.as_ref().map(|d| d.revision), input.base_revision)?;
            let title = clean(input.title.clone());
            let summary = clean(input.summary.clone());
            // A diagram stays a diagram and is only written with a valid diagram body
            // (`diagram_put`); a Markdown edit can't break one, nor turn a document into one.
            let format = input.format.or(existing.as_ref().map(|d| d.format)).unwrap_or(DocFormat::Markdown);
            match (existing.as_ref().map(|d| d.format), format) {
                (Some(DocFormat::Excalidraw), f) if f != DocFormat::Excalidraw || input.format.is_none() => {
                    return Err(OrgError::invalid(format!("`{}` is a diagram; it's changed with diagram_put, not as text", input.key)));
                }
                (Some(old), DocFormat::Excalidraw) if old != DocFormat::Excalidraw => {
                    return Err(OrgError::invalid(format!("`{}` is already a text document; draw the diagram under another key", input.key)));
                }
                _ => {}
            }
            if format == DocFormat::Excalidraw {
                org_core::diagram::read_body(&input.body)?;
            }
            let search_text = if format == DocFormat::Excalidraw {
                org_core::diagram::search_text(&input.body)
            } else {
                None
            };
            let id = match existing {
                Some(doc) => {
                    if doc.body == input.body && doc.title == title && doc.format == format {
                        return Ok(doc);
                    }
                    save_revision(tx, now, actor, &doc, title, format, &input.body, summary, run_id, None)?;
                    ledger::record(tx, now, Entry::new(&task.org_id, actor, "document.saved", "task", task_id).run_opt(run_id).details(json!({ "key": input.key, "revision": doc.revision + 1 })))?;
                    doc.id
                }
                None => {
                    let id = sql::new_id();
                    tx.execute(
                        "INSERT INTO documents (id, org_id, task_id, key, title, format, body, revision, created_by_type, created_by_id, updated_by_type, updated_by_id, created_at, updated_at, search_text)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9, ?8, ?9, ?10, ?10, ?11)",
                        params![id, task.org_id, task_id, input.key, title, format.as_str(), input.body, actor.type_str(), actor.id_str(), sql::ts(now), search_text],
                    )
                    .map_err(sql::err)?;
                    tx.execute(
                        "INSERT INTO document_revisions (id, org_id, document_id, revision, title, format, body, summary, actor_type, actor_id, run_id, created_at)
                         VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                        params![sql::new_id(), task.org_id, id, title, format.as_str(), input.body, summary, actor.type_str(), actor.id_str(), run_id, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                    sync_diagram_links(tx, now, &task.org_id, &id, &input.body)?;
                    ledger::record(tx, now, Entry::new(&task.org_id, actor, "document.created", "task", task_id).run_opt(run_id).details(json!({ "key": input.key })))?;
                    id
                }
            };
            load_doc(tx, &id)
        })
    }

    /// A task's documents, by key.
    pub fn documents(&self, task_id: &str) -> Result<Vec<Document>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!("{DOC_SELECT} WHERE d.task_id = ?1 ORDER BY d.key"))
                .map_err(sql::err)?;
            let rows = stmt.query_map([task_id], row_to_doc).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One document by id.
    pub fn document(&self, id: &str) -> Result<Document> {
        self.read(|c| load_doc(c, id))
    }

    /// A task's document by key.
    pub fn document_by_key(&self, task_id: &str, key: &str) -> Result<Document> {
        self.read(|c| {
            c.query_row(
                &format!("{DOC_SELECT} WHERE d.task_id = ?1 AND d.key = ?2"),
                params![task_id, key],
                row_to_doc,
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found(format!("Document `{key}`")))
        })
    }

    /// Every saved version, newest first.
    pub fn document_revisions(&self, document_id: &str) -> Result<Vec<DocumentRevision>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT * FROM document_revisions WHERE document_id = ?1 ORDER BY revision DESC").map_err(sql::err)?;
            let rows = stmt
                .query_map([document_id], |r| {
                    Ok(DocumentRevision {
                        id: r.get("id")?,
                        document_id: r.get("document_id")?,
                        revision: r.get("revision")?,
                        title: r.get("title")?,
                        format: sql::get_enum(r, "format", DocFormat::parse)?,
                        body: r.get("body")?,
                        summary: r.get("summary")?,
                        actor: sql::get_actor(r, "actor_type", "actor_id")?,
                        run_id: r.get("run_id")?,
                        restored_from: r.get("restored_from")?,
                        created_at: sql::get_ts(r, "created_at")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Restore an older revision (saved as a new revision; threads re-anchor to it).
    pub fn restore_document_revision(
        &self,
        actor: &Actor,
        document_id: &Id,
        revision: i64,
    ) -> Result<Document> {
        self.write(|tx, now| {
            let doc = load_doc(tx, document_id)?;
            let (title, format, body): (Option<String>, String, String) = tx
                .query_row(
                    "SELECT title, format, body FROM document_revisions WHERE document_id = ?1 AND revision = ?2",
                    params![document_id, revision],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found(format!("Revision {revision}")))?;
            let format = DocFormat::parse(&format).unwrap_or(DocFormat::Markdown);
            save_revision(tx, now, actor, &doc, title, format, &body, Some(format!("Restored revision {revision}")), None, Some(revision))?;
            ledger::record(
                tx,
                now,
                Entry::new(&doc.org_id, actor, "document.restored", "task", &doc.task_id).details(json!({ "key": doc.key, "from": revision, "revision": doc.revision + 1 })),
            )?;
            load_doc(tx, document_id)
        })
    }

    /// Start a comment thread on the quote at `[from, to)` (character offsets
    /// in the current body). `revision` must be the one the reader saw.
    #[allow(clippy::too_many_arguments)]
    pub fn create_annotation(
        &self,
        actor: &Actor,
        document_id: &Id,
        revision: i64,
        from: usize,
        to: usize,
        body: &str,
        run_id: Option<&str>,
    ) -> Result<AnnotationThread> {
        let body = body.trim();
        if body.is_empty() {
            return Err(OrgError::invalid("Write a comment"));
        }
        self.write(|tx, now| {
            let doc = load_doc(tx, document_id)?;
            if doc.revision != revision {
                return Err(OrgError::conflict(format!("The document changed (now revision {}); select the text again", doc.revision), None));
            }
            let anchor = documents::anchor_at(&doc.body, from, to)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO annotation_threads (id, org_id, task_id, document_id, original_revision, current_revision, anchor, created_by_type, created_by_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8, ?9, ?9)",
                params![id, doc.org_id, doc.task_id, doc.id, revision, serde_json::to_string(&anchor).unwrap_or_default(), actor.type_str(), actor.id_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            tx.execute(
                "INSERT INTO annotation_comments (id, org_id, thread_id, body, author_type, author_id, run_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![sql::new_id(), doc.org_id, id, body, actor.type_str(), actor.id_str(), run_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&doc.org_id, actor, "annotation.created", "task", &doc.task_id).run_opt(run_id).details(json!({ "key": doc.key, "threadId": id })),
            )?;
            load_thread(tx, &id)
        })
    }

    /// Reply on a thread (reopens it if resolved).
    pub fn reply_annotation(
        &self,
        actor: &Actor,
        thread_id: &Id,
        body: &str,
        run_id: Option<&str>,
    ) -> Result<AnnotationThread> {
        let body = body.trim();
        if body.is_empty() {
            return Err(OrgError::invalid("Write a reply"));
        }
        self.write(|tx, now| {
            let t = load_thread(tx, thread_id)?;
            let org: String = tx.query_row("SELECT org_id FROM annotation_threads WHERE id = ?1", [thread_id], |r| r.get(0)).map_err(sql::err)?;
            tx.execute(
                "INSERT INTO annotation_comments (id, org_id, thread_id, body, author_type, author_id, run_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![sql::new_id(), org, thread_id, body, actor.type_str(), actor.id_str(), run_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            tx.execute(
                "UPDATE annotation_threads SET status = 'open', resolved_by_type = NULL, resolved_by_id = NULL, resolved_at = NULL, updated_at = ?2 WHERE id = ?1",
                params![thread_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&org, actor, "annotation.replied", "task", &t.task_id).run_opt(run_id).details(json!({ "threadId": thread_id })))?;
            load_thread(tx, thread_id)
        })
    }

    /// Resolve or reopen a thread. A resolved thread stops following edits.
    pub fn set_annotation_resolved(
        &self,
        actor: &Actor,
        thread_id: &Id,
        resolved: bool,
    ) -> Result<AnnotationThread> {
        self.write(|tx, now| {
            let t = load_thread(tx, thread_id)?;
            if (t.status == ThreadStatus::Resolved) == resolved {
                return Ok(t);
            }
            let org: String = tx.query_row("SELECT org_id FROM annotation_threads WHERE id = ?1", [thread_id], |r| r.get(0)).map_err(sql::err)?;
            if resolved {
                tx.execute(
                    "UPDATE annotation_threads SET status = 'resolved', resolved_by_type = ?2, resolved_by_id = ?3, resolved_at = ?4, updated_at = ?4 WHERE id = ?1",
                    params![thread_id, actor.type_str(), actor.id_str(), sql::ts(now)],
                )
                .map_err(sql::err)?;
            } else {
                // Reopening re-anchors to the current text.
                let doc = load_doc(tx, &t.document_id)?;
                let r = documents::remap(&t.anchor, &doc.body);
                tx.execute(
                    "UPDATE annotation_threads SET status = 'open', resolved_by_type = NULL, resolved_by_id = NULL, resolved_at = NULL,
                         anchor_state = ?2, anchor_confidence = ?3, anchor = ?4, current_revision = ?5, updated_at = ?6 WHERE id = ?1",
                    params![
                        thread_id,
                        r.state.as_str(),
                        r.confidence.as_str(),
                        serde_json::to_string(&r.anchor.unwrap_or(t.anchor.clone())).unwrap_or_default(),
                        doc.revision,
                        sql::ts(now)
                    ],
                )
                .map_err(sql::err)?;
            }
            let action = if resolved { "annotation.resolved" } else { "annotation.reopened" };
            ledger::record(tx, now, Entry::new(&org, actor, action, "task", &t.task_id).details(json!({ "threadId": thread_id })))?;
            load_thread(tx, thread_id)
        })
    }

    /// The task a thread belongs to (tools check it's the run's own task).
    pub fn annotations_task(&self, thread_id: &str) -> Result<Id> {
        self.read(|c| {
            c.query_row(
                "SELECT task_id FROM annotation_threads WHERE id = ?1",
                [thread_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found("Comment thread"))
        })
    }

    /// A document's threads, open first, then newest.
    pub fn annotations(&self, document_id: &str) -> Result<Vec<AnnotationThread>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM annotation_threads WHERE document_id = ?1 ORDER BY status = 'resolved', created_at DESC")
                .map_err(sql::err)?;
            let threads: Vec<AnnotationThread> = stmt.query_map([document_id], row_to_thread).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            threads.into_iter().map(|t| with_comments(c, t)).collect()
        })
    }

    /// Store (or reuse) one content-addressed asset. The bytes are written by
    /// the engine; this row is the metadata and the `(org, sha256)` dedupe.
    pub fn put_asset(
        &self,
        org_id: &Id,
        sha256: &str,
        byte_size: u64,
        content_type: &str,
    ) -> Result<Asset> {
        if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(OrgError::invalid("An asset needs a SHA-256 hash"));
        }
        if byte_size == 0 || byte_size > documents::MAX_ATTACHMENT_BYTES {
            return Err(OrgError::invalid("That file size isn't allowed"));
        }
        if content_type.trim().is_empty() {
            return Err(OrgError::invalid("An asset needs a content type"));
        }
        self.write(|tx, now| {
            tx.execute(
                "INSERT INTO assets (id, org_id, sha256, byte_size, content_type, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(org_id, sha256) DO NOTHING",
                params![sql::new_id(), org_id, sha256, byte_size as i64, content_type, sql::ts(now)],
            )
            .map_err(sql::err)?;
            tx.query_row(
                "SELECT id, org_id, sha256, byte_size, content_type, created_at
                 FROM assets WHERE org_id = ?1 AND sha256 = ?2",
                params![org_id, sha256],
                |r| {
                    Ok(Asset {
                        id: r.get(0)?,
                        org_id: r.get(1)?,
                        sha256: r.get(2)?,
                        byte_size: r.get(3)?,
                        content_type: r.get(4)?,
                        created_at: sql::get_ts(r, "created_at")?,
                    })
                },
            )
            .map_err(sql::err)
        })
    }

    /// An asset by id, only inside its company.
    pub fn asset_in_org(&self, org_id: &Id, id: &Id) -> Result<Asset> {
        self.read(|c| {
            c.query_row(
                "SELECT id, org_id, sha256, byte_size, content_type, created_at
                 FROM assets WHERE id = ?1 AND org_id = ?2",
                params![id, org_id],
                |r| {
                    Ok(Asset {
                        id: r.get(0)?,
                        org_id: r.get(1)?,
                        sha256: r.get(2)?,
                        byte_size: r.get(3)?,
                        content_type: r.get(4)?,
                        created_at: sql::get_ts(r, "created_at")?,
                    })
                },
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found("Asset"))
        })
    }

    /// Record an attachment whose bytes the engine has stored under `sha256`.
    pub fn add_attachment(
        &self,
        actor: &Actor,
        task_id: &Id,
        file_name: &str,
        sha256: &str,
        byte_size: u64,
        run_id: Option<&str>,
    ) -> Result<Attachment> {
        documents::check_attachment(file_name, byte_size)?;
        if sha256.len() != 64 || !sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(OrgError::invalid("Bad content hash"));
        }
        self.write(|tx, now| {
            let task = load_task(tx, task_id)?;
            tx.execute(
                "INSERT INTO assets (id, org_id, sha256, byte_size, content_type, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (org_id, sha256) DO NOTHING",
                params![sql::new_id(), task.org_id, sha256, byte_size as i64, documents::content_type(file_name), sql::ts(now)],
            )
            .map_err(sql::err)?;
            let asset: String = tx
                .query_row("SELECT id FROM assets WHERE org_id = ?1 AND sha256 = ?2", params![task.org_id, sha256], |r| r.get(0))
                .map_err(sql::err)?;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO attachments (id, org_id, task_id, asset_id, file_name, created_by_type, created_by_id, run_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![id, task.org_id, task_id, asset, file_name.trim(), actor.type_str(), actor.id_str(), run_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&task.org_id, actor, "attachment.added", "task", task_id).run_opt(run_id).details(json!({ "fileName": file_name, "bytes": byte_size })))?;
            tx.query_row(&format!("{ATTACHMENT_SELECT} WHERE a.id = ?1"), [&id], row_to_attachment).map_err(sql::err)
        })
    }

    /// A task's attachments, oldest first.
    pub fn attachments(&self, task_id: &str) -> Result<Vec<Attachment>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(&format!(
                    "{ATTACHMENT_SELECT} WHERE a.task_id = ?1 ORDER BY a.created_at, a.rowid"
                ))
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([task_id], row_to_attachment)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One attachment (for preview and download).
    pub fn attachment(&self, id: &str) -> Result<Attachment> {
        self.read(|c| {
            c.query_row(
                &format!("{ATTACHMENT_SELECT} WHERE a.id = ?1"),
                [id],
                row_to_attachment,
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found("Attachment"))
        })
    }

    /// One attachment, only if it belongs to `org_id`. Use this at every
    /// boundary that accepts an attachment id from outside the store (the
    /// app, a tool): an id from another company is "not found", never served.
    pub fn attachment_in_org(&self, org_id: &str, id: &str) -> Result<Attachment> {
        self.read(|c| {
            c.query_row(
                &format!("{ATTACHMENT_SELECT} WHERE a.id = ?1 AND a.org_id = ?2"),
                params![id, org_id],
                row_to_attachment,
            )
            .optional()
            .map_err(sql::err)?
            .ok_or_else(|| OrgError::not_found("Attachment"))
        })
    }

    /// Record a work product. A `branch` product is one per task: recording it again updates it.
    #[allow(clippy::too_many_arguments)]
    pub fn add_work_product(
        &self,
        actor: &Actor,
        task_id: &Id,
        kind: WorkProductKind,
        title: &str,
        url: Option<&str>,
        summary: Option<&str>,
        metadata: Value,
        run_id: Option<&str>,
    ) -> Result<WorkProduct> {
        if kind == WorkProductKind::Link {
            documents::check_link(title, url.unwrap_or(""))?;
        } else if title.trim().is_empty() {
            return Err(OrgError::invalid("A work product needs a title"));
        }
        self.write(|tx, now| {
            let task = load_task(tx, task_id)?;
            let existing: Option<String> = if kind == WorkProductKind::Branch {
                tx.query_row("SELECT id FROM work_products WHERE task_id = ?1 AND kind = 'branch'", [task_id], |r| r.get(0)).optional().map_err(sql::err)?
            } else {
                None
            };
            let id = match existing {
                Some(id) => {
                    tx.execute(
                        "UPDATE work_products SET title = ?2, url = ?3, summary = ?4, metadata = ?5, run_id = COALESCE(?6, run_id), updated_at = ?7 WHERE id = ?1",
                        params![id, title.trim(), url, summary, metadata.to_string(), run_id, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                    id
                }
                None => {
                    let id = sql::new_id();
                    tx.execute(
                        "INSERT INTO work_products (id, org_id, task_id, kind, title, url, summary, metadata, created_by_type, created_by_id, run_id, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12)",
                        params![id, task.org_id, task_id, kind.as_str(), title.trim(), url, summary, metadata.to_string(), actor.type_str(), actor.id_str(), run_id, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                    id
                }
            };
            ledger::record(tx, now, Entry::new(&task.org_id, actor, "work_product.recorded", "task", task_id).run_opt(run_id).details(json!({ "kind": kind, "title": title, "url": url })))?;
            tx.query_row("SELECT * FROM work_products WHERE id = ?1", [&id], row_to_product).map_err(sql::err)
        })
    }

    /// A task's work products, oldest first.
    pub fn work_products(&self, task_id: &str) -> Result<Vec<WorkProduct>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT * FROM work_products WHERE task_id = ?1 ORDER BY created_at, rowid",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([task_id], row_to_product)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Diagrams that link to one record: the reverse of `customData.kiteRef`.
    pub fn diagram_links(&self, org_id: &Id, entity_type: &str, entity_id: &Id) -> Result<Vec<DiagramLink>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT l.document_id, l.element_id, l.entity_type, l.entity_id,
                            d.key, d.title, d.task_id, d.updated_at
                     FROM diagram_links l JOIN documents d ON d.id = l.document_id
                     WHERE l.org_id = ?1 AND l.entity_type = ?2 AND l.entity_id = ?3
                     ORDER BY d.updated_at DESC LIMIT 100",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(params![org_id, entity_type, entity_id], |r| {
                    Ok(DiagramLink {
                        document_id: r.get(0)?,
                        element_id: r.get(1)?,
                        entity_type: r.get(2)?,
                        entity_id: r.get(3)?,
                        key: r.get(4)?,
                        title: r.get(5)?,
                        task_id: r.get(6)?,
                        updated_at: sql::get_ts(r, "updated_at")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Store the cached SVG preview for a diagram revision. Derived data: the
    /// scene is canonical, and a save replaces the previous preview.
    pub fn put_document_preview(
        &self,
        org_id: &Id,
        document_id: &Id,
        revision: i64,
        svg: &str,
    ) -> Result<()> {
        /// Preview size cap; a diagram's SVG is normally a few KB.
        const MAX_PREVIEW: usize = 512 * 1024;
        if svg.is_empty() || svg.len() > MAX_PREVIEW {
            return Err(OrgError::invalid("The preview is empty or too large"));
        }
        self.write(|tx, now| {
            let doc = tx
                .query_row(
                    "SELECT org_id, format FROM documents WHERE id = ?1",
                    [document_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Document"))?;
            if doc.0 != *org_id {
                return Err(OrgError::not_found("Document"));
            }
            if doc.1 != "excalidraw" {
                return Err(OrgError::invalid("Only diagrams have previews"));
            }
            tx.execute(
                "INSERT INTO document_previews (document_id, org_id, revision, svg, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(document_id) DO UPDATE SET org_id = excluded.org_id,
                     revision = excluded.revision, svg = excluded.svg, created_at = excluded.created_at",
                params![document_id, org_id, revision, svg, sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(())
        })
    }

    /// A cached preview by revision; `revision <= 0` means the latest one.
    pub fn document_preview(
        &self,
        org_id: &Id,
        document_id: &Id,
        revision: i64,
    ) -> Result<Option<String>> {
        self.read(|c| {
            let svg = if revision > 0 {
                c.query_row(
                    "SELECT svg FROM document_previews WHERE document_id = ?1 AND org_id = ?2 AND revision = ?3",
                    params![document_id, org_id, revision],
                    |r| r.get::<_, String>(0),
                )
                .optional()
            } else {
                c.query_row(
                    "SELECT svg FROM document_previews WHERE document_id = ?1 AND org_id = ?2",
                    params![document_id, org_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
            }
            .map_err(sql::err)?;
            Ok(svg)
        })
    }

    /// The Artifacts library: one stack per task, newest activity first.
    pub fn artifacts(&self, q: &ArtifactQuery) -> Result<Vec<ArtifactStack>> {
        let needle = q
            .search
            .as_deref()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let want = |k: ArtifactKind| q.kind.is_none_or(|w| w == k);
        self.read(|c| {
            // (task_id, item)
            let mut items: Vec<(String, Artifact, String)> = Vec::new();
            if want(ArtifactKind::Document) {
                let mut stmt = c
                    .prepare(&format!("{DOC_SELECT} WHERE d.org_id = ?1"))
                    .map_err(sql::err)?;
                for d in stmt.query_map([&q.org_id], row_to_doc).map_err(sql::err)? {
                    let d = d.map_err(sql::err)?;
                    let threads = if d.open_threads > 0 {
                        format!(
                            " · {} open comment{}",
                            d.open_threads,
                            if d.open_threads == 1 { "" } else { "s" }
                        )
                    } else {
                        String::new()
                    };
                    let title = d.title.clone().unwrap_or_else(|| d.key.clone());
                    // A diagram is still a document (revisions, comments, ledger),
                    // but the library's media filter should call it a diagram.
                    let media = if d.format == DocFormat::Excalidraw {
                        ArtifactMedia::Diagram
                    } else {
                        ArtifactMedia::Document
                    };
                    items.push((
                        d.task_id.clone(),
                        Artifact {
                            kind: ArtifactKind::Document,
                            media,
                            id: d.id,
                            detail: format!("{} · revision {}{threads}", d.key, d.revision),
                            title,
                            updated_at: d.updated_at,
                        },
                        d.key,
                    ));
                }
            }
            if want(ArtifactKind::Attachment) {
                let mut stmt = c
                    .prepare(&format!("{ATTACHMENT_SELECT} WHERE a.org_id = ?1"))
                    .map_err(sql::err)?;
                for a in stmt
                    .query_map([&q.org_id], row_to_attachment)
                    .map_err(sql::err)?
                {
                    let a = a.map_err(sql::err)?;
                    let kb = (a.byte_size as f64 / 1024.0).ceil() as i64;
                    let size = if kb >= 1024 {
                        format!("{:.1} MB", kb as f64 / 1024.0)
                    } else {
                        format!("{kb} KB")
                    };
                    items.push((
                        a.task_id.clone(),
                        Artifact {
                            kind: ArtifactKind::Attachment,
                            media: media_of(&a.file_name, &a.content_type),
                            id: a.id,
                            title: a.file_name.clone(),
                            detail: format!("{} · {size}", a.content_type),
                            updated_at: a.created_at,
                        },
                        a.file_name,
                    ));
                }
            }
            if want(ArtifactKind::WorkProduct) {
                let mut stmt = c
                    .prepare("SELECT * FROM work_products WHERE org_id = ?1")
                    .map_err(sql::err)?;
                for w in stmt
                    .query_map([&q.org_id], row_to_product)
                    .map_err(sql::err)?
                {
                    let w = w.map_err(sql::err)?;
                    let kind = match w.kind {
                        WorkProductKind::Branch => "Branch",
                        WorkProductKind::Merge => "Merged",
                        WorkProductKind::Link => "Link",
                    };
                    let detail = match &w.summary {
                        Some(s) => format!("{kind} · {s}"),
                        None => kind.to_string(),
                    };
                    let search = format!("{} {}", w.title, w.url.clone().unwrap_or_default());
                    items.push((
                        w.task_id.clone(),
                        Artifact {
                            kind: ArtifactKind::WorkProduct,
                            media: ArtifactMedia::Link,
                            id: w.id,
                            title: w.title,
                            detail,
                            updated_at: w.updated_at,
                        },
                        search,
                    ));
                }
            }
            let mut stacks: Vec<ArtifactStack> = Vec::new();
            for (task_id, item, extra) in items {
                let pos = match stacks.iter().position(|s| s.task_id == task_id) {
                    Some(p) => p,
                    None => {
                        let t = load_task(c, &task_id)?;
                        stacks.push(ArtifactStack {
                            task_id,
                            task_identifier: t.identifier,
                            task_title: t.title,
                            items: Vec::new(),
                            updated_at: item.updated_at,
                        });
                        stacks.len() - 1
                    }
                };
                if !q.media.is_empty() && !q.media.contains(&item.media) {
                    continue;
                }
                let s = &mut stacks[pos];
                if let Some(n) = &needle {
                    let hay = format!(
                        "{} {} {} {}",
                        item.title, extra, s.task_identifier, s.task_title
                    )
                    .to_lowercase();
                    if !hay.contains(n.as_str()) {
                        continue;
                    }
                }
                s.updated_at = s.updated_at.max(item.updated_at);
                s.items.push(item);
            }
            stacks.retain(|s| !s.items.is_empty());
            for s in &mut stacks {
                s.items.sort_by_key(|i| std::cmp::Reverse(i.updated_at));
            }
            stacks.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
            Ok(stacks)
        })
    }
}
