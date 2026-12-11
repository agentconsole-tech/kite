//! The raw log. One row per chat turn, no judgment calls made here — that
//! happens later, off the hot path, in `pipeline.rs`. This is deliberately
//! the dumbest module in the crate: append, read, and a "consolidated"
//! flag so the scheduler knows what it's already chewed on.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EpisodeRole {
    User,
    Assistant,
}

/// One turn of conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Episode {
    pub id: Uuid,
    pub role: EpisodeRole,
    pub content: String,
    pub created_at: DateTime<Utc>,

    /// Has the scheduler already turned this into semantic/procedural
    /// memory (or decided there was nothing worth keeping)? The pipeline
    /// flips this once it's processed a batch, so the next run only looks
    /// at what's new instead of replaying the whole history every time.
    pub consolidated: bool,
}

impl Episode {
    pub fn new(role: EpisodeRole, content: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            role,
            content: content.into(),
            created_at: Utc::now(),
            consolidated: false,
        }
    }
}

/// Storage port for episodic memory. Deliberately tiny — this is the hot
/// path, it shouldn't need to do anything clever. A real implementation
/// later (sqlite, whatever gets picked) just needs to satisfy this.
#[async_trait]
pub trait EpisodicStore: Send + Sync {
    async fn append(&self, episode: Episode) -> anyhow::Result<()>;

    /// Everything the scheduler hasn't looked at yet. This is the
    /// "checkpoint read" from the pipeline design — a real store would
    /// index on `consolidated = false` rather than scanning everything.
    async fn unconsolidated(&self) -> anyhow::Result<Vec<Episode>>;

    /// Scheduler calls this after it's extracted what it needs from a
    /// batch, so those episodes don't get reprocessed next run.
    async fn mark_consolidated(&self, ids: &[Uuid]) -> anyhow::Result<()>;

    /// Mostly for debugging / building working memory's "recent turns"
    /// slice. Returns everything, oldest first.
    async fn all(&self) -> anyhow::Result<Vec<Episode>>;
}

/// Plain in-memory episodic store. Good enough to develop and test the
/// abstract logic against; not meant to survive a restart. Swap for a
/// real backing store later without anything above this needing to change.
#[derive(Default)]
pub struct InMemoryEpisodicStore {
    episodes: tokio::sync::Mutex<Vec<Episode>>,
}

impl InMemoryEpisodicStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl EpisodicStore for InMemoryEpisodicStore {
    async fn append(&self, episode: Episode) -> anyhow::Result<()> {
        self.episodes.lock().await.push(episode);
        Ok(())
    }

    async fn unconsolidated(&self) -> anyhow::Result<Vec<Episode>> {
        Ok(self
            .episodes
            .lock()
            .await
            .iter()
            .filter(|e| !e.consolidated)
            .cloned()
            .collect())
    }

    async fn mark_consolidated(&self, ids: &[Uuid]) -> anyhow::Result<()> {
        let mut guard = self.episodes.lock().await;
        for e in guard.iter_mut() {
            if ids.contains(&e.id) {
                e.consolidated = true;
            }
        }
        Ok(())
    }

    async fn all(&self) -> anyhow::Result<Vec<Episode>> {
        Ok(self.episodes.lock().await.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unconsolidated_shrinks_after_marking() {
        let store = InMemoryEpisodicStore::new();
        let a = Episode::new(EpisodeRole::User, "hello");
        let b = Episode::new(EpisodeRole::Assistant, "hi there");
        let a_id = a.id;
        store.append(a).await.unwrap();
        store.append(b).await.unwrap();

        assert_eq!(store.unconsolidated().await.unwrap().len(), 2);
        store.mark_consolidated(&[a_id]).await.unwrap();
        assert_eq!(store.unconsolidated().await.unwrap().len(), 1);
        assert_eq!(store.all().await.unwrap().len(), 2, "nothing gets deleted, just flagged");
    }
}
