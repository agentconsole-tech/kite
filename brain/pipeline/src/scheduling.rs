//! Scheduling: the standard contract for "when should the system wake up
//! and do something on its own, without the user saying anything first?"
//!
//! Everything else in this pipeline reacts: `extraction`/`consolidation`
//! only ever run because the live chat produced episodes to chew on. This
//! module is the other direction — the system noticing something on its
//! own (a goal in `memory` has gone cold, per `Goal::is_stale`) and
//! reaching out first. That's the whole difference between a chatbot and
//! something that feels like it's still there between conversations.
//!
//! ## the contract
//!
//! [`WakeupSource`] is the one thing anything that wants to trigger a
//! proactive check-in needs to implement: "given the current time, is
//! there anything worth waking up for?" It returns plain [`WakeupReason`]s
//! — it doesn't decide whether to actually act on them, and it doesn't
//! touch the LLM or the episodic store itself. [`GoalWakeupSource`] is the
//! first (and today, only) implementation, watching `memory::GoalStore`
//! for staleness — but nothing about the contract is goal-specific, a
//! future source (a stale belief worth re-confirming, a deadline
//! approaching regardless of momentum, whatever) is just another impl.
//!
//! [`WakeupScheduler`] is the orchestrator: collect reasons from every
//! source, rank by urgency, act on as many as the budget allows by asking
//! the LLM to phrase an actual message and appending it to the episodic
//! log as an *assistant* turn with nothing preceding it — the literal
//! mechanics of "the assistant messages first."
//!
//! ## what this deliberately does NOT do
//!
//! This module has no timer in it. `WakeupScheduler::tick` is a single
//! evaluation, meant to be invoked by something external — a loop, a cron
//! job, whatever ends up driving it (see `container/` for the kind of
//! lifecycle-control thinking that eventually wires a real trigger to
//! this). This crate defines what happens when the wakeup fires, not the
//! clock that fires it, same separation `consolidation.rs` already draws
//! between "the pass" and "whatever schedules it."

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// Why a wakeup might be warranted, and how urgently. Deliberately plain
/// data — a `WakeupSource` reports facts about the world, it doesn't get
/// to decide whether it "wins" this tick. That's `WakeupScheduler`'s job,
/// comparing `urgency` across every reason every source produced.
#[derive(Debug, Clone)]
pub struct WakeupReason {
    /// Human-readable, handed straight to the LLM as the reason it's
    /// reaching out — not shown to the user directly, it's raw material
    /// for `compose_wakeup_message` to phrase naturally.
    pub summary: String,

    /// Pointer back to whatever triggered this — a goal id or a reminder
    /// id today, `None` if there's nothing worth correlating back to.
    /// Lets a caller trace a sent message back to the thing that caused
    /// it.
    pub related_id: Option<Uuid>,

    /// 0..1-ish. How urgent this feels relative to other reasons competing
    /// for the same tick's budget. Not comparable across wildly different
    /// kinds of sources without care — today there's only one kind
    /// (`GoalWakeupSource`), so this is internally consistent by
    /// construction.
    pub urgency: f64,
}

/// The standard contract: "scan whatever you watch, report anything worth
/// waking up for right now." A source only *reports* — it never touches
/// the LLM or appends anything itself, which is what keeps this trait
/// testable without a real model and reusable for things that have
/// nothing to do with goals.
#[async_trait]
pub trait WakeupSource: Send + Sync {
    async fn scan(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<WakeupReason>>;
}

/// Watches a subject's active goals for `Goal::is_stale`. The first real
/// `WakeupSource` — everything it needs (`momentum`, `is_stale`,
/// `days_until_deadline`) already lives on `Goal` itself; this is just the
/// part that turns "this one goal looks stale" into the shared
/// `WakeupReason` shape a scheduler can compare across sources.
pub struct GoalWakeupSource<'a> {
    pub goals: &'a dyn memory::GoalStore,
    pub subject: String,
    /// Passed straight through to `Goal::is_stale` — how faded momentum
    /// has to get before a goal counts as "gone quiet" at all.
    pub stale_floor: f64,
    /// A goal nudged less than this long ago is skipped (`Goal::nudge_allowed`),
    /// so one stale goal isn't raised on every tick. The caller records the
    /// nudge (`Goal::last_nudged`) after the scheduler sends it.
    pub cooldown: chrono::Duration,
}

#[async_trait]
impl<'a> WakeupSource for GoalWakeupSource<'a> {
    async fn scan(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<WakeupReason>> {
        // `Goal::is_stale`/`days_until_deadline` read the real wall clock
        // internally rather than taking a `now` — fine for a real
        // scheduler tick (this always runs close to "now" anyway), just
        // means the tests below fast-forward `momentum.last_touched`
        // directly instead of passing a fake `now` through here.
        let goals = self.goals.active(&self.subject).await?;
        Ok(goals
            .into_iter()
            .filter(|g| g.is_stale(self.stale_floor) && g.nudge_allowed(now, self.cooldown))
            .map(|g| WakeupReason {
                summary: goal_summary(&g),
                related_id: Some(g.id),
                urgency: goal_urgency(&g),
            })
            .collect())
    }
}

/// What the LLM is told about a stale goal: its title, how far along it is
/// and, when there is one, how the deadline stands. Plain facts the model
/// phrases into a nudge.
fn goal_summary(goal: &memory::Goal) -> String {
    let mut summary = format!(
        "The user's goal \"{}\" has gone quiet - no progress in a while. It is {}% done.",
        goal.title,
        (goal.progress * 100.0).round() as i64
    );
    match goal.days_until_deadline() {
        Some(days) if days < 0 => summary.push_str(&format!(" Its deadline passed {} day(s) ago.", -days)),
        Some(0) => summary.push_str(" It is due today."),
        Some(days) => summary.push_str(&format!(" It is due in {days} day(s).")),
        None => {}
    }
    summary.push_str(" Ask how it's going and offer one small next step.");
    summary
}

/// Watches for reminders whose `fire_at` has passed. Unlike
/// `GoalWakeupSource`, this claims what it reports (marks it fired) during
/// `scan` itself rather than after the scheduler acts on it — a reminder
/// has to fire exactly once, and re-reporting it next tick just because
/// this tick's budget didn't get to it would mean it either fires twice or
/// unpredictably late. Claiming early means the failure mode under a too-
/// small budget is "silently dropped" rather than "repeats forever", which
/// is the safer default for a one-shot instruction the user explicitly
/// asked for.
pub struct ReminderWakeupSource<'a> {
    pub reminders: &'a dyn memory::ReminderStore,
}

#[async_trait]
impl<'a> WakeupSource for ReminderWakeupSource<'a> {
    async fn scan(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<WakeupReason>> {
        let due = self.reminders.due(now).await?;
        let mut reasons = Vec::with_capacity(due.len());
        for reminder in due {
            self.reminders.mark_fired(reminder.id).await?;
            reasons.push(WakeupReason {
                summary: format!("The user asked to be reminded: {}", reminder.message),
                related_id: Some(reminder.id),
                // the user asked for this explicitly and it only ever
                // fires once - it should always win its slot over a goal
                // merely going stale.
                urgency: 1.0,
            });
        }
        Ok(reasons)
    }
}

/// How urgently a stale goal deserves a check-in. Kept separate from
/// `memory::Goal` on purpose — this is a scheduling *policy* judgment call
/// (how to weigh staleness against deadline pressure), not a fact about
/// the goal itself, and `memory` doesn't make policy calls.
///
/// Mostly staleness (how faded momentum has gotten), with a smaller boost
/// the closer a deadline is - a goal that's merely quiet and a goal that's
/// quiet *and* due tomorrow shouldn't rank the same.
pub fn goal_urgency(goal: &memory::Goal) -> f64 {
    let staleness = (1.0 - goal.momentum.strength_now()).clamp(0.0, 1.0);
    let deadline_pressure = match goal.days_until_deadline() {
        Some(days) if days <= 0 => 1.0,
        Some(days) => (1.0 / (days as f64 + 1.0)).clamp(0.0, 1.0),
        None => 0.0,
    };
    (staleness * 0.7 + deadline_pressure * 0.3) * goal.importance
}

const WAKEUP_SYSTEM_PROMPT: &str = "You are Brain, the user's own assistant. You noticed something on your \
own and are messaging first - the user hasn't said anything this turn, there is \
no question to answer. Write one short, warm message that brings up the reason \
you're given. Don't apologize for reaching out and don't pretend the user asked \
you something.";

/// Turn a bare `WakeupReason` into an actual message worth sending. The
/// one place in this module that touches the LLM.
pub async fn compose_wakeup_message(llm: &dyn llm::LlmClient, reason: &WakeupReason) -> anyhow::Result<String> {
    llm.complete(WAKEUP_SYSTEM_PROMPT, &reason.summary).await
}

/// One reason that actually got acted on this tick, plus the message that
/// went out for it.
#[derive(Debug, Clone)]
pub struct WakeupJob {
    pub reason: WakeupReason,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct WakeupReport {
    pub jobs_run: Vec<WakeupJob>,
}

/// Collects reasons from every registered `WakeupSource`, ranks them, and
/// acts on as many as `budget` allows. Borrowed stores/llm, same shape as
/// `MemoryPipeline` — the caller owns the lifetime of everything real,
/// this is just the logic that runs over it.
pub struct WakeupScheduler<'a> {
    sources: Vec<Box<dyn WakeupSource + 'a>>,
    episodic: &'a dyn memory::EpisodicStore,
    llm: &'a dyn llm::LlmClient,
    /// How many proactive messages one tick is allowed to actually send.
    /// Several goals could be stale at once; nobody wants five unrelated
    /// nudges landing in the same breath, so this caps it to the most
    /// urgent `budget` reasons and leaves the rest for next tick.
    budget: usize,
}

impl<'a> WakeupScheduler<'a> {
    pub fn new(episodic: &'a dyn memory::EpisodicStore, llm: &'a dyn llm::LlmClient, budget: usize) -> Self {
        Self { sources: Vec::new(), episodic, llm, budget }
    }

    pub fn add_source(mut self, source: impl WakeupSource + 'a) -> Self {
        self.sources.push(Box::new(source));
        self
    }

    /// One scheduler tick - the "automatic wakeup" itself. Meant to be
    /// called from whatever real timer ends up driving it; safe to call
    /// repeatedly, since nothing here is stateful beyond what's already in
    /// the stores. If nothing's stale, it's a cheap no-op - no LLM call
    /// happens, same as `MemoryPipeline::run_once` skipping the model on
    /// an empty batch.
    pub async fn tick(&self, now: DateTime<Utc>) -> anyhow::Result<WakeupReport> {
        let mut reasons = Vec::new();
        for source in &self.sources {
            reasons.extend(source.scan(now).await?);
        }
        if reasons.is_empty() {
            return Ok(WakeupReport::default());
        }

        // most urgent first, then only act on as many as the budget
        // allows - "stale" just means eligible, urgency decides who
        // actually wins this cycle.
        reasons.sort_by(|a, b| b.urgency.partial_cmp(&a.urgency).unwrap());
        reasons.truncate(self.budget);

        let mut jobs_run = Vec::with_capacity(reasons.len());
        for reason in reasons {
            let message = compose_wakeup_message(self.llm, &reason).await?;

            // the assistant speaks first this turn - nothing precedes it
            // in the thread, which is the literal mechanical difference
            // between a reply and a proactive nudge.
            self.episodic
                .append(memory::Episode::new(memory::EpisodeRole::Assistant, message.clone()))
                .await?;

            jobs_run.push(WakeupJob { reason, message });
        }

        Ok(WakeupReport { jobs_run })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use memory::{EpisodicStore, Goal, GoalStore, InMemoryEpisodicStore, InMemoryGoalStore};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Same fake-model shape as `consolidation.rs`'s tests - a canned
    /// response plus a call counter, so "no stale goals -> no LLM call"
    /// is actually provable instead of assumed.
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

    #[test]
    fn urgency_rises_as_a_goal_goes_more_stale() {
        let mut fresher = Goal::new("user", "Practice mock interviews", 0.8, None, None);
        fresher.momentum.last_touched = Utc::now() - Duration::days(2);
        let mut staler = Goal::new("user", "Practice mock interviews", 0.8, None, None);
        staler.momentum.last_touched = Utc::now() - Duration::days(20);

        assert!(goal_urgency(&staler) > goal_urgency(&fresher));
    }

    #[test]
    fn a_close_deadline_raises_urgency_over_no_deadline() {
        let now = Utc::now();
        let mut with_deadline = Goal::new("user", "Ship the demo", 0.8, Some(now + Duration::days(1)), None);
        let mut without_deadline = Goal::new("user", "Ship the demo", 0.8, None, None);
        with_deadline.momentum.last_touched = now - Duration::days(10);
        without_deadline.momentum.last_touched = now - Duration::days(10);

        assert!(goal_urgency(&with_deadline) > goal_urgency(&without_deadline));
    }

    #[tokio::test]
    async fn a_quiet_goal_produces_a_message_the_assistant_sends_first() {
        let episodic = InMemoryEpisodicStore::new();
        let goals = InMemoryGoalStore::new();

        let mut goal = Goal::new("user", "Practice mock interviews", 0.8, None, None);
        goal.momentum.last_touched = Utc::now() - Duration::days(21);
        goals.insert(goal).await.unwrap();

        let llm = FakeLlm {
            response: "Hey - it's been a while since mock interviews. Want to pick it back up?".into(),
            calls: AtomicUsize::new(0),
        };
        let source = GoalWakeupSource { goals: &goals, subject: "user".into(), stale_floor: 0.1, cooldown: Duration::days(3) };
        let scheduler = WakeupScheduler::new(&episodic, &llm, 5).add_source(source);

        let report = scheduler.tick(Utc::now()).await.unwrap();

        assert_eq!(report.jobs_run.len(), 1);
        assert_eq!(llm.calls.load(Ordering::SeqCst), 1);

        let episodes = episodic.all().await.unwrap();
        assert_eq!(episodes.len(), 1);
        assert_eq!(
            episodes[0].role,
            memory::EpisodeRole::Assistant,
            "the assistant should speak first - no user message precedes this"
        );
    }

    #[tokio::test]
    async fn a_recently_nudged_goal_is_not_raised_again() {
        let episodic = InMemoryEpisodicStore::new();
        let goals = InMemoryGoalStore::new();
        let mut goal = Goal::new("user", "Practice mock interviews", 0.8, None, None);
        goal.momentum.last_touched = Utc::now() - Duration::days(21);
        goal.last_nudged = Some(Utc::now() - Duration::hours(5));
        goals.insert(goal).await.unwrap();

        let llm = FakeLlm { response: "unused".into(), calls: AtomicUsize::new(0) };
        let source = GoalWakeupSource { goals: &goals, subject: "user".into(), stale_floor: 0.1, cooldown: Duration::days(3) };
        let scheduler = WakeupScheduler::new(&episodic, &llm, 5).add_source(source);

        assert!(scheduler.tick(Utc::now()).await.unwrap().jobs_run.is_empty());
        assert_eq!(llm.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn goal_summary_carries_progress_and_deadline() {
        let mut goal = Goal::new("user", "Ship the demo", 0.8, Some(Utc::now() + Duration::days(2) + Duration::hours(1)), None);
        goal.progress = 0.4;
        let summary = goal_summary(&goal);
        assert!(summary.contains("\"Ship the demo\""), "{summary}");
        assert!(summary.contains("40% done"), "{summary}");
        assert!(summary.contains("due in 2 day(s)"), "{summary}");
    }

    #[tokio::test]
    async fn nothing_stale_means_no_llm_call_and_no_message() {
        let episodic = InMemoryEpisodicStore::new();
        let goals = InMemoryGoalStore::new();
        goals.insert(Goal::new("user", "Fresh goal", 0.5, None, None)).await.unwrap();

        let llm = FakeLlm { response: "shouldn't be used".into(), calls: AtomicUsize::new(0) };
        let source = GoalWakeupSource { goals: &goals, subject: "user".into(), stale_floor: 0.1, cooldown: Duration::days(3) };
        let scheduler = WakeupScheduler::new(&episodic, &llm, 5).add_source(source);

        let report = scheduler.tick(Utc::now()).await.unwrap();

        assert!(report.jobs_run.is_empty());
        assert_eq!(llm.calls.load(Ordering::SeqCst), 0, "nothing stale -> no reason to call the model");
        assert!(episodic.all().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn budget_caps_how_many_wakeups_fire_in_one_tick() {
        let episodic = InMemoryEpisodicStore::new();
        let goals = InMemoryGoalStore::new();

        let mut less_urgent = Goal::new("user", "Read a book", 0.3, None, None);
        less_urgent.momentum.last_touched = Utc::now() - Duration::days(8);
        let mut more_urgent = Goal::new("user", "Practice mock interviews", 0.9, None, None);
        more_urgent.momentum.last_touched = Utc::now() - Duration::days(30);
        let more_urgent_id = more_urgent.id;

        goals.insert(less_urgent).await.unwrap();
        goals.insert(more_urgent).await.unwrap();

        let llm = FakeLlm { response: "nudge".into(), calls: AtomicUsize::new(0) };
        let source = GoalWakeupSource { goals: &goals, subject: "user".into(), stale_floor: 0.1, cooldown: Duration::days(3) };
        let scheduler = WakeupScheduler::new(&episodic, &llm, 1).add_source(source);

        let report = scheduler.tick(Utc::now()).await.unwrap();

        assert_eq!(report.jobs_run.len(), 1, "budget of 1 should only let one wakeup through");
        assert_eq!(
            report.jobs_run[0].reason.related_id,
            Some(more_urgent_id),
            "the more urgent goal should win the single slot"
        );
    }

    #[tokio::test]
    async fn a_due_reminder_fires_exactly_once() {
        use memory::{InMemoryReminderStore, Reminder, ReminderStore};

        let episodic = InMemoryEpisodicStore::new();
        let reminders = InMemoryReminderStore::new();
        reminders
            .insert(Reminder::new("user", "stretch", Utc::now() - Duration::seconds(1)))
            .await
            .unwrap();

        let llm = FakeLlm { response: "Time to stretch!".into(), calls: AtomicUsize::new(0) };
        let source = ReminderWakeupSource { reminders: &reminders };
        let scheduler = WakeupScheduler::new(&episodic, &llm, 20).add_source(source);

        let first_tick = scheduler.tick(Utc::now()).await.unwrap();
        assert_eq!(first_tick.jobs_run.len(), 1);
        assert_eq!(episodic.all().await.unwrap().len(), 1);

        // a second tick right after should find nothing new to fire - the
        // whole point of a reminder is it happens once, not every tick.
        let second_tick = scheduler.tick(Utc::now()).await.unwrap();
        assert!(second_tick.jobs_run.is_empty());
        assert_eq!(llm.calls.load(Ordering::SeqCst), 1, "the model should only be asked to phrase this once");
        assert_eq!(episodic.all().await.unwrap().len(), 1, "no duplicate message on the second tick");
    }

    #[tokio::test]
    async fn a_reminder_not_yet_due_does_not_fire() {
        use memory::{InMemoryReminderStore, Reminder, ReminderStore};

        let episodic = InMemoryEpisodicStore::new();
        let reminders = InMemoryReminderStore::new();
        reminders
            .insert(Reminder::new("user", "stretch", Utc::now() + Duration::minutes(2)))
            .await
            .unwrap();

        let llm = FakeLlm { response: "shouldn't be used".into(), calls: AtomicUsize::new(0) };
        let source = ReminderWakeupSource { reminders: &reminders };
        let scheduler = WakeupScheduler::new(&episodic, &llm, 20).add_source(source);

        let report = scheduler.tick(Utc::now()).await.unwrap();
        assert!(report.jobs_run.is_empty());
        assert_eq!(llm.calls.load(Ordering::SeqCst), 0);
    }
}
