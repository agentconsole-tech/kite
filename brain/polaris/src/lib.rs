//! # polaris
//!
//! Just the client. Opens a local PolarisDB vector collection and can
//! insert/search vectors - that's it. Same deal as `sqlite`: get the
//! plumbing working and proven against the real crate first, decide how
//! it plugs into `memory::SemanticStore` later.
//!
//! ## why this exists alongside sqlite instead of replacing it
//!
//! Semantic memory's whole retrieval story (see `memory::decay` and the
//! `crude_similarity` stub in `memory::semantic`) is "does this cue
//! resemble that fact enough to clear a threshold" - that's a nearest-
//! neighbor problem, not a lookup-by-id problem. SQLite can technically
//! fake it with a table scan and a hand-rolled distance function, but
//! that's the wrong tool once there are more than a few hundred facts.
//! PolarisDB is a real embedded vector index (brute-force for small
//! collections, HNSW once it's worth it) that does this natively, still
//! runs 100% local with no server to stand up, same as SQLite.
//!
//! Episodic and procedural memory stay on `sqlite` - they're exact-match,
//! ordered, relational data, a vector index would be the wrong tool
//! there. Two databases, each doing the one thing it's actually good at.
//!
//! ## re-exports
//!
//! `Payload`, `SearchResult`, and `DistanceMetric` are just re-exported
//! straight from the `polarisdb` crate rather than wrapped - this client
//! doesn't have an opinion about what a "fact" looks like yet, so there's
//! nothing to gain by inventing a parallel DTO for them this early.

use std::path::Path;

use polarisdb::{Collection, CollectionConfig};

pub use polarisdb::{DistanceMetric, Payload, SearchResult};

pub struct PolarisClient {
    collection: Collection,
    dimension: usize,
}

impl PolarisClient {
    /// Opens (or creates) a collection on disk sized for `dimension`-long
    /// vectors, using cosine distance - the standard choice for text
    /// embeddings, which is what semantic facts will eventually be
    /// embedded as.
    pub fn open(path: impl AsRef<Path>, dimension: usize) -> anyhow::Result<Self> {
        let config = CollectionConfig::new(dimension, DistanceMetric::Cosine);
        let collection = Collection::open_or_create(path.as_ref(), config).map_err(|e| {
            anyhow::anyhow!("couldn't open PolarisDB collection at {}: {e:?}", path.as_ref().display())
        })?;
        Ok(Self { collection, dimension })
    }

    /// Inserts (or overwrites, if `id` already exists) a vector + its
    /// payload. Caller picks the id - see `memory::Fact::id` (a `Uuid`)
    /// for why the future real wiring will need some id scheme, since
    /// PolarisDB wants a plain `u64`, not a `Uuid`, and that mapping
    /// isn't decided yet either. Not this crate's problem today.
    pub fn insert(&self, id: u64, vector: Vec<f32>, payload: Payload) -> anyhow::Result<()> {
        self.check_dimension(&vector)?;
        self.collection
            .insert(id, vector, payload)
            .map_err(|e| anyhow::anyhow!("PolarisDB insert failed: {e:?}"))
    }

    /// Nearest-`k` search, no metadata filter. Whoever wires this into
    /// semantic memory's retrieval is the one who decides how a raw
    /// cosine distance here relates to the `similarity` half of
    /// `memory::decay::clears_threshold` - this just returns what
    /// PolarisDB hands back.
    pub fn search(&self, query: &[f32], k: usize) -> anyhow::Result<Vec<SearchResult>> {
        self.check_dimension(query)?;
        Ok(self.collection.search(query, k, None))
    }

    /// Flushes to disk. Call this after a batch of inserts if you care
    /// about them surviving an unclean shutdown before the next natural
    /// checkpoint.
    pub fn flush(&self) -> anyhow::Result<()> {
        self.collection.flush().map_err(|e| anyhow::anyhow!("PolarisDB flush failed: {e:?}"))
    }

    pub fn len(&self) -> usize {
        self.collection.len()
    }

    pub fn is_empty(&self) -> bool {
        self.collection.is_empty()
    }

    fn check_dimension(&self, v: &[f32]) -> anyhow::Result<()> {
        if v.len() != self.dimension {
            anyhow::bail!("expected a {}-dim vector, got {}", self.dimension, v.len());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_collection_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("polaris-client-test-{}-{}", std::process::id(), name));
        std::fs::create_dir_all(&dir).ok();
        dir.join("collection")
    }

    #[test]
    fn nearest_neighbor_search_actually_finds_the_nearest_neighbor() {
        let path = temp_collection_path("nn");
        let client = PolarisClient::open(&path, 4).unwrap();

        client.insert(1, vec![1.0, 0.0, 0.0, 0.0], Payload::new().with_field("label", "a")).unwrap();
        client.insert(2, vec![0.0, 1.0, 0.0, 0.0], Payload::new().with_field("label", "b")).unwrap();
        client.insert(3, vec![0.0, 0.0, 1.0, 0.0], Payload::new().with_field("label", "c")).unwrap();
        client.flush().unwrap();

        // closest in direction to "a", not an exact match
        let hits = client.search(&[0.9, 0.1, 0.0, 0.0], 1).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, 1);
        assert_eq!(hits[0].payload.as_ref().and_then(|p| p.get_str("label")), Some("a"));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn wrong_sized_vector_is_a_clean_error_not_a_panic() {
        let path = temp_collection_path("dim-mismatch");
        let client = PolarisClient::open(&path, 4).unwrap();
        let err = client.insert(1, vec![1.0, 0.0], Payload::new()).unwrap_err();
        assert!(err.to_string().contains("4-dim"));
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
