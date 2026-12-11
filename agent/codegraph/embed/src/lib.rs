//! # codegraph-embed
//!
//! Embedding pipeline and hybrid retrieval for Kite's code graph.
//!
//! Storage is Kite's SQLite `cg_vectors` table (f32 BLOB + norm + stamp). The
//! `Embedder` trait is the pluggable model boundary: an ONNX backend can be added
//! once the packaging decision in `plan/codegraph/02-architecture.md` §13 is
//! resolved. This crate ships a deterministic hash backend for tests, offline
//! development and graph-only builds.
//!
//! **Onnx packaging is still open.** Kite currently keeps ONNX out of the app for
//! voice; linking `fastembed`/`ort` here would reverse that decision. The hash
//! backend keeps the pipeline exercised without committing to it.

use std::collections::HashMap;
use std::sync::Arc;

#[cfg(feature = "semantic")]
pub mod onnx;

use codegraph_core::{Node, NodeKind, NodeQuery};
use codegraph_store::SqliteStore;
use serde::Serialize;

/// Embedding failure.
#[derive(Debug, thiserror::Error)]
pub enum EmbedError {
    /// Store failure.
    #[error("store: {0}")]
    Store(#[from] codegraph_store::StoreError),
    /// Model failure.
    #[error("model: {0}")]
    Model(String),
    /// Not enough free memory for the model.
    #[error("only {available_mb} MB available; semantic search needs more")]
    Memory {
        /// Available MB.
        available_mb: u64,
    },
}

/// Result type.
pub type Result<T> = std::result::Result<T, EmbedError>;

/// A local embedding model.
pub trait Embedder: Send + Sync {
    /// Model name used in vector stamps.
    fn model(&self) -> &str;
    /// Vector dimensions.
    fn dim(&self) -> usize;
    /// Model + settings stamp.
    fn stamp(&self) -> String;
    /// Embed a batch of texts.
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
}

/// Deterministic hashed bag-of-words embedding.
///
/// Useful for tests and offline builds. It is not a semantic model: it shares the
/// pipeline and storage with a real backend but ranks by token overlap.
pub struct HashEmbedder {
    dim: usize,
}

impl HashEmbedder {
    /// Create a hashed embedder with the given dimensions.
    pub fn new(dim: usize) -> Self {
        Self { dim: dim.max(8) }
    }
}

impl Default for HashEmbedder {
    fn default() -> Self {
        Self::new(384)
    }
}

impl Embedder for HashEmbedder {
    fn model(&self) -> &str {
        "hash-bow"
    }

    fn dim(&self) -> usize {
        self.dim
    }

    fn stamp(&self) -> String {
        format!("hash-bow:{}d", self.dim)
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(texts
            .iter()
            .map(|text| hash_vector(text, self.dim))
            .collect())
    }
}

/// One hybrid search hit.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HybridHit {
    /// Node ID.
    pub id: String,
    /// Reciprocal-rank score.
    pub score: f32,
    /// Matched the keyword index.
    pub from_fts: bool,
    /// Matched the vector index.
    pub from_vector: bool,
}

/// What an embedding pass did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbedReport {
    /// Symbols embedded.
    pub nodes: usize,
    /// Model name.
    pub model: String,
    /// Dimensions.
    pub dim: usize,
    /// Duration in milliseconds.
    pub duration_ms: u128,
}

/// Embed every function, class and interface in a company.
pub fn embed_store(
    store: &SqliteStore,
    org_id: &str,
    embedder: &dyn Embedder,
    limit: usize,
) -> Result<EmbedReport> {
    let started = std::time::Instant::now();
    let nodes: Vec<Node> = store
        .find_nodes(org_id, &NodeQuery::default())?
        .into_iter()
        .filter(|node| {
            matches!(
                node.kind,
                NodeKind::Function | NodeKind::Class | NodeKind::Interface
            )
        })
        .take(limit)
        .collect();
    let texts: Vec<String> = nodes.iter().map(symbol_text).collect();
    let vectors = embedder.embed(&texts)?;
    if vectors.len() != nodes.len() {
        return Err(EmbedError::Model("embedding count mismatch".into()));
    }
    for (node, vector) in nodes.iter().zip(vectors) {
        store.upsert_vector(
            org_id,
            &node.id,
            embedder.model(),
            &vector,
            &embedder.stamp(),
        )?;
    }
    Ok(EmbedReport {
        nodes: nodes.len(),
        model: embedder.model().to_string(),
        dim: embedder.dim(),
        duration_ms: started.elapsed().as_millis(),
    })
}

/// Embed symbols that don't have a vector for this embedder yet, in batches.
///
/// This is what an index pass calls: unchanged files and already-embedded symbols
/// cost nothing, and a large repo is embedded in bounded batches.
pub fn embed_store_pending(
    store: &SqliteStore,
    org_id: &str,
    embedder: &dyn Embedder,
    batch: usize,
    limit: usize,
) -> Result<EmbedReport> {
    embed_store_pending_with_progress(store, org_id, embedder, batch, limit, &mut |_, _| {})
}

/// [`embed_store_pending`] with `(done, total)` progress after every batch.
pub fn embed_store_pending_with_progress(
    store: &SqliteStore,
    org_id: &str,
    embedder: &dyn Embedder,
    batch: usize,
    limit: usize,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<EmbedReport> {
    let started = std::time::Instant::now();
    let embedded = store.vector_ids(org_id, embedder.model())?;
    let pending: Vec<Node> = store
        .find_nodes(org_id, &NodeQuery::default())?
        .into_iter()
        .filter(|node| {
            matches!(
                node.kind,
                NodeKind::Function | NodeKind::Class | NodeKind::Interface
            ) && !embedded.contains(&node.id)
        })
        .take(limit)
        .collect();
    let total = pending.len();
    progress(0, total);
    let mut done = 0usize;
    for chunk in pending.chunks(batch.max(1)) {
        let texts: Vec<String> = chunk.iter().map(symbol_text).collect();
        let vectors = embedder.embed(&texts)?;
        if vectors.len() != chunk.len() {
            return Err(EmbedError::Model("embedding count mismatch".into()));
        }
        for (node, vector) in chunk.iter().zip(vectors) {
            store.upsert_vector(
                org_id,
                &node.id,
                embedder.model(),
                &vector,
                &embedder.stamp(),
            )?;
            done += 1;
        }
        progress(done, total);
    }
    Ok(EmbedReport {
        nodes: done,
        model: embedder.model().to_string(),
        dim: embedder.dim(),
        duration_ms: started.elapsed().as_millis(),
    })
}

/// Hybrid BM25 + vector search with reciprocal-rank fusion.
pub fn hybrid_search(
    store: &SqliteStore,
    org_id: &str,
    query: &str,
    embedder: &dyn Embedder,
    limit: usize,
) -> Result<Vec<HybridHit>> {
    let fts = store.search_fts(org_id, query, limit.max(20))?;
    let vector_query = embedder.embed(&[query.to_string()])?;
    let vectors =
        store.search_vectors(org_id, embedder.model(), &vector_query[0], limit.max(20))?;
    let mut merged: HashMap<String, HybridHit> = HashMap::new();
    for (rank, hit) in fts.into_iter().enumerate() {
        let entry = merged.entry(hit.id.clone()).or_insert(HybridHit {
            id: hit.id,
            score: 0.0,
            from_fts: false,
            from_vector: false,
        });
        entry.score += 1.0 / (60.0 + rank as f32 + 1.0);
        entry.from_fts = true;
    }
    for (rank, hit) in vectors.into_iter().enumerate() {
        let entry = merged.entry(hit.id.clone()).or_insert(HybridHit {
            id: hit.id,
            score: 0.0,
            from_fts: false,
            from_vector: false,
        });
        entry.score += 1.0 / (60.0 + rank as f32 + 1.0);
        entry.from_vector = true;
    }
    let mut out: Vec<HybridHit> = merged.into_values().collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(limit);
    Ok(out)
}

/// Text embedded for a symbol.
pub fn symbol_text(node: &Node) -> String {
    let mut text = node.name.clone();
    if let Some(signature) = &node.signature {
        text.push(' ');
        text.push_str(signature);
    }
    if let Some(doc) = &node.doc {
        text.push(' ');
        text.push_str(doc);
    }
    for (key, value) in &node.props {
        if let Some(value) = value.as_str() {
            text.push(' ');
            text.push_str(key);
            text.push(' ');
            text.push_str(value);
        }
    }
    text
}

fn hash_vector(text: &str, dim: usize) -> Vec<f32> {
    let mut vector = vec![0.0f32; dim];
    let mut tokens = 0usize;
    for token in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if token.is_empty() {
            continue;
        }
        tokens += 1;
        let mut hash: u64 = 0xcbf29ce484222325;
        for byte in token.to_ascii_lowercase().bytes() {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        vector[(hash as usize) % dim] += 1.0;
    }
    if tokens == 0 {
        vector[0] = 1.0;
        return vector;
    }
    let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 0.0 {
        for value in &mut vector {
            *value /= norm;
        }
    }
    vector
}

/// A shared embedder handle.
pub type EmbedderRef = Arc<dyn Embedder>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_embeddings_are_deterministic_and_normalised() {
        let embedder = HashEmbedder::new(16);
        let a = embedder.embed(&["getUserById".into()]).unwrap();
        let b = embedder.embed(&["getUserById".into()]).unwrap();
        assert_eq!(a, b);
        let norm = a[0].iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-4);
    }
}
