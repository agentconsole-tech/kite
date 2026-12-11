//! Bounded waits on work a task delegated.
//!
//! A manager that ends its turn with open children parks `blocked` and is
//! woken when a child reaches a stopping point
//! (`Engine::note_delegated_result`). That report doesn't exist when the child
//! can't move at all — no assignee, a paused or terminated agent, the backlog,
//! a run that never ends — and then the parent is blocked forever with nothing
//! on the Board's screens saying why. Delegating also makes the parent's own
//! result wait, so one stranded child freezes a whole branch of work.
//!
//! So every tick sweeps the parked waits (`OrgStore::delegation_waits`):
//!
//! - no open children left (a child was cancelled or unassigned, and the
//!   report never came) → wake the manager at once;
//! - a child that provably can't move → wake the manager now, at once;
//! - anything else → wake it once [`EngineConfig::delegation_wait_after`] has
//!   passed, and also report a delegated run older than
//!   [`EngineConfig::delegated_run_after`].
//!
//! Waking posts a System comment naming what stalled, then moves the parent to
//! `todo`, so the manager can reassign the child, take the work over or ask the
//! Board. The stamp is cleared by leaving `blocked`, so one park gets one wake;
//! a re-park starts a fresh window instead of nudging on every tick.

use std::time::Duration;

use org_core::{AgentStatus, Task, TaskStatus, Timestamp};
use org_store::waits::DelegatedChild;

use crate::{Engine, OrgEvent};

/// What a delegated child is doing, as far as the parent's wait is concerned.
enum Progress {
    /// A live run, or an idle agent the orchestrator can start.
    Moving,
    /// Should move on its own; only worth reporting once the window is spent.
    Waiting(String),
    /// Can't move without someone acting; never worth waiting for.
    Stuck(String),
}

impl Engine {
    /// Wake managers whose delegated work can no longer report back. Runs
    /// before the orchestrator picks ready work, so a woken manager can start
    /// in the same pass.
    pub(crate) fn settle_delegation_waits(&self) {
        let waits = match self.store.delegation_waits() {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!(target: "kite::org", "couldn't read delegated waits: {e}");
                return;
            }
        };
        if waits.is_empty() {
            return;
        }
        let now = self.store.now();
        let window = chrono::Duration::from_std(self.config.delegation_wait_after)
            .unwrap_or(chrono::Duration::MAX);
        for wait in waits {
            // A parent with a live run isn't parked any more; leave that run alone.
            if self
                .store
                .task_queue(&wait.parent.id)
                .map(|q| q.live_run_id.is_some())
                .unwrap_or(false)
            {
                continue;
            }
            if wait.children.is_empty() {
                self.wake_delegated(
                    &wait.parent,
                    "Nothing is left to wait on: the work you delegated has stopped. \
                     Review it, then finish this task.",
                );
                continue;
            }
            let expired = now.signed_duration_since(wait.waiting_since) >= window;
            let mut notes = Vec::new();
            let (mut stuck, mut waiting) = (false, false);
            for child in &wait.children {
                match progress(child, now, self.config.delegated_run_after) {
                    Progress::Moving => {}
                    Progress::Waiting(note) => {
                        waiting = true;
                        notes.push(note);
                    }
                    Progress::Stuck(note) => {
                        stuck = true;
                        notes.push(note);
                    }
                }
            }
            if !stuck && !(expired && waiting) {
                continue;
            }
            let body = format!(
                "Still waiting on the work you delegated: {}. Reassign it, do it yourself, \
                 or ask the Board to step in. This task was woken so a delegated wait can't \
                 last forever.",
                notes.join("; ")
            );
            self.wake_delegated(&wait.parent, &body);
        }
    }

    /// Post `body` on the parent and send it back to `todo` so its manager runs
    /// again. Moving out of `blocked` clears the wait stamp, so this can't
    /// repeat until the task parks again.
    fn wake_delegated(&self, parent: &Task, body: &str) {
        if let Err(e) = self
            .store
            .add_comment(&org_core::Actor::System, &parent.id, body, None)
        {
            tracing::warn!(target: "kite::org", "couldn't note the delegated wait on {}: {e}", parent.identifier);
            return;
        }
        match self
            .store
            .transition_task(&org_core::Actor::System, &parent.id, TaskStatus::Todo, None)
        {
            Ok(_) => {
                self.emit(OrgEvent::Task(parent.id.clone()));
                self.poke();
            }
            Err(e) => tracing::debug!(
                target: "kite::org",
                "couldn't wake {} after its delegated wait: {e}",
                parent.identifier
            ),
        }
    }
}

/// Whether a child can still move, and the Board-facing sentence when it can't.
fn progress(child: &DelegatedChild, now: Timestamp, run_after: Duration) -> Progress {
    let id = &child.task.identifier;
    if child.task.assignee_agent_id.is_none() {
        return Progress::Stuck(format!("{id} has no one assigned"));
    }
    match child.agent_status {
        None | Some(AgentStatus::Terminated) => {
            return Progress::Stuck(format!("{id}'s agent is gone"));
        }
        _ => {}
    }
    // Backlog is never started by the orchestrator, so it needs a decision.
    if child.task.status == TaskStatus::Backlog {
        return Progress::Stuck(format!("{id} is in the backlog, so it never starts"));
    }
    match child.agent_status {
        Some(AgentStatus::Paused) => Progress::Waiting(format!("{id}'s agent is paused")),
        Some(AgentStatus::PendingApproval) => {
            Progress::Waiting(format!("{id}'s agent is waiting for approval"))
        }
        Some(AgentStatus::Error) => Progress::Waiting(format!("{id}'s agent stopped with an error")),
        _ => match child.run_started_at {
            Some(start) if now.signed_duration_since(start) >= span(run_after) => {
                Progress::Waiting(format!("{id} has been running for {}", ago(now - start)))
            }
            Some(_) => Progress::Moving,
            None if child.task.status == TaskStatus::InProgress => {
                Progress::Waiting(format!("{id} is in progress but has no run"))
            }
            None => Progress::Waiting(format!("{id} hasn't started")),
        },
    }
}

fn span(d: Duration) -> chrono::Duration {
    chrono::Duration::from_std(d).unwrap_or(chrono::Duration::MAX)
}

/// "45m" or "3h", for the note.
fn ago(d: chrono::Duration) -> String {
    let minutes = d.num_minutes().max(1);
    if minutes < 60 {
        format!("{minutes}m")
    } else {
        format!("{}h", minutes / 60)
    }
}

impl Engine {
    /// Break review deadlocks: a child in review whose blocked parent is the
    /// one that must review it, and that parent is itself reachable from the
    /// child's chain of waits.
    ///
    /// This is a loop, not a slow wait: A parks on B's task, B is blocked by C,
    /// C is in review waiting for A's review, and A can't be woken by a report
    /// because C's answer is A's own run. Waking the parent (with the cycle
    /// named) is the one move that can clear it, so it isn't based on elapsed
    /// time: it happens the first tick the cycle exists.
    ///
    /// One wake per review version: if the manager parks again before the
    /// child moves, it isn't woken for the same child again.
    pub(crate) fn settle_review_deadlocks(&self) {
        let deadlocks = match self.store.review_deadlocks() {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(target: "kite::org", "couldn't read review deadlocks: {e}");
                return;
            }
        };
        let live: std::collections::HashSet<(org_core::Id, org_core::Id, i64)> = deadlocks
            .iter()
            .map(|d| (d.parent.id.clone(), d.child.id.clone(), d.child.status_version))
            .collect();
        let mut woken = self
            .woken_reviews
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // Cycles that went away can wake again if they come back.
        woken.retain(|key| live.contains(key));
        let mut woken_parents = std::collections::HashSet::new();
        for deadlock in deadlocks {
            let key = (
                deadlock.parent.id.clone(),
                deadlock.child.id.clone(),
                deadlock.child.status_version,
            );
            if woken.contains(&key) {
                continue;
            }
            // Already running: its next turn carries the note; check again when it parks.
            if self
                .store
                .task_queue(&deadlock.parent.id)
                .map(|q| q.live_run_id.is_some())
                .unwrap_or(false)
            {
                continue;
            }
            // One wake per parent per pass: the first note is enough.
            if !woken_parents.insert(deadlock.parent.id.clone()) {
                woken.insert(key);
                continue;
            }
            let body = format!(
                "Deadlock: {} is in review and needs your review, and the chain {} waits on it. \
                 Waiting can't clear this, so this task was woken: review {} now (comment on it or \
                 send it back), then continue.",
                deadlock.child.identifier,
                deadlock.chain.join(" → "),
                deadlock.child.identifier
            );
            self.wake_delegated(&deadlock.parent, &body);
            woken.insert(key);
        }
    }
}
