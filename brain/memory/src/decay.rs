//! The forgetting curve. Every semantic fact and procedural pattern carries
//! one of these. Nothing here runs on a timer ticking strength down in the
//! background — that would mean touching every row every few seconds for
//! no reason. Instead we store the *shape* of the curve (starting
//! strength, decay rate, last touched) and compute "how strong is this
//! right now" only when something actually asks. Lazy, cheap, and it means
//! decay is always correct no matter how long the process was asleep.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// How alive a memory is, and how fast it's fading.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Decay {
    /// S0 — strength at the moment this was last "reset" (created or
    /// reinforced). Roughly 0..1, though reinforcement can push it above
    /// 1 a little; nothing here is precious about the exact bound.
    pub initial_strength: f64,

    /// tau — resistance to decay, in hours. Bigger tau = stickier memory.
    /// A brand-new, low-importance fact might get tau of a few days.
    /// A well-reinforced core fact might have tau of months.
    pub tau_hours: f64,

    /// The last time this memory was created or recalled. Decay is always
    /// measured from here, not from creation — that's what makes
    /// reinforcement actually reset the clock.
    pub last_touched: DateTime<Utc>,

    /// How many times this has been reinforced. Mostly bookkeeping /
    /// debugging, but also useful as an importance signal later
    /// ("this keeps coming up" is itself informative).
    pub touches: u32,
}

impl Decay {
    /// Start the clock on a brand new memory.
    pub fn new(initial_strength: f64, tau_hours: f64) -> Self {
        Self {
            initial_strength,
            tau_hours,
            last_touched: Utc::now(),
            touches: 0,
        }
    }

    /// Strength right now, computed on the spot: S0 * e^(-t/tau), where t
    /// is hours since this was last touched. This is the whole forgetting
    /// curve in one line.
    pub fn strength_now(&self) -> f64 {
        self.strength_at(Utc::now())
    }

    /// Same as `strength_now`, but at an arbitrary point in time — mostly
    /// here so tests don't have to sleep for real hours to see decay
    /// happen.
    pub fn strength_at(&self, now: DateTime<Utc>) -> f64 {
        let elapsed_hours = (now - self.last_touched).num_seconds() as f64 / 3600.0;
        if elapsed_hours <= 0.0 {
            return self.initial_strength;
        }
        self.initial_strength * (-elapsed_hours / self.tau_hours).exp()
    }

    /// Somebody recalled this memory — reinforce it. Two things happen,
    /// and both matter:
    ///
    /// 1. Strength gets bumped back up (obviously).
    /// 2. `tau` *grows*, so future decay is slower. This is the spacing
    ///    effect: recalling something after it's mostly faded makes it
    ///    tougher than recalling it again five seconds later would.
    ///    Cramming barely helps; spaced recall compounds.
    ///
    /// `gain` is how much strength to add (on top of wherever it currently
    /// is — not on top of the original S0, so recalling a decayed memory
    /// doesn't fully un-decay it for free). `spacing_bonus` is a fraction,
    /// e.g. 0.15 means tau grows by 15% this time.
    pub fn reinforce(&mut self, gain: f64, spacing_bonus: f64) {
        let current = self.strength_now();
        self.initial_strength = current + gain;
        self.tau_hours *= 1.0 + spacing_bonus;
        self.last_touched = Utc::now();
        self.touches += 1;
    }
}

/// Would this memory actually surface for a given cue? This is the "hard
/// to recall, not deleted" behavior: strength alone doesn't decide
/// retrieval, `similarity * strength` does. A weak memory needs a much
/// more specific/exact cue (high similarity) to still clear the bar. A
/// vague, generic query won't accidentally dredge up something that's
/// mostly faded — but a precise one still can.
///
/// `similarity` is expected to be 0..1 (however it's computed upstream —
/// embeddings, keyword overlap, whatever the eventual store uses).
pub fn clears_threshold(similarity: f64, decay: &Decay, threshold: f64) -> bool {
    similarity * decay.strength_now() > threshold
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn fresh_memory_is_at_full_strength() {
        let d = Decay::new(1.0, 24.0);
        assert!((d.strength_now() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn strength_fades_over_time() {
        let d = Decay::new(1.0, 24.0);
        let a_day_later = Utc::now() + Duration::hours(24);
        // one tau elapsed -> strength should be roughly 1/e
        let s = d.strength_at(a_day_later);
        assert!((s - std::f64::consts::E.recip()).abs() < 0.01);
    }

    #[test]
    fn reinforcement_raises_strength_and_slows_future_decay() {
        let mut d = Decay::new(0.5, 24.0);
        let tau_before = d.tau_hours;
        d.reinforce(0.3, 0.2);
        assert!(d.strength_now() > 0.5, "strength should go up after recall");
        assert!(d.tau_hours > tau_before, "tau should grow — future decay gets slower");
        assert_eq!(d.touches, 1);
    }

    #[test]
    fn weak_memory_only_clears_threshold_with_a_specific_cue() {
        let mut d = Decay::new(1.0, 1.0); // tau = 1 hour, decays fast
        // fast-forward 3 tau -> strength ~= e^-3 ~= 0.0498, i.e. "mostly forgotten"
        d.last_touched = Utc::now() - Duration::hours(3);

        // vague cue: low similarity -> should NOT clear the bar
        assert!(!clears_threshold(0.2, &d, 0.02));
        // specific cue: high similarity -> CAN still clear it even though
        // strength is nearly gone. this is the "hard to recall unless the
        // cue is specific" behavior.
        assert!(clears_threshold(0.9, &d, 0.02));
    }
}
