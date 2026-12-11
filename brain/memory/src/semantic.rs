//! Distilled facts — "this is true (in this context)". Never written
//! directly by the chat thread; these get pulled out of episodic memory
//! by the extraction step and land here through `reconcile`, which is the
//! part of this crate that actually handles the interference problem we
//! spent a while reasoning about: what happens when a new fact contradicts
//! an old one.
//!
//! Short version of the design: a fact lives in a "slot" (subject +
//! predicate, e.g. `("user", "primary_database")`). When something new
//! shows up for a slot that's already occupied, there are three
//! possibilities — it's the same thing being said again (reinforce), it's
//! a correction of a plain mistake (overwrite), or it's a real change over
//! time (fork: old fact becomes historical, new fact becomes current).
//! Only that third case gets the bitemporal treatment — a correction has
//! no future value, so there's nothing worth archiving.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::decay::Decay;
use crate::Context;

/// Why a candidate fact conflicts with whatever's currently active in its
/// slot. Only matters when there IS a conflict — `reconcile` ignores this
/// entirely when the slot was empty.
///
/// This is domain vocabulary, not an LLM concept — it lives here so
/// `reconcile` can be tested and used without anything knowing what an
/// LLM even is. Something upstream (an extraction pipeline, a manual
/// entry, whatever) is responsible for deciding which one applies before
/// it ever reaches this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    /// The old value was just wrong - "no I meant X, not Y". No point
    /// archiving a mistake.
    Correction,
    /// The old value used to be true and has genuinely changed since -
    /// "I switched to X", "since joining Y". Worth keeping as history.
    Evolution,
}

/// The contract for "here's a fact someone wants remembered." This is the
/// one thing anything outside this crate needs to produce in order to
/// feed `reconcile` — doesn't matter if it came from an LLM extraction
/// pass, a hardcoded test, or a future manual "remember this" command.
/// Memory doesn't know or care where it came from.
#[derive(Debug, Clone)]
pub struct CandidateFact {
    pub subject: String,
    pub predicate: String,
    pub value: String,
    pub context: Context,
    pub importance: f64,
    pub change_kind: ChangeKind,
}

/// A fact is either the current answer for its slot, or it's been
/// superseded and now just lives on as history — still reachable, just
/// no longer what current-state questions should surface.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum FactStatus {
    Active,
    Superseded { at: DateTime<Utc> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fact {
    pub id: Uuid,

    /// Who/what this is about. Usually "user" for a personal assistant,
    /// but leaving it as a plain string means it isn't hardcoded to that —
    /// could be a project, a company, whatever comes up.
    pub subject: String,

    /// The "slot" this fact fills, e.g. "primary_database",
    /// "uses_editor". `(subject, predicate)` together is the key we use
    /// to detect conflicts — two facts in the same slot are talking about
    /// the same question, and one of them being newer is what triggers
    /// reconciliation.
    pub predicate: String,

    pub value: String,

    /// The situation this fact was true in — "at Acme Corp", "during the
    /// redis-study project" — or `None` if it's not situational. This is
    /// what a superseded fact keeps, so "what db did I use before" is
    /// still answerable after the current answer has changed.
    pub context: Context,

    /// 0..1-ish, how much this matters. Set at extraction time (see
    /// `extraction.rs`), used as the starting strength for decay and as a
    /// tiebreaker in retrieval later.
    pub importance: f64,

    pub decay: Decay,
    pub status: FactStatus,

    /// If this fact was superseded, what replaced it. Lets you walk
    /// forward from an old fact to whatever's current, not just backward.
    pub superseded_by: Option<Uuid>,
}

impl Fact {
    fn new(candidate: CandidateFact) -> Self {
        // Importance doubles as the starting strength — a fact the model
        // flagged as more important starts out more durable. Tau starts
        // modest (a few days) and grows every time it's reinforced.
        let tau_hours = 24.0 * 3.0;
        Self {
            id: Uuid::new_v4(),
            subject: candidate.subject,
            predicate: candidate.predicate,
            value: candidate.value,
            context: candidate.context,
            importance: candidate.importance,
            decay: Decay::new(candidate.importance.clamp(0.05, 1.0), tau_hours),
            status: FactStatus::Active,
            superseded_by: None,
        }
    }
}

/// What `reconcile` decided to do with a freshly extracted fact. The
/// pipeline is the thing that actually applies these against a store —
/// this function just makes the decision, so it's trivially unit
/// testable without any storage or LLM involved.
#[derive(Debug)]
pub enum FactUpdate {
    /// Nothing was sitting in this slot — just add it.
    New(Fact),

    /// Same value already active in this slot — don't duplicate, just
    /// reinforce the existing row (caller looks it up by id and bumps
    /// its `Decay`).
    Reinforced(Uuid),

    /// The old value was simply wrong ("no I meant X"). No archival
    /// value in keeping it around — overwrite in place.
    Corrected { replaced: Uuid, new: Fact },

    /// The old value was true in a past context and has genuinely
    /// changed. The old fact gets superseded (forked into history, its
    /// own decay clock going forward) and the new one becomes active.
    Evolved { superseded: Uuid, new: Fact },
}

/// The core interference-handling decision. Given a candidate fact and
/// whatever's currently active in that slot (if anything), decide what
/// should happen. This is the entire "contract" a caller needs to drive —
/// build a `CandidateFact`, optionally look up what's active in that slot
/// via `SemanticStore::active_in_slot`, call this, act on the result.
pub fn reconcile(candidate: CandidateFact, existing: Option<Fact>) -> FactUpdate {
    match existing {
        None => FactUpdate::New(Fact::new(candidate)),

        Some(current) if current.value == candidate.value => {
            // Same fact being restated - this is reinforcement, not news.
            FactUpdate::Reinforced(current.id)
        }

        Some(current) => match candidate.change_kind {
            ChangeKind::Correction => FactUpdate::Corrected {
                replaced: current.id,
                new: Fact::new(candidate),
            },
            ChangeKind::Evolution => FactUpdate::Evolved {
                superseded: current.id,
                new: Fact::new(candidate),
            },
        },
    }
}

/// Storage port for semantic memory.
#[async_trait]
pub trait SemanticStore: Send + Sync {
    async fn insert(&self, fact: Fact) -> anyhow::Result<()>;

    /// The currently-active fact for a slot, if one exists. This is what
    /// `reconcile` needs before it can decide new/reinforce/correct/evolve.
    async fn active_in_slot(&self, subject: &str, predicate: &str) -> anyhow::Result<Option<Fact>>;

    async fn get(&self, id: Uuid) -> anyhow::Result<Option<Fact>>;

    /// Flip an old fact to `Superseded` and point it at whatever replaced
    /// it. The old fact is NOT deleted — it keeps existing with its own
    /// decay clock, just no longer eligible for current-state answers.
    async fn supersede(&self, old_id: Uuid, new_id: Uuid) -> anyhow::Result<()>;

    /// Overwrite a fact's decay after reinforcement (or after a plain
    /// `Corrected` overwrite, if the caller chooses to keep the same row).
    async fn save_decay(&self, id: Uuid, decay: Decay) -> anyhow::Result<()>;

    /// Cue-based lookup. `only_active = true` is what a normal "what's
    /// true right now" question should use; flip it off for explicitly
    /// historical questions ("what did I use before") so superseded facts
    /// become eligible again.
    ///
    /// NOTE: the `query` matching here is a dumb substring stub, not real
    /// embeddings — good enough to prove the abstraction and to unit test
    /// the threshold-gating idea, not good enough to ship. Swap this out
    /// once there's a real vector store to lean on.
    async fn search(&self, query: &str, only_active: bool) -> anyhow::Result<Vec<Fact>>;

    async fn all(&self) -> anyhow::Result<Vec<Fact>>;
}

pub struct InMemorySemanticStore {
    facts: tokio::sync::Mutex<Vec<Fact>>,
}

impl Default for InMemorySemanticStore {
    fn default() -> Self {
        Self {
            facts: tokio::sync::Mutex::new(Vec::new()),
        }
    }
}

impl InMemorySemanticStore {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Very rough stand-in for real semantic similarity: word-overlap between
/// the query and "subject predicate value context". This is only here so
/// `search` and the decay threshold gate have something to chew on before
/// a real embedding store exists.
fn crude_similarity(query: &str, fact: &Fact) -> f64 {
    let hay = format!(
        "{} {} {} {}",
        fact.subject,
        fact.predicate,
        fact.value,
        fact.context.clone().unwrap_or_default()
    )
    .to_lowercase();
    let hay_words: std::collections::HashSet<&str> = hay.split_whitespace().collect();

    let query_lower = query.to_lowercase();
    let query_words: Vec<&str> = query_lower.split_whitespace().collect();
    if query_words.is_empty() {
        return 0.0;
    }

    let hits = query_words.iter().filter(|w| hay_words.contains(*w)).count();
    hits as f64 / query_words.len() as f64
}

#[async_trait]
impl SemanticStore for InMemorySemanticStore {
    async fn insert(&self, fact: Fact) -> anyhow::Result<()> {
        self.facts.lock().await.push(fact);
        Ok(())
    }

    async fn active_in_slot(&self, subject: &str, predicate: &str) -> anyhow::Result<Option<Fact>> {
        Ok(self
            .facts
            .lock()
            .await
            .iter()
            .find(|f| f.subject == subject && f.predicate == predicate && f.status == FactStatus::Active)
            .cloned())
    }

    async fn get(&self, id: Uuid) -> anyhow::Result<Option<Fact>> {
        Ok(self.facts.lock().await.iter().find(|f| f.id == id).cloned())
    }

    async fn supersede(&self, old_id: Uuid, new_id: Uuid) -> anyhow::Result<()> {
        let mut guard = self.facts.lock().await;
        if let Some(f) = guard.iter_mut().find(|f| f.id == old_id) {
            f.status = FactStatus::Superseded { at: Utc::now() };
            f.superseded_by = Some(new_id);
        }
        Ok(())
    }

    async fn save_decay(&self, id: Uuid, decay: Decay) -> anyhow::Result<()> {
        let mut guard = self.facts.lock().await;
        if let Some(f) = guard.iter_mut().find(|f| f.id == id) {
            f.decay = decay;
        }
        Ok(())
    }

    async fn search(&self, query: &str, only_active: bool) -> anyhow::Result<Vec<Fact>> {
        const THRESHOLD: f64 = 0.15;
        let guard = self.facts.lock().await;
        let mut hits: Vec<(f64, Fact)> = guard
            .iter()
            .filter(|f| !only_active || f.status == FactStatus::Active)
            .filter_map(|f| {
                let sim = crude_similarity(query, f);
                if crate::decay::clears_threshold(sim, &f.decay, THRESHOLD) {
                    Some((sim * f.decay.strength_now(), f.clone()))
                } else {
                    None
                }
            })
            .collect();
        hits.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        Ok(hits.into_iter().map(|(_, f)| f).collect())
    }

    async fn all(&self) -> anyhow::Result<Vec<Fact>> {
        Ok(self.facts.lock().await.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(subject: &str, predicate: &str, value: &str, change_kind: ChangeKind) -> CandidateFact {
        CandidateFact {
            subject: subject.to_string(),
            predicate: predicate.to_string(),
            value: value.to_string(),
            context: None,
            importance: 0.6,
            change_kind,
        }
    }

    #[test]
    fn empty_slot_creates_a_new_fact() {
        let update = reconcile(candidate("user", "db", "redis", ChangeKind::Evolution), None);
        assert!(matches!(update, FactUpdate::New(_)));
    }

    #[test]
    fn same_value_again_just_reinforces() {
        let existing = Fact::new(candidate("user", "db", "redis", ChangeKind::Evolution));
        let existing_id = existing.id;
        let update = reconcile(candidate("user", "db", "redis", ChangeKind::Evolution), Some(existing));
        match update {
            FactUpdate::Reinforced(id) => assert_eq!(id, existing_id),
            other => panic!("expected Reinforced, got {other:?}"),
        }
    }

    #[test]
    fn correction_overwrites_without_archiving() {
        let existing = Fact::new(candidate("user", "db", "mongo", ChangeKind::Evolution));
        let existing_id = existing.id;
        let update = reconcile(candidate("user", "db", "redis", ChangeKind::Correction), Some(existing));
        match update {
            FactUpdate::Corrected { replaced, new } => {
                assert_eq!(replaced, existing_id);
                assert_eq!(new.value, "redis");
            }
            other => panic!("expected Corrected, got {other:?}"),
        }
    }

    #[test]
    fn evolution_forks_into_history_instead_of_overwriting() {
        let existing = Fact::new(candidate("user", "db", "postgres", ChangeKind::Evolution));
        let existing_id = existing.id;
        let update = reconcile(candidate("user", "db", "redis", ChangeKind::Evolution), Some(existing));
        match update {
            FactUpdate::Evolved { superseded, new } => {
                assert_eq!(superseded, existing_id);
                assert_eq!(new.value, "redis");
            }
            other => panic!("expected Evolved, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn superseded_facts_are_excluded_from_active_only_search() {
        let store = InMemorySemanticStore::new();
        let old = Fact::new(candidate("user", "db", "postgres", ChangeKind::Evolution));
        let old_id = old.id;
        let new = Fact::new(candidate("user", "db", "redis", ChangeKind::Evolution));
        let new_id = new.id;
        store.insert(old).await.unwrap();
        store.insert(new).await.unwrap();
        store.supersede(old_id, new_id).await.unwrap();

        let active_only = store.search("db", true).await.unwrap();
        assert!(active_only.iter().all(|f| f.status == FactStatus::Active));
        assert!(active_only.iter().any(|f| f.id == new_id));

        let including_history = store.search("db", false).await.unwrap();
        assert!(including_history.iter().any(|f| f.id == old_id), "history should still be reachable when explicitly asked for");
    }
}
