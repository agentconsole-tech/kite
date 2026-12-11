//! Reminders: a specific, time-boxed instance of "wake up and tell the
//! user something" — the difference between "message me in 2 minutes" and
//! `Goal`'s "you've gone quiet on this for a week". A goal's momentum
//! decides staleness on its own from elapsed effort; a reminder has no
//! momentum at all — it's silent until `fire_at`, then it's due, once,
//! and never again (no decay, no reinforcement; a reminder isn't a memory
//! that fades, it's a one-shot instruction).
//!
//! Deliberately not modeled as a `Goal` with a very short deadline — a
//! goal is something being pursued, with progress and importance; a
//! reminder is a flat instruction with nothing to track. Forcing one
//! shape to cover both would mean either goals grow a `fire_at` nobody
//! else needs, or reminders grow a `progress`/`importance` nobody sets.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reminder {
    pub id: Uuid,

    /// Who asked for this — "user", same loose convention as everywhere
    /// else in this crate.
    pub subject: String,

    /// What to say when this fires — handed to whatever composes the
    /// actual outbound message, the same role `WakeupReason::summary`
    /// plays elsewhere.
    pub message: String,

    pub fire_at: DateTime<Utc>,

    /// Has this already gone out? A reminder that's fired sits around as
    /// history (never deleted, same philosophy as a superseded `Fact`) but
    /// is never eligible to fire again.
    pub fired: bool,

    pub created_at: DateTime<Utc>,
}

impl Reminder {
    pub fn new(subject: impl Into<String>, message: impl Into<String>, fire_at: DateTime<Utc>) -> Self {
        Self {
            id: Uuid::new_v4(),
            subject: subject.into(),
            message: message.into(),
            fire_at,
            fired: false,
            created_at: Utc::now(),
        }
    }
}

/// Storage port for reminders.
#[async_trait::async_trait]
pub trait ReminderStore: Send + Sync {
    async fn insert(&self, reminder: Reminder) -> anyhow::Result<()>;

    /// Unfired reminders whose `fire_at` has already passed. Doesn't mark
    /// anything as fired itself — that's the separate, explicit
    /// `mark_fired`, so a caller decides when "reported as due" actually
    /// becomes "handled".
    async fn due(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<Reminder>>;

    async fn mark_fired(&self, id: Uuid) -> anyhow::Result<()>;

    async fn all(&self) -> anyhow::Result<Vec<Reminder>>;
}

pub struct InMemoryReminderStore {
    reminders: tokio::sync::Mutex<Vec<Reminder>>,
}

impl Default for InMemoryReminderStore {
    fn default() -> Self {
        Self {
            reminders: tokio::sync::Mutex::new(Vec::new()),
        }
    }
}

impl InMemoryReminderStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait::async_trait]
impl ReminderStore for InMemoryReminderStore {
    async fn insert(&self, reminder: Reminder) -> anyhow::Result<()> {
        self.reminders.lock().await.push(reminder);
        Ok(())
    }

    async fn due(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<Reminder>> {
        Ok(self
            .reminders
            .lock()
            .await
            .iter()
            .filter(|r| !r.fired && r.fire_at <= now)
            .cloned()
            .collect())
    }

    async fn mark_fired(&self, id: Uuid) -> anyhow::Result<()> {
        let mut guard = self.reminders.lock().await;
        if let Some(r) = guard.iter_mut().find(|r| r.id == id) {
            r.fired = true;
        }
        Ok(())
    }

    async fn all(&self) -> anyhow::Result<Vec<Reminder>> {
        Ok(self.reminders.lock().await.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[tokio::test]
    async fn a_future_reminder_is_not_due_yet() {
        let store = InMemoryReminderStore::new();
        store
            .insert(Reminder::new("user", "stretch", Utc::now() + Duration::minutes(2)))
            .await
            .unwrap();

        assert!(store.due(Utc::now()).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_past_reminder_is_due() {
        let store = InMemoryReminderStore::new();
        store
            .insert(Reminder::new("user", "stretch", Utc::now() - Duration::seconds(1)))
            .await
            .unwrap();

        assert_eq!(store.due(Utc::now()).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn marking_fired_removes_it_from_due_without_deleting_it() {
        let store = InMemoryReminderStore::new();
        let reminder = Reminder::new("user", "stretch", Utc::now() - Duration::seconds(1));
        let id = reminder.id;
        store.insert(reminder).await.unwrap();

        store.mark_fired(id).await.unwrap();

        assert!(store.due(Utc::now()).await.unwrap().is_empty());
        assert_eq!(store.all().await.unwrap().len(), 1, "fired reminders stick around as history");
    }
}
