//! Beliefs: memory doesn't only store things it was told outright, it also
//! holds things it's *inferring*. "This person is probably a backend
//! engineer" isn't a fact extracted from one message — it's a belief built
//! up across many, that could still be wrong.
//!
//! `semantic::Fact` models a slot with one current answer, changed by
//! reconciling an outright contradiction (correction vs. evolution — see
//! `semantic.rs`). A `Belief` is a different shape on purpose: instead of
//! one current value that gets replaced, it accumulates *evidence*, and
//! its confidence drifts up or down continuously as evidence arrives. Ten
//! consistent observations build confidence gradually; one strong
//! contradiction pulls it back down without necessarily flipping it
//! outright. There's no clean "supersede" moment here, just a running
//! estimate — which is also why beliefs don't get a `reconcile`-style
//! decision function. There's nothing to decide, only something to fold
//! in.
//!
//! The lifecycle this module models:
//!
//! ```text
//! Observation -> Evidence -> Belief -> Confidence -> Update over time
//! ```
//! Something is observed, it's weighed into evidence for or against a
//! statement, the belief's confidence updates, and that updated confidence
//! is what retrieval reads later.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// One data point feeding a belief. `polarity` says whether this
/// observation supports (positive) or undercuts (negative) the belief's
/// statement; `weight` is how much this particular observation should
/// count toward moving confidence — an offhand aside shouldn't move the
/// needle as much as something stated plainly and repeated.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Evidence {
    pub observation: String,

    /// -1.0 (flatly contradicts) .. +1.0 (flatly supports). Anywhere in
    /// between for a mixed or weak signal.
    pub polarity: f64,

    /// 0..1, how much this single observation should count. Clamped when
    /// applied, so a caller can't accidentally let one observation
    /// override everything that came before it.
    pub weight: f64,

    pub observed_at: DateTime<Utc>,
}

impl Evidence {
    pub fn new(observation: impl Into<String>, polarity: f64, weight: f64) -> Self {
        Self {
            observation: observation.into(),
            polarity,
            weight,
            observed_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Belief {
    pub id: Uuid,

    /// Who/what this is about — same loose convention as `Fact::subject`.
    pub subject: String,

    /// The thing being believed, in plain language, e.g. "prefers working
    /// late at night". Not a subject/predicate/value slot like `Fact` —
    /// beliefs are inferred statements, not extracted key-value pairs, so
    /// there's no natural "slot" to key them on.
    pub statement: String,

    /// 0..1. Starts uncertain and only ever moves gradually — it never
    /// snaps straight to 0 or 1, on purpose. Real confidence in an inferred
    /// belief about someone rarely feels absolute either; a belief close to
    /// 0.5 just means "not enough evidence yet, don't act on this."
    pub confidence: f64,

    pub evidence: Vec<Evidence>,
}

impl Belief {
    /// Start a belief from its first observation. Confidence starts at a
    /// neutral 0.5 and only moves once `update` folds evidence in — a
    /// single data point shouldn't be able to produce full confidence on
    /// its own.
    pub fn new(subject: impl Into<String>, statement: impl Into<String>, first: Evidence) -> Self {
        let mut belief = Self {
            id: Uuid::new_v4(),
            subject: subject.into(),
            statement: statement.into(),
            confidence: 0.5,
            evidence: Vec::new(),
        };
        belief.update(first);
        belief
    }

    /// Fold in a new observation — the "Update over time" step. Confidence
    /// moves a fraction of the way from where it is now toward whatever
    /// this one piece of evidence alone would imply, scaled by the
    /// evidence's weight. That's what makes repeated consistent evidence
    /// compound (each update pushes confidence further from 0.5) while a
    /// single contradiction only pulls it back partway instead of
    /// resetting it — the same shape as `Decay::reinforce` not fully
    /// un-decaying a memory: history isn't erased by one new data point in
    /// either direction.
    pub fn update(&mut self, evidence: Evidence) {
        let implied = (evidence.polarity.clamp(-1.0, 1.0) + 1.0) / 2.0; // -1..1 -> 0..1
        let rate = evidence.weight.clamp(0.0, 1.0) * 0.3;
        self.confidence = (self.confidence + (implied - self.confidence) * rate).clamp(0.0, 1.0);
        self.evidence.push(evidence);
    }

    /// A belief is only worth acting on once there's an actual lean one
    /// way or the other. Hovering within `margin` of 0.5 means "still too
    /// uncertain to surface as if it were known" — the belief equivalent of
    /// `decay::clears_threshold` not letting a weak memory surface for a
    /// vague cue.
    pub fn is_settled(&self, margin: f64) -> bool {
        (self.confidence - 0.5).abs() >= margin
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_observation_only_shifts_confidence_partway() {
        let belief = Belief::new(
            "user",
            "prefers working late at night",
            Evidence::new("sent messages at 2am", 1.0, 1.0),
        );
        assert!(belief.confidence > 0.5, "supporting evidence should raise confidence");
        assert!(belief.confidence < 1.0, "one observation shouldn't produce certainty");
    }

    #[test]
    fn repeated_consistent_evidence_compounds_toward_certainty() {
        let mut belief = Belief::new(
            "user",
            "prefers working late at night",
            Evidence::new("sent messages at 2am", 1.0, 1.0),
        );
        let after_first = belief.confidence;
        for _ in 0..5 {
            belief.update(Evidence::new("sent messages at 2am again", 1.0, 1.0));
        }
        assert!(belief.confidence > after_first, "confidence should keep climbing with more support");
        assert!(belief.confidence < 1.0, "should approach but never reach full certainty");
    }

    #[test]
    fn one_contradiction_pulls_down_without_erasing_prior_support() {
        let mut belief = Belief::new(
            "user",
            "prefers working late at night",
            Evidence::new("sent messages at 2am", 1.0, 1.0),
        );
        for _ in 0..5 {
            belief.update(Evidence::new("sent messages at 2am again", 1.0, 1.0));
        }
        let before_contradiction = belief.confidence;

        belief.update(Evidence::new("was up early one morning instead", -1.0, 1.0));
        assert!(belief.confidence < before_contradiction, "a contradiction should pull confidence down");
        assert!(
            belief.confidence > 0.5,
            "a single contradiction shouldn't erase a strong run of prior support"
        );
    }

    #[test]
    fn settledness_respects_the_margin() {
        let belief = Belief::new(
            "user",
            "prefers working late at night",
            Evidence::new("sent messages at 2am", 1.0, 0.2), // low weight -> small shift
        );
        assert!(!belief.is_settled(0.4), "a small shift shouldn't count as settled under a wide margin");
        assert!(belief.is_settled(0.01), "but it's still a nonzero lean under a tight margin");
    }
}
