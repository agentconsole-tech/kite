//! SQLite-backed reminders. Brain used an in-memory store until M7, so quitting Kite dropped every
//! pending "message me in 2 minutes". This keeps them in the same `brain.sqlite3` as the rest of
//! memory, and the reminder loop reads the same rows after a restart.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use memory::{Reminder, ReminderStore};
use rusqlite::params;
use sqlite::SqliteClient;
use uuid::Uuid;

use crate::sqlite_support::run_blocking;

pub struct SqliteReminderStore {
    client: Arc<SqliteClient>,
}

impl SqliteReminderStore {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent)?;
        }
        let client = SqliteClient::open(path)?;
        client.lock().execute(
            "CREATE TABLE IF NOT EXISTS reminders (
                id         TEXT PRIMARY KEY,
                subject    TEXT NOT NULL,
                message    TEXT NOT NULL,
                fire_at    TEXT NOT NULL,
                fired      INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            )",
            [],
        )?;
        Ok(Self { client: Arc::new(client) })
    }
}

fn row_to_reminder(row: &rusqlite::Row) -> rusqlite::Result<Reminder> {
    let id: String = row.get(0)?;
    let subject: String = row.get(1)?;
    let message: String = row.get(2)?;
    let fire_at: String = row.get(3)?;
    let fired: i64 = row.get(4)?;
    let created_at: String = row.get(5)?;
    let id = Uuid::parse_str(&id).map_err(|e| rusqlite::Error::InvalidColumnType(0, format!("bad uuid: {e}"), rusqlite::types::Type::Text))?;
    let parse = |s: String, i: usize| DateTime::parse_from_rfc3339(&s).map(|d| d.with_timezone(&Utc)).map_err(|e| rusqlite::Error::InvalidColumnType(i, format!("bad timestamp: {e}"), rusqlite::types::Type::Text));
    Ok(Reminder { id, subject, message, fire_at: parse(fire_at, 3)?, fired: fired != 0, created_at: parse(created_at, 5)? })
}

const COLS: &str = "id, subject, message, fire_at, fired, created_at";

#[async_trait]
impl ReminderStore for SqliteReminderStore {
    async fn insert(&self, reminder: Reminder) -> anyhow::Result<()> {
        let client = self.client.clone();
        run_blocking(move || {
            client.lock().execute(
                "INSERT OR REPLACE INTO reminders (id, subject, message, fire_at, fired, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![reminder.id.to_string(), reminder.subject, reminder.message, reminder.fire_at.to_rfc3339(), reminder.fired as i64, reminder.created_at.to_rfc3339()],
            )?;
            Ok(())
        })
        .await
    }

    async fn due(&self, now: DateTime<Utc>) -> anyhow::Result<Vec<Reminder>> {
        let client = self.client.clone();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {COLS} FROM reminders WHERE fired = 0 AND fire_at <= ?1 ORDER BY fire_at ASC");
            let mut stmt = conn.prepare(&sql)?;
            Ok(stmt.query_map([now.to_rfc3339()], row_to_reminder)?.collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }

    async fn mark_fired(&self, id: Uuid) -> anyhow::Result<()> {
        let client = self.client.clone();
        run_blocking(move || {
            client.lock().execute("UPDATE reminders SET fired = 1 WHERE id = ?1", [id.to_string()])?;
            Ok(())
        })
        .await
    }

    async fn all(&self) -> anyhow::Result<Vec<Reminder>> {
        let client = self.client.clone();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {COLS} FROM reminders ORDER BY created_at ASC");
            let mut stmt = conn.prepare(&sql)?;
            Ok(stmt.query_map([], row_to_reminder)?.collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[tokio::test]
    async fn reminders_survive_a_reopen() {
        let dir = std::env::temp_dir().join(format!("brain-reminders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("brain.sqlite3");
        let reminder = Reminder::new("user", "stretch", Utc::now() - Duration::seconds(1));
        let id = reminder.id;
        {
            let store = SqliteReminderStore::open(&path).unwrap();
            store.insert(reminder).await.unwrap();
            assert_eq!(store.due(Utc::now()).await.unwrap().len(), 1);
            store.mark_fired(id).await.unwrap();
            assert!(store.due(Utc::now()).await.unwrap().is_empty());
        }
        let store = SqliteReminderStore::open(&path).unwrap();
        let all = store.all().await.unwrap();
        assert_eq!(all.len(), 1);
        assert!(all[0].fired, "the fired flag survives too");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
