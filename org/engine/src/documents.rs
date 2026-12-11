//! Documents and artifacts in the engine (`documents-artifacts/*`): the
//! parts that touch files or need events. Storage and rules are
//! `org_store::documents` / `org_core::documents`.
//!
//! - **Attachments** ([`Engine::attach_file`], [`Engine::attach_bytes`]): the
//!   file is hashed (SHA-256) and copied to `<assets dir>/<hash>` once, however
//!   many times it's attached. Previews are text (first 256 KB) or an image data
//!   URL (up to 5 MB); saving copies the stored file to where the Board chooses.
//!   Bytes that never came from disk (a pasted screenshot) go through the same
//!   checks and storage.
//! - **Work products** are recorded as results arrive: the task's branch with
//!   its change size when it goes to review (`Engine::record_branch`), the
//!   merge commit when the Board accepts it.
//! - **Prompt materials** ([`Engine::materials`]): a task's documents (with
//!   open comment counts) and attachments (with their stored paths, which
//!   agents may read) for the run's context.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use org_core::diagram::{DiagramSpec, EdgeSpec, Layout, NodeKind, NodeSpec, Verb};

use base64::Engine as _;
use org_core::documents::{check_canvas_image, DocFormat, WorkProductKind};
use org_core::rich::{file_blocks, media_of, split_blocks, ArtifactMedia, RichBlock};
use org_core::{Actor, Id, OrgError, Result};
use org_store::documents::{AnnotationThread, Attachment, Document, DocumentInput};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::ports::DiffStat;
use crate::{Engine, OrgEvent};

/// Largest text preview, in bytes.
const TEXT_PREVIEW: u64 = 256 * 1024;
/// Largest image preview, in bytes.
const IMAGE_PREVIEW: u64 = 5 * 1024 * 1024;

/// What the attachment viewer shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Preview {
    /// The text (cut at 256 KB when `truncated`).
    Text { text: String, truncated: bool },
    /// An image as a data URL.
    Image { data_url: String },
    /// A PDF as a data URL.
    Pdf { data_url: String },
    /// A video as a data URL.
    Video { data_url: String },
    /// A table, chart, diagram or Markdown file, parsed and ready to draw.
    Rich { blocks: Vec<RichBlock> },
    /// Not previewable; `reason` says why (download it instead).
    None { reason: String },
}

fn io(e: std::io::Error) -> OrgError {
    OrgError::invalid(e.to_string())
}

/// An agent-drawn diagram, ready for the viewer and the Canvas.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramScene {
    /// The task document holding it.
    pub document_id: Id,
    /// Its document key, e.g. `architecture`.
    pub key: String,
    /// The spec's title.
    pub title: String,
    /// The document revision drawn.
    pub revision: i64,
    /// How many boxes.
    pub nodes: usize,
    /// How many arrows.
    pub edges: usize,
    /// The diagram drawn as a whole SVG document (`org_core::svg::render`),
    /// ready for an `<img>`. A v1 body (no stored scene) is compiled from its spec.
    pub svg: String,
    /// `A → B (verb); …` for headers and prompts.
    pub outline: String,
    /// True when the last revision came from the Canvas, so the spec is stale.
    pub edited_by_board: bool,
    /// Images whose asset is gone; the rest of the diagram still opens.
    pub missing_files: usize,
}

impl Engine {
    fn assets_dir(&self) -> Result<&Path> {
        self.config
            .assets_dir
            .as_deref()
            .ok_or_else(|| OrgError::invalid("Attachments aren't set up in this build"))
    }

    /// Where an attachment's bytes are stored.
    pub fn attachment_path(&self, attachment_id: &Id) -> Result<PathBuf> {
        let a = self.store.attachment(attachment_id)?;
        Ok(self.assets_dir()?.join(&a.sha256))
    }

    /// Attach a file to a task: hash it, store it once, record it.
    pub fn attach_file(
        &self,
        actor: &Actor,
        task_id: &Id,
        path: &Path,
        run_id: Option<&str>,
    ) -> Result<Attachment> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| OrgError::invalid("Pick a file"))?
            .to_string();
        let meta = std::fs::metadata(path).map_err(io)?;
        if !meta.is_file() {
            return Err(OrgError::invalid(format!("{name} isn't a file")));
        }
        org_core::documents::check_attachment(&name, meta.len())?;
        let sha = self.store_asset(path)?;
        let a = self
            .store
            .add_attachment(actor, task_id, &name, &sha, meta.len(), run_id)?;
        self.emit(OrgEvent::Task(task_id.clone()));
        Ok(a)
    }

    /// Attach bytes that never came from a file on disk (a screenshot pasted
    /// from the clipboard): checked like a picked file, hashed, stored once and
    /// recorded under `file_name`. The Board can then preview, save or hand it
    /// to an agent exactly like a file attachment.
    pub fn attach_bytes(
        &self,
        actor: &Actor,
        task_id: &Id,
        file_name: &str,
        bytes: &[u8],
        run_id: Option<&str>,
    ) -> Result<Attachment> {
        let name = file_name.trim();
        org_core::documents::check_attachment(name, bytes.len() as u64)?;
        let sha = self.store_asset_bytes(bytes)?;
        let a =
            self.store
                .add_attachment(actor, task_id, name, &sha, bytes.len() as u64, run_id)?;
        self.emit(OrgEvent::Task(task_id.clone()));
        Ok(a)
    }

    /// Copy a file into the assets folder under its SHA-256 (once, however
    /// often it's stored) and return the hash. Used by attachments and the logo.
    pub(crate) fn store_asset(&self, path: &Path) -> Result<String> {
        let dir = self.assets_dir()?.to_path_buf();
        let mut file = std::fs::File::open(path).map_err(io)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buf).map_err(io)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let sha: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        std::fs::create_dir_all(&dir).map_err(io)?;
        let target = dir.join(&sha);
        if !target.exists() {
            // Copy to a temp name first so a crash never leaves a half file under the hash.
            let tmp = dir.join(format!("{sha}.part"));
            std::fs::copy(path, &tmp).map_err(io)?;
            std::fs::rename(&tmp, &target).map_err(io)?;
        }
        Ok(sha)
    }

    /// Store bytes that aren't a file on disk under their SHA-256, once, and
    /// return the hash. Same storage and crash safety as [`Engine::store_asset`].
    fn store_asset_bytes(&self, bytes: &[u8]) -> Result<String> {
        let dir = self.assets_dir()?.to_path_buf();
        let sha: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        std::fs::create_dir_all(&dir).map_err(io)?;
        let target = dir.join(&sha);
        if !target.exists() {
            let tmp = dir.join(format!("{sha}.part"));
            std::fs::write(&tmp, bytes).map_err(io)?;
            std::fs::rename(&tmp, &target).map_err(io)?;
        }
        Ok(sha)
    }

    /// Store one image pasted into a Canvas diagram. Returns the asset row;
    /// the scene body only keeps `{fileId: {mimeType, assetId}}`.
    pub fn put_canvas_image(
        &self,
        org_id: &Id,
        data_url: &str,
    ) -> Result<org_store::documents::Asset> {
        let rest = data_url
            .strip_prefix("data:")
            .ok_or_else(|| OrgError::invalid("That isn't a data URL"))?;
        let (meta, payload) = rest
            .split_once(',')
            .ok_or_else(|| OrgError::invalid("That isn't a data URL"))?;
        if !meta.split(';').any(|part| part.eq_ignore_ascii_case("base64")) {
            return Err(OrgError::invalid("A canvas image must be base64 data"));
        }
        let mime = meta.split(';').next().unwrap_or("");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload)
            .map_err(|_| OrgError::invalid("That image data isn't valid base64"))?;
        let kind = check_canvas_image(mime, bytes.len() as u64)?;
        let sha = self.store_asset_bytes(&bytes)?;
        self.store.put_asset(org_id, &sha, bytes.len() as u64, kind)
    }

    /// An asset as a `data:` URL for Excalidraw's `files` map.
    pub fn asset_data_url(&self, org_id: &Id, asset_id: &Id) -> Result<String> {
        let asset = self.store.asset_in_org(org_id, asset_id)?;
        let bytes = std::fs::read(self.assets_dir()?.join(&asset.sha256)).map_err(io)?;
        Ok(format!(
            "data:{};base64,{}",
            asset.content_type,
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ))
    }

    /// Change a company's name, description or settings, and tell the screens.
    pub fn update_org(
        &self,
        actor: &Actor,
        org_id: &Id,
        patch: org_store::orgs::OrgPatch,
    ) -> Result<org_core::Org> {
        let org = self.store.update_org(actor, org_id, patch)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(org)
    }

    /// Archive or restore a company (`companies/archive`). Data is
    /// kept; while archived nothing new starts (no queued work, routines skip,
    /// channels and flows wait), and archiving stops the runs in flight.
    /// Agents aren't paused, so restoring
    /// needs no undo: work is picked back up on the next tick.
    pub async fn set_org_archived(
        &self,
        actor: &Actor,
        org_id: &Id,
        archived: bool,
    ) -> Result<org_core::Org> {
        let org = self.store.set_org_archived(actor, org_id, archived)?;
        if archived {
            for a in self.store.agents(org_id)? {
                self.stop_live_runs(&a.id).await?;
            }
        } else {
            self.poke();
        }
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(org)
    }

    /// Set the company logo from an image file (PNG, JPEG, WebP or GIF, up to
    /// 1 MB; `org_core::documents::check_logo`), or clear it with `None`.
    pub fn set_org_logo(
        &self,
        actor: &Actor,
        org_id: &Id,
        path: Option<&Path>,
    ) -> Result<Option<String>> {
        match path {
            None => self.store.set_org_logo(actor, org_id, None)?,
            Some(path) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| OrgError::invalid("Pick an image"))?;
                let meta = std::fs::metadata(path).map_err(io)?;
                let kind = org_core::documents::check_logo(name, meta.len())?;
                let sha = self.store_asset(path)?;
                self.store.set_org_logo(actor, org_id, Some((&sha, kind)))?;
            }
        }
        self.emit(OrgEvent::Org(org_id.clone()));
        self.org_logo_url(org_id)
    }

    /// The company logo as a `data:` URL ready for an `<img>`, or `None`.
    pub fn org_logo_url(&self, org_id: &Id) -> Result<Option<String>> {
        let Some((sha, kind)) = self.store.org_logo(org_id)? else {
            return Ok(None);
        };
        let Ok(bytes) = std::fs::read(self.assets_dir()?.join(&sha)) else {
            return Ok(None);
        };
        Ok(Some(format!(
            "data:{kind};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )))
    }

    /// A diagram document ready to draw: its SVG (images inlined from the
    /// company's assets), counts and outline. Refuses a text document.
    pub fn diagram_scene(&self, org_id: &Id, document_id: &Id) -> Result<DiagramScene> {
        let doc = self.store.document(document_id)?;
        if doc.org_id != *org_id {
            // An id alone is not permission to read another company's scene.
            return Err(OrgError::not_found("Document"));
        }
        if doc.format != org_core::documents::DocFormat::Excalidraw {
            return Err(OrgError::invalid("This document isn't a diagram"));
        }
        let body = org_core::diagram::read_body(&doc.body)?;
        let outline = org_core::diagram::outline_for(&body);
        let (nodes, edges) = org_core::diagram::counts(&body);
        let edited_by_board = !body.origin.spec_current;
        let (elements, compact_files) = match &body.scene {
            Some(scene) => (scene.elements.clone(), scene.files.clone()),
            // v1 stored only skeletons: compile the spec it kept.
            None => (org_core::diagram::scene(&body.spec), serde_json::json!({})),
        };
        let mut files = serde_json::Map::new();
        let mut missing_files = 0;
        if let Some(map) = compact_files.as_object() {
            for (file_id, entry) in map {
                let Some(asset_id) = entry.get("assetId").and_then(serde_json::Value::as_str) else {
                    missing_files += 1;
                    continue;
                };
                match self.asset_data_url(org_id, &asset_id.to_string()) {
                    Ok(data_url) => {
                        files.insert(
                            file_id.clone(),
                            serde_json::json!({
                                "id": file_id,
                                "mimeType": entry.get("mimeType").cloned().unwrap_or_else(|| serde_json::json!("image/png")),
                                "dataURL": data_url,
                                "assetId": asset_id,
                                "created": 0
                            }),
                        );
                    }
                    Err(_) => missing_files += 1,
                }
            }
        }
        Ok(DiagramScene {
            document_id: doc.id,
            key: doc.key,
            title: body.spec.title.clone(),
            revision: doc.revision,
            nodes,
            edges,
            svg: org_core::svg::render(&elements, &serde_json::Value::Object(files)),
            outline,
            edited_by_board,
            missing_files,
        })
    }

    /// Save a Board-edited scene as the next revision of a diagram document.
    /// The spec is kept as provenance but marked stale, so an agent reading it
    /// is told to replace the spec instead of trusting the old one.
    pub fn put_diagram_scene(
        &self,
        actor: &Actor,
        org_id: &Id,
        document_id: &Id,
        base_revision: Option<i64>,
        elements: Vec<serde_json::Value>,
        app_state: serde_json::Value,
        files: serde_json::Value,
        summary: Option<String>,
    ) -> Result<Document> {
        let doc = self.store.document(document_id)?;
        if doc.org_id != *org_id {
            return Err(OrgError::not_found("Document"));
        }
        if doc.format != org_core::documents::DocFormat::Excalidraw {
            return Err(OrgError::invalid("This document isn't a diagram"));
        }
        let current = org_core::diagram::read_body(&doc.body)?;
        // Only this company's image assets, and the stored MIME type wins.
        let mut clean = serde_json::Map::new();
        if let Some(map) = files.as_object() {
            for (file_id, entry) in map {
                let asset_id = entry
                    .get("assetId")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| OrgError::invalid("A diagram image is missing its stored asset"))?;
                let asset = self.store.asset_in_org(org_id, &asset_id.to_string())?;
                if !asset.content_type.starts_with("image/") {
                    return Err(OrgError::invalid("That asset is not an image"));
                }
                clean.insert(
                    file_id.clone(),
                    serde_json::json!({ "mimeType": asset.content_type, "assetId": asset.id }),
                );
            }
        } else {
            return Err(OrgError::invalid("A diagram's files must be an object"));
        }
        let body = org_core::diagram::scene_body(
            &current.spec,
            elements,
            app_state,
            serde_json::Value::Object(clean),
            "board",
            false,
        )?;
        let input = DocumentInput {
            key: doc.key.clone(),
            title: doc.title.clone(),
            format: Some(org_core::documents::DocFormat::Excalidraw),
            body,
            base_revision: base_revision.or(Some(doc.revision)),
            summary: Some(summary.unwrap_or_else(|| "Edited in Canvas".into())),
        };
        let saved = self.store.put_document(actor, &doc.task_id, input, None)?;
        self.emit(OrgEvent::Task(doc.task_id));
        Ok(saved)
    }

    /// Generate (or refresh) a task's dependency map as a diagram document.
    ///
    /// The picture is the task and its descendants, plus every blocker edge
    /// whose two ends are both in that tree. It is a snapshot on the `dependencies`
    /// key, not live: the Board clicks again to refresh it.
    pub fn dependency_map(
        &self,
        actor: &Actor,
        org_id: &Id,
        task_id: &Id,
        summary: Option<String>,
    ) -> Result<Document> {
        let root = self.store.task(task_id)?;
        if root.org_id != *org_id {
            return Err(OrgError::not_found("Task"));
        }
        let all = self.store.task_tree(task_id)?;
        let mut keep: HashSet<Id> = HashSet::new();
        keep.insert(root.id.clone());
        for task in &all {
            if keep.len() >= 60 {
                break;
            }
            keep.insert(task.id.clone());
        }
        let mut node_id: std::collections::HashMap<Id, String> = std::collections::HashMap::new();
        for task in all.iter().filter(|t| keep.contains(&t.id)) {
            node_id.insert(task.id.clone(), format!("t{}", task.number));
        }
        let nodes: Vec<NodeSpec> = all
            .into_iter()
            .filter(|t| keep.contains(&t.id))
            .map(|t| NodeSpec {
                id: format!("t{}", t.number),
                label: format!("{} · {}", t.identifier, t.title)
                    .chars()
                    .take(80)
                    .collect(),
                kind: match t.status {
                    org_core::TaskStatus::Done => NodeKind::Note,
                    org_core::TaskStatus::Blocked => NodeKind::Queue,
                    org_core::TaskStatus::Cancelled => NodeKind::External,
                    _ => NodeKind::Task,
                },
                tech: Some(t.status.as_str().replace('_', " ")),
                target: None,
                group: None,
            })
            .collect();
        let edges: Vec<EdgeSpec> = self
            .store
            .blockers_in_tree(task_id)?
            .into_iter()
            .filter_map(|(blocked, blocker)| {
                Some(EdgeSpec {
                    from: node_id.get(&blocker)?.clone(),
                    to: node_id.get(&blocked)?.clone(),
                    verb: Verb::Watches,
                    label: Some("blocks".into()),
                })
            })
            .collect();
        let spec = DiagramSpec {
            title: format!("Dependencies — {}", root.identifier)
                .chars()
                .take(80)
                .collect(),
            layout: Layout::Lr,
            nodes,
            edges,
        };
        let body = org_core::diagram::scene_body(
            &spec,
            org_core::diagram::scene(&spec),
            json!({ "viewBackgroundColor": "#ffffff", "gridSize": null }),
            json!({}),
            "generated",
            true,
        )?;
        let existing = self.store.document_by_key(task_id, "dependencies").ok();
        let input = DocumentInput {
            key: "dependencies".into(),
            title: Some(spec.title.clone()),
            format: Some(DocFormat::Excalidraw),
            body,
            base_revision: existing.as_ref().map(|d| d.revision),
            summary: Some(summary.unwrap_or_else(|| "Dependency snapshot".into())),
        };
        let saved = self.store.put_document(actor, task_id, input, None)?;
        self.emit(OrgEvent::Task(task_id.clone()));
        Ok(saved)
    }

    /// Diagrams that link to one record (reverse of `customData.kiteRef`).
    pub fn diagram_links(
        &self,
        org_id: &Id,
        entity_type: &str,
        entity_id: &Id,
    ) -> Result<Vec<org_store::documents::DiagramLink>> {
        self.store.diagram_links(org_id, entity_type, entity_id)
    }

    /// A diagram document's picture as SVG, drawn in Rust from its latest
    /// revision (`revision` is accepted for older callers and ignored); `None`
    /// for a text document. Nothing is cached: drawing takes milliseconds.
    pub fn document_preview(
        &self,
        org_id: &Id,
        document_id: &Id,
        _revision: i64,
    ) -> Result<Option<String>> {
        let doc = self.store.document(document_id)?;
        if doc.org_id != *org_id {
            return Err(OrgError::not_found("Document"));
        }
        if doc.format != org_core::documents::DocFormat::Excalidraw {
            return Ok(None);
        }
        Ok(Some(self.diagram_scene(org_id, document_id)?.svg))
    }

    /// A document as Markdown and rich blocks, ready to draw.
    pub fn document_blocks(&self, document_id: &Id) -> Result<Vec<RichBlock>> {
        Ok(split_blocks(&self.store.document(document_id)?.body))
    }

    /// Preview an attachment by what it is, or say why not. A PDF has to really be one:
    /// its name alone doesn't get it drawn.
    pub fn attachment_preview(&self, attachment_id: &Id) -> Result<Preview> {
        let a = self.store.attachment(attachment_id)?;
        self.attachment_preview_of(&a)
    }

    /// Preview an attachment, only if it belongs to `org_id`. The app and any
    /// outside caller use this so an id from another company is not found.
    pub fn attachment_preview_in_org(&self, org_id: &Id, attachment_id: &Id) -> Result<Preview> {
        let a = self.store.attachment_in_org(org_id, attachment_id)?;
        self.attachment_preview_of(&a)
    }

    fn attachment_preview_of(&self, a: &Attachment) -> Result<Preview> {
        let path = self.assets_dir()?.join(&a.sha256);
        let media = media_of(&a.file_name, &a.content_type);
        if matches!(media, ArtifactMedia::Pdf | ArtifactMedia::Video) {
            let bytes = std::fs::read(&path).map_err(io)?;
            if media == ArtifactMedia::Pdf && !bytes.starts_with(b"%PDF-") {
                return Ok(Preview::None {
                    reason: "This file is named .pdf, but it isn't a PDF".into(),
                });
            }
            let data_url = format!(
                "data:{};base64,{}",
                a.content_type,
                base64::engine::general_purpose::STANDARD.encode(bytes)
            );
            return Ok(if media == ArtifactMedia::Pdf {
                Preview::Pdf { data_url }
            } else {
                Preview::Video { data_url }
            });
        }
        if a.content_type.starts_with("image/") && a.content_type != "image/svg+xml" {
            if a.byte_size as u64 > IMAGE_PREVIEW {
                return Ok(Preview::None {
                    reason: "This image is too large to preview".into(),
                });
            }
            let bytes = std::fs::read(&path).map_err(io)?;
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            return Ok(Preview::Image {
                data_url: format!("data:{};base64,{b64}", a.content_type),
            });
        }
        let texty = a.content_type.starts_with("text/")
            || a.content_type == "application/json"
            || a.content_type == "image/svg+xml";
        if !texty {
            return Ok(Preview::None {
                reason: format!("{} files can't be previewed", a.content_type),
            });
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .map_err(io)?
            .take(TEXT_PREVIEW)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let truncated = a.byte_size as u64 > TEXT_PREVIEW;
        if let Some(blocks) = file_blocks(&a.file_name, &a.content_type, &text, truncated) {
            return Ok(Preview::Rich { blocks });
        }
        Ok(Preview::Text { text, truncated })
    }

    /// Copy an attachment to `dest` (the Board's Save as).
    pub fn save_attachment(&self, attachment_id: &Id, dest: &Path) -> Result<()> {
        std::fs::copy(self.attachment_path(attachment_id)?, dest).map_err(io)?;
        Ok(())
    }

    /// Copy an attachment to `dest`, only if it belongs to `org_id`.
    pub fn save_attachment_in_org(
        &self,
        org_id: &Id,
        attachment_id: &Id,
        dest: &Path,
    ) -> Result<()> {
        let a = self.store.attachment_in_org(org_id, attachment_id)?;
        std::fs::copy(self.assets_dir()?.join(&a.sha256), dest).map_err(io)?;
        Ok(())
    }

    /// Upload a Markdown file as a versioned task document. Other files stay
    /// attachments (use [`Engine::attach_file`]). A duplicate filename gets a
    /// suffixed key rather than overwriting the original.
    pub fn upload_document(
        &self,
        actor: &Actor,
        task_id: &Id,
        path: &Path,
        run_id: Option<&str>,
    ) -> Result<Document> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| OrgError::invalid("Pick a Markdown file"))?
            .to_string();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(ext.as_str(), "md" | "markdown") {
            return Err(OrgError::invalid(
                "Only Markdown files become documents; attach other files instead",
            ));
        }
        let meta = std::fs::metadata(path).map_err(io)?;
        if !meta.is_file() || meta.len() > 512 * 1024 {
            return Err(OrgError::invalid(
                "A document upload is a Markdown file up to 512 KB",
            ));
        }
        let body = std::fs::read_to_string(path)
            .map_err(|e| OrgError::invalid(format!("Couldn't read {name}: {e}")))?;
        let base = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(&name);
        let mut key: String = base
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .chars()
            .take(40)
            .collect();
        if key.is_empty() {
            key = "document".into();
        }
        let taken: Vec<String> = self
            .store
            .documents(task_id)?
            .into_iter()
            .map(|d| d.key)
            .collect();
        let mut unique = key.clone();
        let mut n = 2;
        while taken.iter().any(|k| k == &unique) {
            unique = format!("{key}-{n}");
            n += 1;
        }
        self.put_document(
            actor,
            task_id,
            DocumentInput {
                key: unique,
                title: Some(name),
                format: Some(DocFormat::Markdown),
                body,
                base_revision: None,
                summary: Some("Uploaded".into()),
            },
            run_id,
        )
    }

    /// Create or save a task document (stale edits are refused).
    pub fn put_document(
        &self,
        actor: &Actor,
        task_id: &Id,
        input: DocumentInput,
        run_id: Option<&str>,
    ) -> Result<Document> {
        let d = self.store.put_document(actor, task_id, input, run_id)?;
        self.emit(OrgEvent::Task(task_id.clone()));
        Ok(d)
    }

    /// Restore a document revision (as a new one).
    pub fn restore_document_revision(
        &self,
        actor: &Actor,
        document_id: &Id,
        revision: i64,
    ) -> Result<Document> {
        let d = self
            .store
            .restore_document_revision(actor, document_id, revision)?;
        self.emit(OrgEvent::Task(d.task_id.clone()));
        Ok(d)
    }

    /// Start a comment thread on a quote.
    pub fn create_annotation(
        &self,
        actor: &Actor,
        document_id: &Id,
        revision: i64,
        from: usize,
        to: usize,
        body: &str,
    ) -> Result<AnnotationThread> {
        let t = self
            .store
            .create_annotation(actor, document_id, revision, from, to, body, None)?;
        self.emit(OrgEvent::Task(t.task_id.clone()));
        Ok(t)
    }

    /// Reply on a thread.
    pub fn reply_annotation(
        &self,
        actor: &Actor,
        thread_id: &Id,
        body: &str,
    ) -> Result<AnnotationThread> {
        let t = self.store.reply_annotation(actor, thread_id, body, None)?;
        self.emit(OrgEvent::Task(t.task_id.clone()));
        Ok(t)
    }

    /// Resolve or reopen a thread.
    pub fn set_annotation_resolved(
        &self,
        actor: &Actor,
        thread_id: &Id,
        resolved: bool,
    ) -> Result<AnnotationThread> {
        let t = self
            .store
            .set_annotation_resolved(actor, thread_id, resolved)?;
        self.emit(OrgEvent::Task(t.task_id.clone()));
        Ok(t)
    }

    /// Record (or update) the task branch's work product from its diff.
    pub(crate) fn record_branch(
        &self,
        task_id: &Id,
        ident: &str,
        diff: &DiffStat,
        run_id: Option<&str>,
    ) {
        let summary = format!(
            "{} file{}, +{} −{}",
            diff.files_changed,
            if diff.files_changed == 1 { "" } else { "s" },
            diff.insertions,
            diff.deletions
        );
        let meta = json!({ "files": diff.files_changed, "insertions": diff.insertions, "deletions": diff.deletions });
        if let Err(e) = self.store.add_work_product(
            &Actor::System,
            task_id,
            WorkProductKind::Branch,
            &format!("{ident} changes"),
            None,
            Some(&summary),
            meta,
            run_id,
        ) {
            tracing::warn!(target: "kite::org", "couldn't record the branch of {ident}: {e}");
        }
    }

    /// Record a merge commit as a work product.
    pub(crate) fn record_merge(&self, actor: &Actor, task_id: &Id, branch: &str, commit: &str) {
        let short = &commit[..commit.len().min(10)];
        let meta = json!({ "branch": branch, "commit": commit });
        if let Err(e) = self.store.add_work_product(
            actor,
            task_id,
            WorkProductKind::Merge,
            &format!("Merged {branch}"),
            None,
            Some(short),
            meta,
            None,
        ) {
            tracing::warn!(target: "kite::org", "couldn't record the merge of {branch}: {e}");
        }
    }

    /// The task's documents and attachments, as a prompt section (`None` when there are none).
    pub fn materials(&self, task_id: &Id) -> Result<Option<String>> {
        let docs = self.store.documents(task_id)?;
        let files = self.store.attachments(task_id)?;
        if docs.is_empty() && files.is_empty() {
            return Ok(None);
        }
        let mut out = Vec::new();
        let mut outlined = 0;
        for d in &docs {
            let comments = if d.open_threads > 0 {
                format!(
                    ", {} open comment thread{}",
                    d.open_threads,
                    if d.open_threads == 1 { "" } else { "s" }
                )
            } else {
                String::new()
            };
            let (what, tool) = if d.format == org_core::documents::DocFormat::Excalidraw {
                ("Diagram", "diagram_get")
            } else {
                ("Document", "document_get")
            };
            out.push(format!(
                "- {what} `{}`{} (revision {}{comments}) — read it with {tool}",
                d.key,
                d.title
                    .as_ref()
                    .map(|t| format!(" “{t}”"))
                    .unwrap_or_default(),
                d.revision
            ));
            // A bounded outline makes the picture visible without a tool call.
            // Three diagrams is enough context; the rest are one `diagram_get`
            // away, and this block is part of every prompt.
            if d.format == org_core::documents::DocFormat::Excalidraw && outlined < 3 {
                outlined += 1;
                if let Ok(body) = org_core::diagram::read_body(&d.body) {
                    let text = org_core::diagram::outline_for(&body);
                    if !text.is_empty() {
                        out.push(format!("  Outline: {text}"));
                    }
                }
            }
        }
        let dir = self.config.assets_dir.as_deref();
        for a in &files {
            match dir {
                Some(dir) => out.push(format!(
                    "- Attached file {} ({}): {}",
                    a.file_name,
                    a.content_type,
                    dir.join(&a.sha256).display()
                )),
                None => out.push(format!(
                    "- Attached file {} ({})",
                    a.file_name, a.content_type
                )),
            }
        }
        Ok(Some(out.join("\n")))
    }
}
