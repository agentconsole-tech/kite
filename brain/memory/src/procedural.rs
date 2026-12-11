//! Noticed patterns — "this is how things tend to go", not "this is true".
//! The difference from semantic memory matters: a fact can be extracted
//! from a single sentence ("I use Redis"), but a pattern like "studies in
//! ~45 minute blocks" can't be seen from one session, it only shows up
//! after the same shape repeats. So this module stays intentionally
//! simple for now — it records raw observations with a repeat count, and
//! leaves real clustering ("these five observations are actually the same
//! pattern") as future work once there's a real store to mine history
//! from. Don't over-build this before there's real data to look at.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::decay::Decay;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pattern {
    pub id: Uuid,

    /// Plain-language description, e.g. "studies in ~45 min focus blocks
    /// with 10 min breaks". Kept as free text on purpose — patterns are
    /// fuzzier than facts and forcing them into subject/predicate/value
    /// this early would just lose information.
    pub description: String,

    pub decay: Decay,

    /// How many separate episodes contributed to noticing this. A pattern
    /// seen once is barely a pattern — this is what should eventually
    /// gate whether it's confident enough to actually use.
    pub observations: u32,
}

impl Pattern {
    pub fn new(description: impl Into<String>) -> Self {
        // Patterns start weaker and with a longer tau than facts - a habit
        // is slower to form and, once formed, slower to fade than a
        // one-off fact. Importance grows with repeat observation instead
        // of being assigned up front.
        Self {
            id: Uuid::new_v4(),
            description: description.into(),
            decay: Decay::new(0.3, 24.0 * 7.0),
            observations: 1,
        }
    }
}

#[async_trait]
pub trait ProceduralStore: Send + Sync {
    async fn insert(&self, pattern: Pattern) -> anyhow::Result<()>;

    /// Find an existing pattern whose description is close enough that a
    /// new observation should reinforce it instead of creating a
    /// near-duplicate. Same crude-substring caveat as semantic search —
    /// good enough for now, a real implementation wants embeddings.
    async fn find_similar(&self, description: &str) -> anyhow::Result<Option<Pattern>>;

    async fn reinforce(&self, id: Uuid) -> anyhow::Result<()>;

    async fn all(&self) -> anyhow::Result<Vec<Pattern>>;
}

pub struct InMemoryProceduralStore {
    patterns: tokio::sync::Mutex<Vec<Pattern>>,
}

impl Default for InMemoryProceduralStore {
    fn default() -> Self {
        Self {
            patterns: tokio::sync::Mutex::new(Vec::new()),
        }
    }
}

impl InMemoryProceduralStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl ProceduralStore for InMemoryProceduralStore {
    async fn insert(&self, pattern: Pattern) -> anyhow::Result<()> {
        self.patterns.lock().await.push(pattern);
        Ok(())
    }

    async fn find_similar(&self, description: &str) -> anyhow::Result<Option<Pattern>> {
        let needle = description.to_lowercase();
        let needle_words: std::collections::HashSet<&str> = needle.split_whitespace().collect();
        if needle_words.is_empty() {
            return Ok(None);
        }

        let guard = self.patterns.lock().await;
        Ok(guard
            .iter()
            .filter_map(|p| {
                let hay = p.description.to_lowercase();
                let hay_words: std::collections::HashSet<&str> = hay.split_whitespace().collect();
                let overlap = needle_words.intersection(&hay_words).count();
                let ratio = overlap as f64 / needle_words.len() as f64;
                (ratio > 0.5).then_some((ratio, p))
            })
            .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap())
            .map(|(_, p)| p.clone()))
    }

    async fn reinforce(&self, id: Uuid) -> anyhow::Result<()> {
        let mut guard = self.patterns.lock().await;
        if let Some(p) = guard.iter_mut().find(|p| p.id == id) {
            p.observations += 1;
            // a repeated observation is itself a recall event - same
            // spacing-effect reinforcement as any other memory.
            p.decay.reinforce(0.15, 0.25);
        }
        Ok(())
    }

    async fn all(&self) -> anyhow::Result<Vec<Pattern>> {
        Ok(self.patterns.lock().await.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn repeated_observation_reinforces_instead_of_duplicating() {
        let store = InMemoryProceduralStore::new();
        store
            .insert(Pattern::new("studies in 45 min blocks with 10 min breaks"))
            .await
            .unwrap();

        let found = store
            .find_similar("studies in 45 min blocks with a short break")
            .await
            .unwrap();
        assert!(found.is_some(), "should recognize this as the same pattern");

        let p = found.unwrap();
        store.reinforce(p.id).await.unwrap();
        let all = store.all().await.unwrap();
        assert_eq!(all.len(), 1, "no duplicate pattern created");
        assert_eq!(all[0].observations, 2);
    }
}
