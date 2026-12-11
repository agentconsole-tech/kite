//! The scheduler's job — the cold path from the design chat. This is
//! meant to be invoked independently of the live chat thread: on a timer,
//! after the thread goes idle, nightly, whatever. Nothing in here is
//! fast, and that's fine, because nothing in here runs on the hot path.
//! The chat thread itself never calls into this crate.

use memory::{
    reconcile, EpisodicStore, FactStatus, FactUpdate, Goal, GoalStatus, GoalStore, Pattern, ProceduralStore,
    SemanticStore,
};
use serde::Serialize;
use uuid::Uuid;

use crate::extraction;

#[derive(Debug, Default, Serialize)]
pub struct ConsolidationReport {
    pub episodes_processed: usize,
    pub new_facts: usize,
    pub reinforced_facts: usize,
    pub corrected_facts: usize,
    pub evolved_facts: usize,
    pub patterns_touched: usize,
    /// Goals first seen in this batch.
    pub goals_created: usize,
    /// Existing goals this batch mentioned (warmed, advanced, finished or dropped).
    pub goals_updated: usize,
}

/// Bundles the three `memory` stores + an `llm::LlmClient` together for
/// one consolidation run. Borrowed, not owned — the caller decides the
/// lifetime of the stores; this is just the logic that operates on them.
/// Notice the field types: this struct is the concrete proof that
/// `pipeline` is the seam — nothing in `memory` or `llm` themselves
/// references the other.
pub struct MemoryPipeline<'a> {
    pub episodic: &'a dyn EpisodicStore,
    pub semantic: &'a dyn SemanticStore,
    pub procedural: &'a dyn ProceduralStore,
    pub llm: &'a dyn llm::LlmClient,
    /// Where extracted goals go. `None` = goals in the conversation are
    /// ignored (the extraction still returns them).
    pub goals: Option<&'a dyn GoalStore>,
}

/// Goals extracted from chat belong to the user.
const GOAL_SUBJECT: &str = "user";

impl<'a> MemoryPipeline<'a> {
    pub fn new(
        episodic: &'a dyn EpisodicStore,
        semantic: &'a dyn SemanticStore,
        procedural: &'a dyn ProceduralStore,
        llm: &'a dyn llm::LlmClient,
    ) -> Self {
        Self { episodic, semantic, procedural, llm, goals: None }
    }

    /// Also learn goals from the conversation into `goals`: new ones are
    /// created, mentions of existing ones (matched by title, ignoring case
    /// and spacing) warm their momentum and record progress, completion or
    /// abandonment.
    pub fn with_goals(mut self, goals: &'a dyn GoalStore) -> Self {
        self.goals = Some(goals);
        self
    }

    /// One full scheduler tick — the "sleep consolidation" pass. Safe to
    /// call repeatedly / on a loop; if nothing's new since the last
    /// checkpoint it's a cheap no-op (no LLM call happens).
    pub async fn run_once(&self) -> anyhow::Result<ConsolidationReport> {
        let mut report = ConsolidationReport::default();

        // stage 1: checkpoint read - only what the scheduler hasn't
        // already chewed on.
        let batch = self.episodic.unconsolidated().await?;
        if batch.is_empty() {
            return Ok(report);
        }
        report.episodes_processed = batch.len();

        // stage 2: extraction - the one expensive LLM call in this whole
        // pass. Everything after this is bookkeeping. This is the only
        // line in the whole pipeline that touches both `memory`-shaped
        // input (the batch of episodes) and an `llm::LlmClient`.
        let known_goals = match self.goals {
            Some(goals) => goals.active(GOAL_SUBJECT).await?.into_iter().map(|g| g.title).collect(),
            None => Vec::new(),
        };
        let extracted = extraction::extract_with_goals(self.llm, &batch, &known_goals).await?;

        // stage 3: reconciliation - this is the interference-handling
        // logic from `memory::semantic`, applied one candidate at a time.
        // Note the adapter call (`into_candidate`) right at the boundary —
        // after that, everything is pure `memory` domain logic.
        for candidate in extracted.facts {
            let candidate = candidate.into_candidate();
            let existing = self
                .semantic
                .active_in_slot(&candidate.subject, &candidate.predicate)
                .await?;

            match reconcile(candidate, existing) {
                FactUpdate::New(fact) => {
                    self.semantic.insert(fact).await?;
                    report.new_facts += 1;
                }
                FactUpdate::Reinforced(id) => {
                    if let Some(mut fact) = self.semantic.get(id).await? {
                        // recalled == reinforced, same as any other memory.
                        fact.decay.reinforce(0.2, 0.2);
                        self.semantic.save_decay(id, fact.decay).await?;
                    }
                    report.reinforced_facts += 1;
                }
                FactUpdate::Corrected { replaced, new } => {
                    // just a wrong guess - no archival value, but we still
                    // route it through `supersede` rather than a hard
                    // delete, so nothing about this pass is destructive.
                    // cleanup (find_forgettable) is the only thing allowed
                    // to actually remove data, and only much later.
                    let new_id = new.id;
                    self.semantic.insert(new).await?;
                    self.semantic.supersede(replaced, new_id).await?;
                    report.corrected_facts += 1;
                }
                FactUpdate::Evolved { superseded, new } => {
                    // real change over time - old fact forks into history
                    // with its own decay clock, new fact becomes current.
                    let new_id = new.id;
                    self.semantic.insert(new).await?;
                    self.semantic.supersede(superseded, new_id).await?;
                    report.evolved_facts += 1;
                }
            }
        }

        // stage 4: procedural - fold raw observations in, reinforcing
        // anything that looks like a repeat instead of piling up near-
        // duplicates. Real clustering across many episodes is future
        // work — see memory::procedural for why this stays simple for now.
        for observation in extracted.pattern_observations {
            match self.procedural.find_similar(&observation).await? {
                Some(existing) => self.procedural.reinforce(existing.id).await?,
                None => self.procedural.insert(Pattern::new(observation)).await?,
            }
            report.patterns_touched += 1;
        }

        // stage 4b: goals - only when a goal store was given.
        if let Some(goals) = self.goals {
            for extracted_goal in extracted.goals {
                match apply_goal(goals, extracted_goal).await? {
                    GoalChange::Created => report.goals_created += 1,
                    GoalChange::Updated => report.goals_updated += 1,
                    GoalChange::Ignored => {}
                }
            }
        }

        // stage 5: advance the checkpoint so this batch doesn't get
        // reprocessed on the next tick.
        let ids: Vec<Uuid> = batch.iter().map(|e| e.id).collect();
        self.episodic.mark_consolidated(&ids).await?;

        Ok(report)
    }

    /// The decay/cleanup sweep — deliberately separate from `run_once`
    /// (see `memory::decay` / the design chat about this): retrieval
    /// already makes weak memories hard to reach via `clears_threshold`,
    /// so this isn't what makes something "forgotten" day to day. This is
    /// the rarer, coarser pass that decides what's dead enough to
    /// actually reclaim — compress into a summary, or drop outright.
    ///
    /// Only superseded (historical) facts are candidates — an *active*
    /// fact never gets swept just for being weak, since "weak but still
    /// the current answer" is a real state (a low-importance fact nobody's
    /// mentioned again yet), not a stale one.
    ///
    /// This intentionally only *reports* what's forgettable right now
    /// rather than deleting anything itself — actually compressing/
    /// archiving wants a real store behind it (sqlite, whatever gets
    /// picked later), so the destructive half of this is future work.
    pub async fn find_forgettable(&self, floor: f64) -> anyhow::Result<Vec<Uuid>> {
        let facts = self.semantic.all().await?;
        Ok(facts
            .into_iter()
            .filter(|f| f.status != FactStatus::Active && f.decay.strength_now() < floor)
            .map(|f| f.id)
            .collect())
    }
}

enum GoalChange {
    Created,
    Updated,
    Ignored,
}

/// Lowercased, whitespace-collapsed title: how two mentions of the same
/// goal are matched.
fn goal_key(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// `YYYY-MM-DD` → the end of that day, UTC. Anything else → `None`.
fn parse_deadline(raw: Option<&str>) -> Option<chrono::DateTime<chrono::Utc>> {
    let date = chrono::NaiveDate::parse_from_str(raw?.trim(), "%Y-%m-%d").ok()?;
    Some(date.and_hms_opt(23, 59, 59)?.and_utc())
}

/// Folds one extracted goal into the store. A mention of an active goal
/// is a touch: momentum warms (via `record_progress`, even at 0 progress,
/// since talking about it is the signal it hasn't gone cold), and
/// done/dropped close it. A new goal is created unless it arrived already
/// done or dropped — there's nothing to follow up on.
async fn apply_goal(goals: &dyn GoalStore, extracted: extraction::ExtractedGoal) -> anyhow::Result<GoalChange> {
    let key = goal_key(&extracted.title);
    if key.is_empty() {
        return Ok(GoalChange::Ignored);
    }
    let deadline = parse_deadline(extracted.deadline.as_deref());
    let progress = extracted.progress.clamp(0.0, 1.0);
    let existing = goals.active(GOAL_SUBJECT).await?.into_iter().find(|g| goal_key(&g.title) == key);

    match existing {
        Some(mut goal) => {
            if extracted.dropped {
                goal.status = GoalStatus::Abandoned;
            } else if extracted.done {
                goal.record_progress(1.0);
            } else {
                goal.record_progress(progress);
            }
            if goal.deadline.is_none() {
                goal.deadline = deadline;
            }
            goals.save(goal).await?;
            Ok(GoalChange::Updated)
        }
        None if extracted.done || extracted.dropped => Ok(GoalChange::Ignored),
        None => {
            let mut goal = Goal::new(GOAL_SUBJECT, extracted.title.trim(), extracted.importance, deadline, None);
            goal.progress = progress.min(0.99);
            goals.insert(goal).await?;
            Ok(GoalChange::Created)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use memory::{Episode, EpisodeRole, InMemoryEpisodicStore, InMemoryProceduralStore, InMemorySemanticStore};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fake model that just returns a canned response, so these tests
    /// don't need a real agent CLI. Counts calls too, to prove an
    /// empty batch really does skip the LLM entirely. This also doubles
    /// as a demonstration that `llm::LlmClient` is a real, swappable
    /// contract — this is a second implementation of it, defined entirely
    /// outside the `llm` crate.
    struct FakeLlm {
        response: String,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl llm::LlmClient for FakeLlm {
        async fn chat(&self, _messages: &[llm::ChatMessage]) -> anyhow::Result<String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.response.clone())
        }
    }

    #[tokio::test]
    async fn empty_batch_skips_the_llm_entirely() {
        let episodic = InMemoryEpisodicStore::new();
        let semantic = InMemorySemanticStore::new();
        let procedural = InMemoryProceduralStore::new();
        let llm = FakeLlm { response: "{}".into(), calls: AtomicUsize::new(0) };

        let pipeline = MemoryPipeline::new(&episodic, &semantic, &procedural, &llm);
        let report = pipeline.run_once().await.unwrap();

        assert_eq!(report.episodes_processed, 0);
        assert_eq!(llm.calls.load(Ordering::SeqCst), 0, "no episodes -> no reason to call the model");
    }

    #[tokio::test]
    async fn goals_are_created_then_advanced_by_title() {
        use memory::InMemoryGoalStore;
        let episodic = InMemoryEpisodicStore::new();
        let semantic = InMemorySemanticStore::new();
        let procedural = InMemoryProceduralStore::new();
        let goals = InMemoryGoalStore::new();

        episodic.append(Episode::new(EpisodeRole::User, "I'm trying to ship the Kite beta by Dec 1")).await.unwrap();
        let llm = FakeLlm {
            response: r#"{"goals": [{"title": "Ship the Kite beta", "importance": 0.9, "deadline": "2026-12-01"}]}"#.into(),
            calls: AtomicUsize::new(0),
        };
        let report = MemoryPipeline::new(&episodic, &semantic, &procedural, &llm).with_goals(&goals).run_once().await.unwrap();
        assert_eq!(report.goals_created, 1);
        let created = goals.all().await.unwrap();
        assert_eq!(created[0].title, "Ship the Kite beta");
        assert_eq!(created[0].deadline.unwrap().date_naive().to_string(), "2026-12-01");

        // A later mention under different spacing/case advances the same goal.
        episodic.append(Episode::new(EpisodeRole::User, "beta is half done")).await.unwrap();
        let llm = FakeLlm {
            response: r#"{"goals": [{"title": "ship the  kite beta", "progress": 0.5}]}"#.into(),
            calls: AtomicUsize::new(0),
        };
        let report = MemoryPipeline::new(&episodic, &semantic, &procedural, &llm).with_goals(&goals).run_once().await.unwrap();
        assert_eq!((report.goals_created, report.goals_updated), (0, 1));
        let all = goals.all().await.unwrap();
        assert_eq!(all.len(), 1, "no near-duplicate goal");
        assert!((all[0].progress - 0.5).abs() < 1e-9);

        // Finishing it closes it.
        episodic.append(Episode::new(EpisodeRole::User, "beta shipped!")).await.unwrap();
        let llm = FakeLlm { response: r#"{"goals": [{"title": "Ship the Kite beta", "done": true}]}"#.into(), calls: AtomicUsize::new(0) };
        MemoryPipeline::new(&episodic, &semantic, &procedural, &llm).with_goals(&goals).run_once().await.unwrap();
        assert_eq!(goals.all().await.unwrap()[0].status, GoalStatus::Completed);
        assert!(goals.active("user").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_goal_that_arrives_finished_is_never_created() {
        use memory::InMemoryGoalStore;
        let episodic = InMemoryEpisodicStore::new();
        let semantic = InMemorySemanticStore::new();
        let procedural = InMemoryProceduralStore::new();
        let goals = InMemoryGoalStore::new();
        episodic.append(Episode::new(EpisodeRole::User, "finally finished my thesis")).await.unwrap();
        let llm = FakeLlm { response: r#"{"goals": [{"title": "Finish thesis", "done": true}]}"#.into(), calls: AtomicUsize::new(0) };
        let report = MemoryPipeline::new(&episodic, &semantic, &procedural, &llm).with_goals(&goals).run_once().await.unwrap();
        assert_eq!(report.goals_created, 0);
        assert!(goals.all().await.unwrap().is_empty());
        assert!(parse_deadline(Some("next tuesday")).is_none());
    }

    #[tokio::test]
    async fn a_fresh_fact_gets_created_from_conversation() {
        let episodic = InMemoryEpisodicStore::new();
        let semantic = InMemorySemanticStore::new();
        let procedural = InMemoryProceduralStore::new();
        episodic
            .append(Episode::new(EpisodeRole::User, "I use Redis for everything these days"))
            .await
            .unwrap();

        let llm_response = r#"{
            "facts": [{"subject": "user", "predicate": "primary_database", "value": "redis", "context": null, "importance": 0.7, "change_kind": "evolution"}],
            "pattern_observations": []
        }"#;
        let llm = FakeLlm { response: llm_response.into(), calls: AtomicUsize::new(0) };

        let pipeline = MemoryPipeline::new(&episodic, &semantic, &procedural, &llm);
        let report = pipeline.run_once().await.unwrap();

        assert_eq!(report.new_facts, 1);
        assert_eq!(llm.calls.load(Ordering::SeqCst), 1);

        let facts = semantic.all().await.unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].value, "redis");

        // and the episode shouldn't be picked up again next run
        assert!(episodic.unconsolidated().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_changed_fact_forks_into_history_via_the_full_pipeline() {
        let episodic = InMemoryEpisodicStore::new();
        let semantic = InMemorySemanticStore::new();
        let procedural = InMemoryProceduralStore::new();

        // seed an existing active fact directly, as if a prior run put it there
        let seed = memory::reconcile(
            memory::CandidateFact {
                subject: "user".into(),
                predicate: "primary_database".into(),
                value: "postgres".into(),
                context: None,
                importance: 0.6,
                change_kind: memory::ChangeKind::Evolution,
            },
            None,
        );
        let FactUpdate::New(old_fact) = seed else { unreachable!() };
        let old_id = old_fact.id;
        semantic.insert(old_fact).await.unwrap();

        episodic
            .append(Episode::new(EpisodeRole::User, "since switching teams I've moved to Redis"))
            .await
            .unwrap();

        let llm_response = r#"{
            "facts": [{"subject": "user", "predicate": "primary_database", "value": "redis", "context": "new team", "importance": 0.7, "change_kind": "evolution"}],
            "pattern_observations": []
        }"#;
        let llm = FakeLlm { response: llm_response.into(), calls: AtomicUsize::new(0) };

        let pipeline = MemoryPipeline::new(&episodic, &semantic, &procedural, &llm);
        let report = pipeline.run_once().await.unwrap();

        assert_eq!(report.evolved_facts, 1);

        let old_after = semantic.get(old_id).await.unwrap().unwrap();
        assert!(matches!(old_after.status, FactStatus::Superseded { .. }), "old fact should be archived, not deleted");

        let active = semantic.active_in_slot("user", "primary_database").await.unwrap().unwrap();
        assert_eq!(active.value, "redis");
    }

}
