//! The three background loops, started once by [`Brain::start_loops`].
//! Each logs and skips a tick on failure rather than retrying immediately.
//! Anything they post lands in the thread as an assistant episode with no
//! user message before it (Brain "speaking first"), and is announced on
//! [`Brain::subscribe`] so the app can push it to the UI.

use std::sync::{Arc, Weak};
use std::time::Duration;

use chrono::{DateTime, Local, Timelike, Utc};
use memory::GoalStore;
use pipeline::{GoalWakeupSource, MemoryPipeline, ReminderWakeupSource, WakeupReport, WakeupScheduler};

use crate::goals::{GOAL_SUBJECT, QUIET_FLOOR};
use crate::{Brain, Proactive, ProactiveKind};

/// How often the goal wakeup loop looks. Cheap: an empty look is one
/// SQLite read and no LLM call.
const GOAL_TICK: Duration = Duration::from_secs(15 * 60);
/// One goal isn't brought up again for this long.
const GOAL_COOLDOWN_HOURS: i64 = 72;
/// At most one goal nudge (any goal) per this many hours.
const GOAL_SPACING_HOURS: i64 = 4;
/// Goal nudges only go out between these local hours (09:00–20:59).
/// Reminders ignore this: the user picked their time.
const GOAL_HOURS: std::ops::Range<u32> = 9..21;
/// Longest wait between reminder ticks while they keep failing. Keeps a
/// broken LLM (not signed in, CLI missing) from being retried every 10s
/// forever: the wait doubles per consecutive failure, up to this.
const WAKEUP_MAX_BACKOFF: Duration = Duration::from_secs(15 * 60);

impl Brain {
    /// Spawns the reminder (10s), goal wakeup (15 min) and consolidation
    /// (5 min) loops on the current tokio runtime. Call once. (Timed and
    /// repeating work is the agent Scheduler's job — `agent-runtime`.)
    ///
    /// The loops hold only a [`Weak`] reference: when the last `Arc<Brain>`
    /// goes away (app quit, or a Brain reopened over the same database) they
    /// stop at the next tick instead of outliving it and posting twice.
    pub fn start_loops(self: &Arc<Self>) {
        if !self.claim_loops() {
            tracing::debug!("brain loops already started");
            return;
        }
        let brain = Arc::downgrade(self);
        tokio::spawn(wakeup_loop(brain.clone()));
        tokio::spawn(goal_loop(brain.clone()));
        tokio::spawn(consolidation_loop(brain));
    }

    /// True the first time only: the guard that keeps two `start_loops`
    /// calls from spawning two of every loop.
    fn claim_loops(&self) -> bool {
        !self.loops_started.swap(true, std::sync::atomic::Ordering::SeqCst)
    }

    fn announce(&self, kind: ProactiveKind, report: &WakeupReport) {
        for job in &report.jobs_run {
            // No receiver (app UI not listening yet) is fine: it's saved.
            let _ = self.events.send(Proactive { kind, text: job.message.clone() });
        }
    }

    /// One goal wakeup pass: if the window is open, nudge the single most
    /// urgent quiet goal that hasn't been nudged in [`GOAL_COOLDOWN_HOURS`],
    /// record the nudge on it, and announce it.
    pub(crate) async fn goal_tick(&self, now: DateTime<Utc>, local_hour: u32) -> anyhow::Result<WakeupReport> {
        let last_any = self.goal.all().await?.into_iter().filter_map(|g| g.last_nudged).max();
        if !goal_window_open(now, local_hour, last_any) {
            return Ok(WakeupReport::default());
        }
        let source = GoalWakeupSource {
            goals: &self.goal,
            subject: GOAL_SUBJECT.to_string(),
            stale_floor: QUIET_FLOOR,
            cooldown: chrono::Duration::hours(GOAL_COOLDOWN_HOURS),
        };
        let llm = self.quick_llm();
        let report = WakeupScheduler::new(&self.store, llm.as_ref(), 1).add_source(source).tick(now).await?;
        for job in &report.jobs_run {
            let Some(id) = job.reason.related_id else { continue };
            if let Some(mut goal) = self.goal.get(id).await? {
                goal.last_nudged = Some(now);
                self.goal.save(goal).await?;
            }
        }
        self.announce(ProactiveKind::Goal, &report);
        Ok(report)
    }
}

/// Goal nudges go out only during [`GOAL_HOURS`] and at most one per
/// [`GOAL_SPACING_HOURS`] across all goals, so several stale goals don't
/// arrive one after another.
fn goal_window_open(now: DateTime<Utc>, local_hour: u32, last_any_nudge: Option<DateTime<Utc>>) -> bool {
    GOAL_HOURS.contains(&local_hour)
        && last_any_nudge.is_none_or(|at| now - at >= chrono::Duration::hours(GOAL_SPACING_HOURS))
}

/// A periodic tick that **skips** ticks missed while work was running.
/// The default (`Burst`) would fire once for every missed tick as soon as
/// the work finished, turning a slow tick into a run of back-to-back LLM
/// calls; `Skip` runs the overdue work once and waits for the next period.
fn ticker(period: Duration) -> tokio::time::Interval {
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

fn ticker_at(start: tokio::time::Instant, period: Duration) -> tokio::time::Interval {
    let mut interval = tokio::time::interval_at(start, period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

/// Wait before retrying a failed reminder tick. Doubles per consecutive
/// failure (10s, 20s, 40s, …) and caps at [`WAKEUP_MAX_BACKOFF`], with up to
/// +20% jitter so several failing ticks don't line up. Always ≤ the cap.
fn wakeup_backoff(consecutive_failures: u32) -> Duration {
    let exp = consecutive_failures.clamp(1, 8) - 1; // 1×, 2×, 4× … 128×
    let base = (Duration::from_secs(10).as_millis() as u64) << exp;
    let capped = base.min(WAKEUP_MAX_BACKOFF.as_millis() as u64);
    let jitter = (capped / 5).max(1);
    // Cheap entropy without a dependency: nanoseconds of the wall clock.
    let spread = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0)
        % (jitter + 1);
    Duration::from_millis((capped + spread).min(WAKEUP_MAX_BACKOFF.as_millis() as u64))
}

/// Due reminders → a composed message. Frequent enough that "in 2 minutes"
/// feels like 2 minutes; an empty tick makes no LLM call. Repeated failures
/// back off instead of hammering the LLM every 10 seconds.
async fn wakeup_loop(brain: Weak<Brain>) {
    let mut interval = ticker(Duration::from_secs(10));
    let mut failures: u32 = 0;
    loop {
        interval.tick().await;
        // No Brain left (app quit or reopened): stop instead of running on.
        let Some(brain) = brain.upgrade() else { return };
        // Scoped so the scheduler's borrow of `brain` ends before the error
        // path releases (and possibly sleeps without) it.
        let result = {
            let source = ReminderWakeupSource { reminders: &brain.reminders };
            let llm = brain.quick_llm();
            let scheduler = WakeupScheduler::new(&brain.store, llm.as_ref(), 20).add_source(source);
            scheduler.tick(Utc::now()).await
        };
        match result {
            Ok(report) => {
                failures = 0;
                brain.announce(ProactiveKind::Reminder, &report);
            }
            Err(e) => {
                failures = failures.saturating_add(1);
                let delay = wakeup_backoff(failures);
                tracing::error!(
                    "wakeup tick failed ({failures} in a row), retrying in {delay:?}: {e:#}"
                );
                // Don't hold the Brain across the wait: a shut-down or
                // reopened Brain must be able to go away/restart now.
                drop(brain);
                tokio::time::sleep(delay).await;
            }
        }
    }
}

/// Quiet goals → at most one nudge per tick. The first look waits a
/// minute so opening Kite doesn't greet the user with a nudge mid-startup.
async fn goal_loop(brain: Weak<Brain>) {
    let start = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut interval = ticker_at(start, GOAL_TICK);
    loop {
        interval.tick().await;
        let Some(brain) = brain.upgrade() else { return };
        if let Err(e) = brain.goal_tick(Utc::now(), Local::now().hour()).await {
            tracing::error!("goal wakeup tick failed: {e:#}");
        }
    }
}

/// Every 5 minutes: unconsolidated episodes → facts, patterns and goals
/// (one LLM call when there's anything new). Coarser than the reminder loop
/// because a non-empty tick always costs an LLM call.
async fn consolidation_loop(brain: Weak<Brain>) {
    let mut interval = ticker(Duration::from_secs(300));
    loop {
        interval.tick().await;
        let Some(brain) = brain.upgrade() else { return };
        let llm = brain.quick_llm();
        let pipeline = MemoryPipeline::new(&brain.store, &brain.semantic, &brain.procedural, llm.as_ref())
            .with_goals(&brain.goal);
        if let Err(e) = pipeline.run_once().await {
            tracing::error!("consolidation tick failed: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm::FixedResponseClient;
    use memory::Goal;

    #[test]
    fn loops_are_claimed_once() {
        let dir = std::env::temp_dir().join(format!("brain-loop-claim-{}", uuid::Uuid::new_v4()));
        let brain = Brain::open_with(
            &dir,
            Box::new(FixedResponseClient::new("hi")),
            Some("Fake"),
        )
        .unwrap();
        assert!(brain.claim_loops(), "first call starts the loops");
        assert!(!brain.claim_loops(), "second call must not spawn a second set");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn tickers_skip_missed_ticks_instead_of_bursting() {
        use tokio::time::MissedTickBehavior;
        assert!(matches!(
            ticker(Duration::from_secs(10)).missed_tick_behavior(),
            MissedTickBehavior::Skip
        ));
        assert!(matches!(
            ticker_at(
                tokio::time::Instant::now() + Duration::from_secs(1),
                GOAL_TICK
            )
            .missed_tick_behavior(),
            MissedTickBehavior::Skip
        ));
    }

    #[test]
    fn wakeup_backoff_doubles_and_is_capped() {
        // First retry waits the tick period at least, and 20% more at most.
        assert!(wakeup_backoff(1) >= Duration::from_secs(10));
        assert!(wakeup_backoff(1) <= Duration::from_secs(12));
        // Each consecutive failure waits longer than the one before.
        assert!(wakeup_backoff(2) > wakeup_backoff(1));
        assert!(wakeup_backoff(3) > wakeup_backoff(2));
        // However long the failure streak, a retry is never sooner than the
        // tick period and never later than the cap.
        for failures in 1..=1_000 {
            let delay = wakeup_backoff(failures);
            assert!(delay >= Duration::from_secs(10), "failure {failures}");
            assert!(delay <= WAKEUP_MAX_BACKOFF, "failure {failures}");
        }
        assert_eq!(wakeup_backoff(8), WAKEUP_MAX_BACKOFF);
        assert_eq!(wakeup_backoff(u32::MAX), WAKEUP_MAX_BACKOFF);
    }

    #[test]
    fn the_goal_window_respects_hours_and_spacing() {
        let now = Utc::now();
        assert!(goal_window_open(now, 10, None));
        assert!(!goal_window_open(now, 8, None), "too early");
        assert!(!goal_window_open(now, 21, None), "too late");
        assert!(!goal_window_open(now, 10, Some(now - chrono::Duration::hours(1))));
        assert!(goal_window_open(now, 10, Some(now - chrono::Duration::hours(4))));
    }

    #[tokio::test]
    async fn a_quiet_goal_is_nudged_once_recorded_and_announced() {
        let dir = std::env::temp_dir().join(format!("brain-goal-loop-{}", uuid::Uuid::new_v4()));
        let brain = Brain::open_with(&dir, Box::new(FixedResponseClient::new("How's the beta going?")), Some("Fake")).unwrap();
        let mut events = brain.subscribe();
        let mut goal = Goal::new(GOAL_SUBJECT, "Ship the beta", 0.8, None, None);
        goal.momentum.last_touched = Utc::now() - chrono::Duration::days(20);
        let id = goal.id;
        brain.goal.insert(goal).await.unwrap();

        let now = Utc::now();
        assert!(brain.goal_tick(now, 7).await.unwrap().jobs_run.is_empty(), "outside hours, nothing");
        let report = brain.goal_tick(now, 10).await.unwrap();
        assert_eq!(report.jobs_run.len(), 1);
        assert_eq!(events.try_recv().unwrap(), Proactive { kind: ProactiveKind::Goal, text: "How's the beta going?".into() });
        assert_eq!(brain.goal.get(id).await.unwrap().unwrap().last_nudged, Some(now));
        assert_eq!(brain.messages().await.unwrap().len(), 1, "saved as an assistant message");

        // Same goal, later the same day: spacing and cooldown both hold it back.
        let later = now + chrono::Duration::hours(5);
        assert!(brain.goal_tick(later, 15).await.unwrap().jobs_run.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
