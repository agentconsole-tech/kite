//! Attention: the layer that decides what actually gets surfaced, not just
//! what technically qualifies. `working::assemble` (and `decay::clears_threshold`
//! underneath it) already answers "could this be relevant?" — that's a gate,
//! not a ranking, and nothing stops everything on the right side of the gate
//! from getting shoved into the model's context at once.
//!
//! Attention answers a different question: "given a limited budget, what's
//! actually worth putting in front of the model right now?"
//!
//! Human analogy: you're carrying around thousands of memories, facts, and
//! half-finished threads at any given moment, but you don't consciously
//! think about all of them at once. Something decides, moment to moment,
//! what rises to the surface. That's this module — not a hard cutoff, a
//! salience score plus a budget.

use crate::decay::Decay;

/// One thing competing for attention right now. Deliberately not tied to a
/// specific memory type — an episode, a fact, and a pattern all end up
/// looking like this once they're candidates, which is what lets a single
/// ranking function work across all three instead of needing a bespoke
/// scorer per type. The caller is responsible for turning whatever they
/// actually have (an `Episode`, a `Fact`, ...) into one of these, and for
/// mapping the returned `id` back to the real thing afterward.
pub struct AttentionCandidate {
    /// Opaque handle back to whatever this actually is. Attention doesn't
    /// need to know or care what it's ranking, only how salient it is.
    pub id: String,

    /// 0..1, how relevant this looked to whatever cue is driving this turn
    /// — recency for an episode, `crude_similarity` for a fact, however the
    /// caller wants to score "does this even relate to what's happening
    /// right now."
    pub relevance: f64,

    pub decay: Decay,
}

/// One scored, surviving candidate after `allocate` runs.
#[derive(Debug, Clone)]
pub struct AttentionItem {
    pub id: String,
    pub salience: f64,
}

/// Salience = relevance * strength right now. Same shape as
/// `decay::clears_threshold`'s formula, on purpose — retrieval and
/// attention are the same underlying question ("is this worth surfacing?")
/// asked at two different moments. Retrieval decides who's even in the
/// running; attention decides who wins when there isn't room for
/// everyone that qualified.
pub fn salience(candidate: &AttentionCandidate) -> f64 {
    candidate.relevance * candidate.decay.strength_now()
}

/// Pick the top `budget` candidates by salience. This is working memory's
/// capacity limit made explicit — human working memory doesn't hold
/// everything that's technically retrievable, it holds a handful of the
/// most salient things and lets the rest sit unattended (not forgotten,
/// just not in the spotlight this turn). `budget` is left as a plain
/// number rather than hardcoded to some folk "7 plus or minus 2" figure —
/// callers know their own context-window / token-budget constraints
/// better than this crate does.
pub fn allocate(mut candidates: Vec<AttentionCandidate>, budget: usize) -> Vec<AttentionItem> {
    candidates.sort_by(|a, b| salience(b).partial_cmp(&salience(a)).unwrap());
    candidates
        .into_iter()
        .take(budget)
        .map(|c| {
            let s = salience(&c);
            AttentionItem { id: c.id, salience: s }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, relevance: f64, strength: f64) -> AttentionCandidate {
        // tau doesn't matter for these tests since we read strength
        // immediately after construction (no time has elapsed to decay).
        AttentionCandidate {
            id: id.to_string(),
            relevance,
            decay: Decay::new(strength, 24.0),
        }
    }

    #[test]
    fn budget_caps_how_many_survive() {
        let candidates = vec![
            candidate("a", 0.9, 0.9),
            candidate("b", 0.8, 0.8),
            candidate("c", 0.7, 0.7),
        ];
        let picked = allocate(candidates, 2);
        assert_eq!(picked.len(), 2);
    }

    #[test]
    fn higher_salience_wins_even_with_lower_raw_relevance() {
        // "b" is less relevant but far stronger, and should still beat "a"
        // once relevance * strength is actually multiplied out.
        let candidates = vec![
            candidate("a", 0.9, 0.1), // salience 0.09
            candidate("b", 0.5, 0.9), // salience 0.45
        ];
        let picked = allocate(candidates, 1);
        assert_eq!(picked[0].id, "b");
    }

    #[test]
    fn everything_survives_when_budget_exceeds_candidate_count() {
        let candidates = vec![candidate("a", 0.5, 0.5), candidate("b", 0.5, 0.5)];
        let picked = allocate(candidates, 10);
        assert_eq!(picked.len(), 2);
    }
}
