//! A `memory::GoalStore` impl backed by SQLite (`goals` table in
//! `brain.sqlite3`) — replaces `InMemoryGoalStore` in the app, for the
//! same durability reason `semantic_store.rs` replaces
//! `InMemorySemanticStore`. Goals are written by the consolidation loop
//! (extracted from chat) and the Goals panel, and read by the goal wakeup
//! loop. `last_nudged` was added in M7 slice 3; older databases get the
//! column on open.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use memory::{Decay, Goal, GoalStatus, GoalStore};
use rusqlite::params;
use sqlite::SqliteClient;
use uuid::Uuid;

pub struct SqliteGoalStore {
    client: Arc<SqliteClient>,
}

impl SqliteGoalStore {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent)?;
        }
        let client = SqliteClient::open(path)?;
        client.lock().execute(
            "CREATE TABLE IF NOT EXISTS goals (
                id         TEXT PRIMARY KEY,
                subject    TEXT NOT NULL,
                title      TEXT NOT NULL,
                importance REAL NOT NULL,
                parent     TEXT,
                progress   REAL NOT NULL,
                deadline   TEXT,
                status     TEXT NOT NULL,
                momentum   TEXT NOT NULL,
                created_at TEXT NOT NULL
            )",
            [],
        )?;
        {
            let conn = client.lock();
            let has_last_nudged = conn
                .prepare("SELECT 1 FROM pragma_table_info('goals') WHERE name = 'last_nudged'")?
                .exists([])?;
            if !has_last_nudged {
                conn.execute("ALTER TABLE goals ADD COLUMN last_nudged TEXT", [])?;
            }
        }
        Ok(Self { client: Arc::new(client) })
    }
}

async fn run_blocking<T, F>(f: F) -> anyhow::Result<T>
where
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f).await?
}

fn status_to_str(status: GoalStatus) -> &'static str {
    match status {
        GoalStatus::Active => "active",
        GoalStatus::Completed => "completed",
        GoalStatus::Abandoned => "abandoned",
    }
}

fn status_from_str(s: &str) -> anyhow::Result<GoalStatus> {
    match s {
        "active" => Ok(GoalStatus::Active),
        "completed" => Ok(GoalStatus::Completed),
        "abandoned" => Ok(GoalStatus::Abandoned),
        other => anyhow::bail!("unknown goal status in database: {other:?}"),
    }
}

fn parse_timestamp(col: usize, s: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| rusqlite::Error::InvalidColumnType(col, format!("bad timestamp: {e}"), rusqlite::types::Type::Text))
}

const SELECT_COLUMNS: &str =
    "id, subject, title, importance, parent, progress, deadline, status, momentum, created_at, last_nudged";

fn row_to_goal(row: &rusqlite::Row) -> rusqlite::Result<Goal> {
    let id: String = row.get(0)?;
    let subject: String = row.get(1)?;
    let title: String = row.get(2)?;
    let importance: f64 = row.get(3)?;
    let parent: Option<String> = row.get(4)?;
    let progress: f64 = row.get(5)?;
    let deadline: Option<String> = row.get(6)?;
    let status: String = row.get(7)?;
    let momentum: String = row.get(8)?;
    let created_at: String = row.get(9)?;

    let id = Uuid::parse_str(&id)
        .map_err(|e| rusqlite::Error::InvalidColumnType(0, format!("bad uuid: {e}"), rusqlite::types::Type::Text))?;
    let parent = parent
        .map(|s| {
            Uuid::parse_str(&s)
                .map_err(|e| rusqlite::Error::InvalidColumnType(4, format!("bad uuid: {e}"), rusqlite::types::Type::Text))
        })
        .transpose()?;
    let deadline = deadline.map(|s| parse_timestamp(6, &s)).transpose()?;
    let status = status_from_str(&status)
        .map_err(|e| rusqlite::Error::InvalidColumnType(7, format!("{e}"), rusqlite::types::Type::Text))?;
    let momentum: Decay = serde_json::from_str(&momentum).map_err(|e| {
        rusqlite::Error::InvalidColumnType(8, format!("bad momentum json: {e}"), rusqlite::types::Type::Text)
    })?;
    let created_at = parse_timestamp(9, &created_at)?;
    let last_nudged: Option<String> = row.get(10)?;
    let last_nudged = last_nudged.map(|s| parse_timestamp(10, &s)).transpose()?;

    Ok(Goal { id, subject, title, importance, parent, progress, deadline, status, momentum, created_at, last_nudged })
}

#[async_trait]
impl GoalStore for SqliteGoalStore {
    async fn insert(&self, goal: Goal) -> anyhow::Result<()> {
        let client = self.client.clone();
        run_blocking(move || {
            let momentum_json = serde_json::to_string(&goal.momentum)?;
            client.lock().execute(
                "INSERT INTO goals (id, subject, title, importance, parent, progress, deadline, status, momentum, created_at, last_nudged)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    goal.id.to_string(),
                    goal.subject,
                    goal.title,
                    goal.importance,
                    goal.parent.map(|id| id.to_string()),
                    goal.progress,
                    goal.deadline.map(|d| d.to_rfc3339()),
                    status_to_str(goal.status),
                    momentum_json,
                    goal.created_at.to_rfc3339(),
                    goal.last_nudged.map(|d| d.to_rfc3339()),
                ],
            )?;
            Ok(())
        })
        .await
    }

    async fn get(&self, id: Uuid) -> anyhow::Result<Option<Goal>> {
        let client = self.client.clone();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {SELECT_COLUMNS} FROM goals WHERE id = ?1");
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query_map(params![id.to_string()], row_to_goal)?;
            rows.next().transpose().map_err(Into::into)
        })
        .await
    }

    async fn save(&self, goal: Goal) -> anyhow::Result<()> {
        let client = self.client.clone();
        run_blocking(move || {
            let momentum_json = serde_json::to_string(&goal.momentum)?;
            client.lock().execute(
                "UPDATE goals SET subject = ?1, title = ?2, importance = ?3, parent = ?4, progress = ?5,
                 deadline = ?6, status = ?7, momentum = ?8, created_at = ?9, last_nudged = ?10 WHERE id = ?11",
                params![
                    goal.subject,
                    goal.title,
                    goal.importance,
                    goal.parent.map(|id| id.to_string()),
                    goal.progress,
                    goal.deadline.map(|d| d.to_rfc3339()),
                    status_to_str(goal.status),
                    momentum_json,
                    goal.created_at.to_rfc3339(),
                    goal.last_nudged.map(|d| d.to_rfc3339()),
                    goal.id.to_string(),
                ],
            )?;
            Ok(())
        })
        .await
    }

    async fn children_of(&self, parent: Uuid) -> anyhow::Result<Vec<Goal>> {
        let client = self.client.clone();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {SELECT_COLUMNS} FROM goals WHERE parent = ?1");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![parent.to_string()], row_to_goal)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }

    async fn active(&self, subject: &str) -> anyhow::Result<Vec<Goal>> {
        let client = self.client.clone();
        let subject = subject.to_string();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {SELECT_COLUMNS} FROM goals WHERE subject = ?1 AND status = 'active'");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params![subject], row_to_goal)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }

    async fn all(&self) -> anyhow::Result<Vec<Goal>> {
        let client = self.client.clone();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {SELECT_COLUMNS} FROM goals");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], row_to_goal)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (std::path::PathBuf, SqliteGoalStore) {
        let dir = std::env::temp_dir().join(format!("goal-store-test-{}-{}", std::process::id(), Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SqliteGoalStore::open(dir.join("goals.sqlite3")).unwrap();
        (dir, store)
    }

    #[tokio::test]
    async fn round_trips_insert_and_get() {
        let (dir, store) = temp_store();
        let goal = Goal::new("person:abc", "get a referral", 0.8, None, None);
        let id = goal.id;
        store.insert(goal).await.unwrap();

        let found = store.get(id).await.unwrap().unwrap();
        assert_eq!(found.title, "get a referral");
        assert_eq!(found.subject, "person:abc");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn save_persists_progress_and_status_changes() {
        let (dir, store) = temp_store();
        let mut goal = Goal::new("user", "learn rust", 0.5, None, None);
        let id = goal.id;
        store.insert(goal.clone()).await.unwrap();

        goal.record_progress(1.0);
        store.save(goal).await.unwrap();

        let after = store.get(id).await.unwrap().unwrap();
        assert_eq!(after.status, GoalStatus::Completed);
        assert_eq!(after.progress, 1.0);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn active_filters_by_subject_and_status() {
        let (dir, store) = temp_store();
        let mut done = Goal::new("person:abc", "old goal", 0.5, None, None);
        done.status = GoalStatus::Completed;
        store.insert(done).await.unwrap();
        store.insert(Goal::new("person:abc", "current goal", 0.5, None, None)).await.unwrap();
        store.insert(Goal::new("person:xyz", "someone else's goal", 0.5, None, None)).await.unwrap();

        let active = store.active("person:abc").await.unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].title, "current goal");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn children_of_finds_subgoals_by_parent() {
        let (dir, store) = temp_store();
        let parent = Goal::new("user", "become interview-ready", 0.9, None, None);
        let parent_id = parent.id;
        store.insert(parent).await.unwrap();
        store.insert(Goal::new("user", "DSA", 0.7, None, Some(parent_id))).await.unwrap();

        let children = store.children_of(parent_id).await.unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].title, "DSA");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn last_nudged_round_trips_and_old_tables_gain_the_column() {
        let dir = std::env::temp_dir().join(format!("goal-store-migrate-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("goals.sqlite3");
        // A goals table from before M7 slice 3: no last_nudged column.
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute(
                "CREATE TABLE goals (id TEXT PRIMARY KEY, subject TEXT NOT NULL, title TEXT NOT NULL,
                 importance REAL NOT NULL, parent TEXT, progress REAL NOT NULL, deadline TEXT,
                 status TEXT NOT NULL, momentum TEXT NOT NULL, created_at TEXT NOT NULL)",
                [],
            )
            .unwrap();
        let store = SqliteGoalStore::open(&db).unwrap();
        let mut goal = Goal::new("user", "ship the beta", 0.6, None, None);
        let id = goal.id;
        store.insert(goal.clone()).await.unwrap();
        assert!(store.get(id).await.unwrap().unwrap().last_nudged.is_none());

        let at = Utc::now();
        goal.last_nudged = Some(at);
        store.save(goal).await.unwrap();
        let after = store.get(id).await.unwrap().unwrap().last_nudged.unwrap();
        assert_eq!(after.timestamp(), at.timestamp());

        std::fs::remove_dir_all(&dir).ok();
    }
}
