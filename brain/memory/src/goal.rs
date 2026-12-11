//! Goals: the missing "why" behind everything else in this crate.
//! `attention` ranks candidates by salience (`relevance * strength`), but
//! salience alone can't tell you *this matters because it serves something
//! the user is actually trying to get done*. That's what a `Goal` is for —
//! "become interview-ready", not "the last thing that happened".
//!
//! Deliberately storage-shaped, not LLM-shaped — same footing as
//! `episodic`/`semantic`/`procedural`. Nothing here decides *when* to act
//! on a goal or *how* to break it into steps; that's Planning and
//! Scheduling, which don't exist yet and belong in a crate that's allowed
//! to know about `llm` (this one still isn't). All this module does is
//! hold goal state faithfully enough that a future scheduler can ask good
//! questions of it: "how long since there was real progress?", "how close
//! is the deadline?", "has this quietly gone cold?" — the difference
//! between a todo list (just a status) and something that can eventually
//! notice "it's been a week, you should get back to this" on its own.
//!
//! ## reusing `Decay` for motivation, not memory
//!
//! A goal that's actively being worked has *momentum*; a goal nobody's
//! touched in three weeks has gone cold — same shape as a memory fading,
//! so `Goal.momentum` is a plain `Decay`. Real progress reinforces it
//! (bumps strength, grows tau, resets the clock) exactly like recalling a
//! fact does; silence lets it fade. That fade is precisely the signal a
//! future scheduler needs to decide a goal is stale and worth surfacing —
//! this module exposes that signal (`is_stale`) without ever deciding what
//! to do about it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::decay::Decay;

/// A goal is either being pursued, done, or deliberately dropped. There's
/// no "paused" — a goal that's just gone quiet is still `Active` with
/// faded momentum (`is_stale`), which is a more honest signal than a
/// status the user would have to remember to set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GoalStatus {
    Active,
    Completed,
    Abandoned,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Goal {
    pub id: Uuid,

    /// Who this goal belongs to — "user", same loose convention as
    /// `Fact::subject`.
    pub subject: String,

    /// Plain language, e.g. "Become interview-ready". Goals aren't a
    /// subject/predicate/value slot like `Fact` — there's nothing to
    /// reconcile, a goal doesn't get contradicted, it gets completed,
    /// abandoned, or left to go stale.
    pub title: String,

    /// 0..1, how much this matters relative to other goals. Set at
    /// creation; doesn't drift on its own the way `momentum` does — if
    /// importance itself needs to change that's a deliberate edit, not a
    /// side effect of time passing.
    pub importance: f64,

    /// If this goal is a step under a bigger one (e.g. "DSA" under
    /// "become interview-ready"), the parent's id. A tree via parent
    /// pointers rather than an explicit dependency graph — good enough for
    /// "this is part of that", which is what the examples we reasoned
    /// through actually needed; a real blocking-dependency graph is a
    /// different, bigger feature that isn't needed yet.
    pub parent: Option<Uuid>,

    /// 0..1. Nudged up explicitly via `record_progress`; never inferred
    /// from momentum or time — progress is a claim about the world, not a
    /// decay curve.
    pub progress: f64,

    pub deadline: Option<DateTime<Utc>>,

    pub status: GoalStatus,

    /// How "warm" this goal is right now. See the module doc for why this
    /// reuses `Decay` instead of being its own thing.
    pub momentum: Decay,

    pub created_at: DateTime<Utc>,

    /// When Brain last messaged the user about this goal on its own
    /// (a goal wakeup). `None` = never. A nudge is *not* progress, so it
    /// never touches `momentum`; it only exists so a stale goal isn't
    /// brought up again on every scheduler tick (see `nudge_allowed`).
    #[serde(default)]
    pub last_nudged: Option<DateTime<Utc>>,
}

impl Goal {
    /// `momentum` starts at full strength with a generous week-scale tau —
    /// a brand new goal shouldn't look stale after a single quiet day.
    pub fn new(
        subject: impl Into<String>,
        title: impl Into<String>,
        importance: f64,
        deadline: Option<DateTime<Utc>>,
        parent: Option<Uuid>,
    ) -> Self {
        let tau_hours = 24.0 * 7.0;
        Self {
            id: Uuid::new_v4(),
            subject: subject.into(),
            title: title.into(),
            importance: importance.clamp(0.0, 1.0),
            parent,
            progress: 0.0,
            deadline,
            status: GoalStatus::Active,
            momentum: Decay::new(1.0, tau_hours),
            created_at: Utc::now(),
            last_nudged: None,
        }
    }

    /// Real progress happened — this is the "recall" event for a goal.
    /// Reinforces momentum (same spacing-effect shape as `Decay::reinforce`
    /// everywhere else in this crate: strength goes up *and* tau grows, so
    /// a goal that's been worked on consistently gets harder to knock cold
    /// with one quiet week) and, if `delta` pushes progress to 1.0, marks
    /// the goal `Completed`.
    ///
    /// `delta` is added to current progress, not set outright — callers
    /// report increments ("did another 20%"), not absolute state.
    pub fn record_progress(&mut self, delta: f64) {
        self.progress = (self.progress + delta).clamp(0.0, 1.0);
        self.momentum.reinforce(0.3, 0.15);
        if self.progress >= 1.0 {
            self.status = GoalStatus::Completed;
        }
    }

    /// Has this goal quietly gone cold? This is the literal hook a future
    /// scheduler needs for "it's been a week, time to follow up on this" —
    /// nothing here decides to actually send that nudge, it only tells you
    /// whether the goal's momentum has faded past `floor`. Only meaningful
    /// for goals still `Active`; a completed or abandoned goal going stale
    /// isn't a signal of anything.
    pub fn is_stale(&self, floor: f64) -> bool {
        self.status == GoalStatus::Active && self.momentum.strength_now() < floor
    }

    /// True when Brain may bring this goal up again: never nudged, or the
    /// last nudge is at least `cooldown` before `now`. Pure bookkeeping —
    /// whether the goal is worth a nudge at all is `is_stale`.
    pub fn nudge_allowed(&self, now: DateTime<Utc>, cooldown: chrono::Duration) -> bool {
        self.last_nudged.is_none_or(|at| now - at >= cooldown)
    }

    /// Days until the deadline, negative if it's already passed. `None` if
    /// there's no deadline at all. A convenience for a future scheduler to
    /// combine with `is_stale` — "stale AND deadline is close" is a very
    /// different urgency than "stale, no deadline".
    pub fn days_until_deadline(&self) -> Option<i64> {
        self.deadline.map(|d| (d - Utc::now()).num_days())
    }
}

/// Storage port for goals.
#[async_trait::async_trait]
pub trait GoalStore: Send + Sync {
    async fn insert(&self, goal: Goal) -> anyhow::Result<()>;

    async fn get(&self, id: Uuid) -> anyhow::Result<Option<Goal>>;

    /// Overwrite a goal wholesale after a mutation (`record_progress`,
    /// abandoning it, etc). Goals are small and mutated as a unit — no
    /// need for the narrower per-field save methods `SemanticStore` has
    /// for decay.
    async fn save(&self, goal: Goal) -> anyhow::Result<()>;

    /// Direct children of a goal, e.g. "DSA", "System Design", ... under
    /// "become interview-ready". Empty for a leaf goal.
    async fn children_of(&self, parent: Uuid) -> anyhow::Result<Vec<Goal>>;

    async fn active(&self, subject: &str) -> anyhow::Result<Vec<Goal>>;

    async fn all(&self) -> anyhow::Result<Vec<Goal>>;
}

pub struct InMemoryGoalStore {
    goals: tokio::sync::Mutex<Vec<Goal>>,
}

impl Default for InMemoryGoalStore {
    fn default() -> Self {
        Self {
            goals: tokio::sync::Mutex::new(Vec::new()),
        }
    }
}

impl InMemoryGoalStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait::async_trait]
impl GoalStore for InMemoryGoalStore {
    async fn insert(&self, goal: Goal) -> anyhow::Result<()> {
        self.goals.lock().await.push(goal);
        Ok(())
    }

    async fn get(&self, id: Uuid) -> anyhow::Result<Option<Goal>> {
        Ok(self.goals.lock().await.iter().find(|g| g.id == id).cloned())
    }

    async fn save(&self, goal: Goal) -> anyhow::Result<()> {
        let mut guard = self.goals.lock().await;
        if let Some(existing) = guard.iter_mut().find(|g| g.id == goal.id) {
            *existing = goal;
        }
        Ok(())
    }

    async fn children_of(&self, parent: Uuid) -> anyhow::Result<Vec<Goal>> {
        Ok(self
            .goals
            .lock()
            .await
            .iter()
            .filter(|g| g.parent == Some(parent))
            .cloned()
            .collect())
    }

    async fn active(&self, subject: &str) -> anyhow::Result<Vec<Goal>> {
        Ok(self
            .goals
            .lock()
            .await
            .iter()
            .filter(|g| g.subject == subject && g.status == GoalStatus::Active)
            .cloned()
            .collect())
    }

    async fn all(&self) -> anyhow::Result<Vec<Goal>> {
        Ok(self.goals.lock().await.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn fresh_goal_starts_active_with_full_momentum() {
        let g = Goal::new("user", "Become interview-ready", 0.9, None, None);
        assert_eq!(g.status, GoalStatus::Active);
        assert_eq!(g.progress, 0.0);
        assert!((g.momentum.strength_now() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn progress_reinforces_momentum_instead_of_just_ticking_a_number() {
        let mut g = Goal::new("user", "Learn system design", 0.7, None, None);
        g.momentum.last_touched = Utc::now() - Duration::days(3); // let it fade some
        let faded = g.momentum.strength_now();

        g.record_progress(0.2);

        assert!((g.progress - 0.2).abs() < 1e-9);
        assert!(g.momentum.strength_now() > faded, "real progress should warm momentum back up");
    }

    #[test]
    fn reaching_full_progress_completes_the_goal() {
        let mut g = Goal::new("user", "Ship the demo", 0.8, None, None);
        g.record_progress(0.6);
        assert_eq!(g.status, GoalStatus::Active);
        g.record_progress(0.5); // overshoots 1.0, should clamp not error
        assert!((g.progress - 1.0).abs() < 1e-9);
        assert_eq!(g.status, GoalStatus::Completed);
    }

    #[test]
    fn a_quiet_goal_eventually_reads_as_stale() {
        let mut g = Goal::new("user", "Practice mock interviews", 0.8, None, None);
        // fast-forward past several tau -> momentum should have faded hard
        g.momentum.last_touched = Utc::now() - Duration::days(21);
        assert!(g.is_stale(0.1), "three weeks of silence on a week-scale tau should read as stale");
    }

    #[test]
    fn a_fresh_goal_is_never_stale() {
        let g = Goal::new("user", "Practice mock interviews", 0.8, None, None);
        assert!(!g.is_stale(0.1));
    }

    #[test]
    fn completed_goals_are_never_reported_stale() {
        let mut g = Goal::new("user", "Ship the demo", 0.8, None, None);
        g.record_progress(1.0);
        g.momentum.last_touched = Utc::now() - Duration::days(60);
        assert!(!g.is_stale(0.1), "staleness is only meaningful for goals still being pursued");
    }

    #[test]
    fn a_nudge_blocks_another_until_the_cooldown_passes() {
        let now = Utc::now();
        let mut g = Goal::new("user", "Ship the demo", 0.8, None, None);
        assert!(g.nudge_allowed(now, Duration::days(3)), "never nudged");
        g.last_nudged = Some(now - Duration::days(1));
        assert!(!g.nudge_allowed(now, Duration::days(3)));
        g.last_nudged = Some(now - Duration::days(3));
        assert!(g.nudge_allowed(now, Duration::days(3)));
    }

    #[tokio::test]
    async fn subgoals_are_reachable_through_the_parent() {
        let store = InMemoryGoalStore::new();
        let parent = Goal::new("user", "Become interview-ready", 0.9, None, None);
        let parent_id = parent.id;
        store.insert(parent).await.unwrap();

        let dsa = Goal::new("user", "DSA", 0.8, None, Some(parent_id));
        let system_design = Goal::new("user", "System Design", 0.7, None, Some(parent_id));
        store.insert(dsa).await.unwrap();
        store.insert(system_design).await.unwrap();

        let children = store.children_of(parent_id).await.unwrap();
        assert_eq!(children.len(), 2);
    }

    #[tokio::test]
    async fn active_filters_out_completed_and_abandoned() {
        let store = InMemoryGoalStore::new();
        let mut done = Goal::new("user", "Old goal", 0.5, None, None);
        done.record_progress(1.0);
        store.insert(done).await.unwrap();

        let live = Goal::new("user", "Current goal", 0.5, None, None);
        store.insert(live).await.unwrap();

        let active = store.active("user").await.unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].title, "Current goal");
    }
}
