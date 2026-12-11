//! "What am I currently thinking about?" Working memory isn't stored
//! anywhere — there's no `WorkingStore` trait, on purpose. It's rebuilt
//! fresh on every chat turn from the other three memory types, scoped to
//! whatever the current message is actually asking about. This is the
//! thing that gets handed to the model as context; episodic/semantic/
//! procedural are just where its ingredients live.

use serde::Serialize;

use crate::episodic::{Episode, EpisodicStore};
use crate::procedural::{Pattern, ProceduralStore};
use crate::semantic::{Fact, SemanticStore};

#[derive(Debug, Serialize)]
pub struct WorkingContext {
    /// The last handful of turns verbatim — the "what are we even
    /// talking about right now" thread.
    pub recent_episodes: Vec<Episode>,

    /// Semantic facts that cleared the retrieval bar for the current
    /// query. Only ever active facts — a live chat turn is a
    /// current-state question by default. Reaching into superseded
    /// history is a deliberate, separate lookup, not something working
    /// memory does automatically.
    pub relevant_facts: Vec<Fact>,

    /// Same idea, for behavioral patterns.
    pub relevant_patterns: Vec<Pattern>,
}

/// Build working memory for the current turn. `recent_n` controls how
/// much raw scrollback to include; `query` is whatever the user just
/// asked, used to pull in relevant long-term memory.
pub async fn assemble(
    episodic: &dyn EpisodicStore,
    semantic: &dyn SemanticStore,
    procedural: &dyn ProceduralStore,
    query: &str,
    recent_n: usize,
) -> anyhow::Result<WorkingContext> {
    let mut all_episodes = episodic.all().await?;
    let start = all_episodes.len().saturating_sub(recent_n);
    let recent_episodes = all_episodes.split_off(start);

    // only_active = true: a live chat turn wants the current answer, not
    // "everything this was ever called". See semantic.rs for why that
    // flag exists.
    let relevant_facts = semantic.search(query, true).await?;

    let relevant_patterns = procedural
        .all()
        .await?
        .into_iter()
        .filter(|p| p.decay.strength_now() > 0.05)
        .collect();

    Ok(WorkingContext {
        recent_episodes,
        relevant_facts,
        relevant_patterns,
    })
}
