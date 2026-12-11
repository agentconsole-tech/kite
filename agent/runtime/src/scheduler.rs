//! Scheduled agent runs (PLAN Phase 5, PRD §7.3 / SC-1…SC-6).
//!
//! A schedule = "run this prompt in this project, as this account, on this
//! recurrence". The engine lives here (not in `brain`) because a run *is*
//! an agent turn, and agent turns run in this process.
//!
//! - **Tick** every [`TICK`] while Kite is open (SC-1: runs only while the
//!   Mac is awake and Kite is open — said plainly in the UI).
//! - **Each run starts a fresh chat** in the project ("<title> · 26 Oct"),
//!   sends the prompt through the normal [`AgentRuntime::send`] path, and
//!   is closed by [`AgentRuntime::settle`] when that chat's turn ends —
//!   status Done / Failed from the turn, the chat linked from History.
//! - **Missed runs (SC-5):** an occurrence less than [`CATCH_UP`] late runs
//!   once; older ones are recorded as Skipped. Either way the schedule
//!   advances from its *planned* time, so it never drifts and never
//!   replays a backlog.
//! - **At most [`MAX_CONCURRENT_RUNS`]** run at once; extra due schedules
//!   wait for the next tick (they're still due).
//! - **Low battery (SC-6):** below [`LOW_BATTERY_PERCENT`] on battery
//!   power, no runs start; the host is told once per low-battery spell.
//! - **Keep awake (5.e):** while any agent turn is running (scheduled or
//!   not), a supervised `caffeinate -i` holds off idle sleep; it's killed
//!   when the last turn ends. Controlled by `AgentSettings::keep_awake`.

use std::sync::Arc;
use std::time::Duration as StdDuration;

use agent_core::{RunStatus, Schedule, ScheduleRun, UserInput};
use agent_supervisor::SpawnSpec;
use chrono::{DateTime, Duration, Utc};

use crate::AgentRuntime;

/// How often due schedules are checked.
pub const TICK: StdDuration = StdDuration::from_secs(30);

/// The tick timer. `Skip` (not the default `Burst`): if a pass ran long,
/// run the overdue pass once and wait for the next tick instead of firing
/// once for every missed tick back-to-back.
fn ticker() -> tokio::time::Interval {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}
/// How late an occurrence may run before it's skipped instead (SC-5).
pub const CATCH_UP: Duration = Duration::hours(6);
pub const MAX_CONCURRENT_RUNS: u64 = 2;
pub const LOW_BATTERY_PERCENT: u8 = 10;

/// Battery reading (from `pmset` on macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub on_battery: bool,
}

impl Battery {
    pub fn is_low(&self) -> bool {
        self.on_battery && self.percent < LOW_BATTERY_PERCENT
    }
}

/// Read the battery via `pmset -g batt`. `None` on desktops/unknown.
pub fn read_battery() -> Option<Battery> {
    let out = std::process::Command::new("pmset")
        .args(["-g", "batt"])
        .output()
        .ok()?;
    parse_pmset(&String::from_utf8_lossy(&out.stdout))
}

/// `Now drawing from 'Battery Power'\n -InternalBattery-0 (id=…)\t8%; discharging; …`
pub fn parse_pmset(s: &str) -> Option<Battery> {
    let on_battery = s.contains("'Battery Power'");
    let pct = s
        .split(|c: char| c == '\t' || c == ' ')
        .find_map(|tok| tok.strip_suffix("%;"))?;
    Some(Battery {
        percent: pct.parse().ok()?,
        on_battery,
    })
}

/// What one tick did (for tests and logs).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TickReport {
    pub started: usize,
    pub skipped: usize,
    pub waiting: usize,
    pub paused_for_battery: bool,
}

impl AgentRuntime {
    /// Start only the housekeeping half of the tick (expiring idle warm
    /// processes) every [`TICK`], without running schedules. Kite uses this
    /// since its Scheduler page was removed (2026-11-06): saved schedules
    /// must not fire with no screen to see or stop them. Call once.
    pub fn start_housekeeping(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        if self
            .housekeeping_started
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            // Already running: hand back a finished handle rather than a
            // second loop. (Awaiting it still returns at once, as callers do.)
            return tokio::spawn(async {});
        }
        let rt = self.clone();
        tokio::spawn(async move {
            let mut interval = ticker();
            loop {
                interval.tick().await;
                rt.expire_warm(crate::warm::WARM_IDLE).await;
            }
        })
    }

    /// Start the background tick loop (call once, inside a Tokio runtime).
    pub fn start_scheduler(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        if self
            .scheduler_started
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return tokio::spawn(async {});
        }
        let rt = self.clone();
        tokio::spawn(async move {
            let mut interval = ticker();
            loop {
                interval.tick().await; // first tick fires immediately: catch up on launch
                rt.scheduler_tick(Utc::now()).await;
            }
        })
    }

    /// One pass over due schedules at `now`.
    pub async fn scheduler_tick(self: &Arc<Self>, now: DateTime<Utc>) -> TickReport {
        // One pass at a time: two overlapping ticks would both read the same
        // due occurrence and start it twice.
        let _tick = self.tick_gate.lock().await;
        // Housekeeping that rides the same 30s tick.
        self.expire_warm(crate::warm::WARM_IDLE).await;
        let mut report = TickReport::default();
        let Ok(due) = self.store.due_schedules(now) else {
            return report;
        };
        if due.is_empty() {
            return report;
        }

        let battery = (self.battery_probe.lock().unwrap())();
        if battery.is_some_and(|b| b.is_low()) {
            report.paused_for_battery = true;
            let first_notice = !self
                .battery_paused
                .swap(true, std::sync::atomic::Ordering::SeqCst);
            if first_notice {
                self.sink
                    .scheduler_paused(battery.map(|b| b.percent).unwrap_or(0));
            }
            report.waiting = due.len();
            return report;
        }
        self.battery_paused
            .store(false, std::sync::atomic::Ordering::SeqCst);

        for schedule in due {
            let Some(planned) = schedule.next_run_at else {
                continue;
            };
            if now - planned > CATCH_UP {
                // Advance before recording the skip: if the write fails, the
                // occurrence stays due and the next tick retries the write
                // instead of recording a second Skipped run every 30s.
                if self
                    .store
                    .advance_schedule(&schedule.id, planned, now)
                    .is_err()
                {
                    report.waiting += 1;
                    continue;
                }
                let note = format!(
                    "Missed: Kite wasn't open (more than {} hours late)",
                    CATCH_UP.num_hours()
                );
                let _ =
                    self.store
                        .begin_run(&schedule, planned, RunStatus::Skipped, Some(note), false);
                report.skipped += 1;
                continue;
            }
            // A failed count must not look like "no runs going": failing
            // closed keeps us under MAX_CONCURRENT_RUNS instead of over it.
            let running = match self.store.running_runs() {
                Ok(n) => n,
                Err(_) => {
                    report.waiting += 1;
                    continue;
                }
            };
            if running >= MAX_CONCURRENT_RUNS {
                // Still due: this occurrence waits for the next tick.
                report.waiting += 1;
                continue;
            }
            // Advance first so a slow start can never fire it twice; a
            // failed write means we leave it due rather than start it now
            // and start it again on the next tick.
            if self
                .store
                .advance_schedule(&schedule.id, planned, now)
                .is_err()
            {
                report.waiting += 1;
                continue;
            }
            if self.start_run(&schedule, planned, false).await.is_ok() {
                report.started += 1;
            }
        }
        self.sink.schedules_changed();
        report
    }

    /// "Run now" from the UI: an extra run that doesn't move the schedule.
    pub async fn run_schedule_now(
        self: &Arc<Self>,
        schedule_id: &str,
    ) -> Result<ScheduleRun, String> {
        let schedule = self
            .store
            .get_schedule(schedule_id)
            .map_err(|e| e.to_string())?;
        let run = self.start_run(&schedule, Utc::now(), true).await?;
        self.sink.schedules_changed();
        Ok(run)
    }

    /// Create the run's chat and send the prompt. The run is closed later
    /// by `settle` (or right here if sending fails).
    async fn start_run(
        self: &Arc<Self>,
        s: &Schedule,
        scheduled_for: DateTime<Utc>,
        manual: bool,
    ) -> Result<ScheduleRun, String> {
        let err = |e: agent_store::StoreError| e.to_string();
        let run = self
            .store
            .begin_run(s, scheduled_for, RunStatus::Running, None, manual)
            .map_err(err)?;
        let result: Result<ScheduleRun, String> = async {
            let chat = self
                .store
                .create_chat(&s.project_id, crate::DEFAULT_PROVIDER)
                .map_err(err)?;
            let title = format!("{} · {}", s.title, chrono::Local::now().format("%-d %b"));
            self.store.rename_chat(&chat.id, &title).map_err(err)?;
            self.store
                .set_chat_account(&chat.id, &s.account_id)
                .map_err(err)?;
            self.store
                .set_chat_model(&chat.id, s.model.as_deref())
                .map_err(err)?;
            let chat = self
                .store
                .set_chat_permission_mode(&chat.id, s.permission_mode)
                .map_err(err)?;
            let run = self.store.set_run_chat(&run.id, &chat.id).map_err(err)?;
            self.sink.chat_updated(&chat);
            self.send(&chat.id, UserInput::plain(&s.prompt)).await?;
            Ok(run)
        }
        .await;
        if let Err(e) = &result {
            let _ = self
                .store
                .finish_run(&run.id, RunStatus::Failed, Some(e.clone()));
        }
        result
    }

    /// Hold or release `caffeinate -i` to match whether any agent is busy.
    pub(crate) async fn sync_keep_awake(&self) {
        // Take our lock *before* reading who's busy: reading first let a
        // finishing chat act on a stale "nobody busy" after another chat
        // had just started, and kill caffeinate mid-run.
        let mut guard = self.keep_awake.lock().await;
        let busy = !self.busy.lock().unwrap().is_empty();
        let wanted = busy
            && self
                .store
                .agent_settings()
                .map(|s| s.keep_awake)
                .unwrap_or(true);
        match (wanted, guard.is_some()) {
            (true, false) => {
                let spec = SpawnSpec {
                    label: "keep Mac awake while agents work".into(),
                    program: "/usr/bin/caffeinate".into(),
                    args: vec!["-i".into()],
                    ..Default::default()
                };
                // No caffeinate (non-macOS / sandboxed): just don't hold sleep.
                *guard = self.supervisor.spawn(spec).ok();
            }
            (false, true) => {
                if let Some(child) = guard.take() {
                    child.kill().await;
                }
            }
            _ => {}
        }
    }

    /// Replace the battery reader (tests; platforms without `pmset`).
    pub fn set_battery_probe(&self, probe: impl Fn() -> Option<Battery> + Send + Sync + 'static) {
        *self.battery_probe.lock().unwrap() = Box::new(probe);
    }

    pub fn keeping_awake(&self) -> bool {
        self.keep_awake
            .try_lock()
            .map(|g| g.is_some())
            .unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ticker_skips_missed_ticks_instead_of_bursting() {
        assert!(matches!(
            ticker().missed_tick_behavior(),
            tokio::time::MissedTickBehavior::Skip
        ));
    }

    #[test]
    fn parses_pmset_output() {
        let on_batt = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1234)\t8%; discharging; 0:21 remaining present: true\n";
        assert_eq!(
            parse_pmset(on_batt),
            Some(Battery {
                percent: 8,
                on_battery: true
            })
        );
        assert!(parse_pmset(on_batt).unwrap().is_low());
        let charging = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1234)\t5%; charging; 2:00 remaining present: true\n";
        assert!(
            !parse_pmset(charging).unwrap().is_low(),
            "charging never pauses"
        );
        assert_eq!(
            parse_pmset("Now drawing from 'AC Power'\n"),
            None,
            "desktop Mac"
        );
    }
}
