//! A `memory::SemanticStore` impl backed by SQLite — replaces
//! `InMemorySemanticStore` in the running server. Facts now survive a
//! restart, closing a gap that was previously a known limitation of this
//! app. (Facts about other people live in the root `people` crate.)
//!
//! `status` is stored as a plain `'active'/'superseded'` string plus a
//! nullable `superseded_at` column rather than JSON-blobbing the whole
//! `FactStatus` enum — same reasoning `scheduled_task_store.rs` uses for
//! `status`/`TaskStatus`: a plain column is directly queryable
//! (`active_in_slot` needs `WHERE status = 'active'`), a JSON blob isn't.
//! `decay` has no such query need, so it's JSON-encoded in one column
//! (`Decay` derives `Serialize`/`Deserialize` already), same convention
//! `scheduled_task_store.rs` uses for `recurrence`.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use memory::{Decay, Fact, FactStatus, SemanticStore};
use rusqlite::params;
use sqlite::SqliteClient;
use uuid::Uuid;

pub struct SqliteSemanticStore {
    client: Arc<SqliteClient>,
}

impl SqliteSemanticStore {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent)?;
        }
        let client = SqliteClient::open(path)?;
        client.lock().execute(
            "CREATE TABLE IF NOT EXISTS facts (
                id             TEXT PRIMARY KEY,
                subject        TEXT NOT NULL,
                predicate      TEXT NOT NULL,
                value          TEXT NOT NULL,
                context        TEXT,
                importance     REAL NOT NULL,
                decay          TEXT NOT NULL,
                status         TEXT NOT NULL,
                superseded_at  TEXT,
                superseded_by  TEXT
            )",
            [],
        )?;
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

fn parse_timestamp(col: usize, s: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| rusqlite::Error::InvalidColumnType(col, format!("bad timestamp: {e}"), rusqlite::types::Type::Text))
}

fn status_to_columns(status: &FactStatus) -> (&'static str, Option<String>) {
    match status {
        FactStatus::Active => ("active", None),
        FactStatus::Superseded { at } => ("superseded", Some(at.to_rfc3339())),
    }
}

fn status_from_columns(col: usize, status: &str, superseded_at: Option<String>) -> rusqlite::Result<FactStatus> {
    match status {
        "active" => Ok(FactStatus::Active),
        "superseded" => {
            let at = superseded_at.ok_or_else(|| {
                rusqlite::Error::InvalidColumnType(col, "superseded fact missing superseded_at".into(), rusqlite::types::Type::Text)
            })?;
            Ok(FactStatus::Superseded { at: parse_timestamp(col, &at)? })
        }
        other => Err(rusqlite::Error::InvalidColumnType(col, format!("unknown fact status: {other:?}"), rusqlite::types::Type::Text)),
    }
}

const SELECT_COLUMNS: &str =
    "id, subject, predicate, value, context, importance, decay, status, superseded_at, superseded_by";

fn row_to_fact(row: &rusqlite::Row) -> rusqlite::Result<Fact> {
    let id: String = row.get(0)?;
    let subject: String = row.get(1)?;
    let predicate: String = row.get(2)?;
    let value: String = row.get(3)?;
    let context: Option<String> = row.get(4)?;
    let importance: f64 = row.get(5)?;
    let decay: String = row.get(6)?;
    let status: String = row.get(7)?;
    let superseded_at: Option<String> = row.get(8)?;
    let superseded_by: Option<String> = row.get(9)?;

    let id = Uuid::parse_str(&id)
        .map_err(|e| rusqlite::Error::InvalidColumnType(0, format!("bad uuid: {e}"), rusqlite::types::Type::Text))?;
    let decay: Decay = serde_json::from_str(&decay)
        .map_err(|e| rusqlite::Error::InvalidColumnType(6, format!("bad decay json: {e}"), rusqlite::types::Type::Text))?;
    let status = status_from_columns(7, &status, superseded_at)?;
    let superseded_by = superseded_by
        .map(|s| {
            Uuid::parse_str(&s)
                .map_err(|e| rusqlite::Error::InvalidColumnType(9, format!("bad uuid: {e}"), rusqlite::types::Type::Text))
        })
        .transpose()?;

    Ok(Fact { id, subject, predicate, value, context, importance, decay, status, superseded_by })
}

/// Same "good enough to prove the abstraction, not good enough to be real
/// semantics" word-overlap stub as `InMemorySemanticStore`'s private
/// `crude_similarity` — duplicated rather than shared across crates, same
/// call `scheduled_task.rs`'s own `crude_similarity` already makes.
fn crude_similarity(query: &str, fact: &Fact) -> f64 {
    let hay = format!("{} {} {} {}", fact.subject, fact.predicate, fact.value, fact.context.clone().unwrap_or_default())
        .to_lowercase();
    let hay_words: std::collections::HashSet<&str> = hay.split_whitespace().collect();
    let query_lower = query.to_lowercase();
    let query_words: Vec<&str> = query_lower.split_whitespace().collect();
    if query_words.is_empty() {
        return 0.0;
    }
    let hits = query_words.iter().filter(|w| hay_words.contains(*w)).count();
    hits as f64 / query_words.len() as f64
}

#[async_trait]
impl SemanticStore for SqliteSemanticStore {
    async fn insert(&self, fact: Fact) -> anyhow::Result<()> {
        let client = self.client.clone();
        run_blocking(move || {
            let (status, superseded_at) = status_to_columns(&fact.status);
            let decay_json = serde_json::to_string(&fact.decay)?;
            client.lock().execute(
                "INSERT INTO facts (id, subject, predicate, value, context, importance, decay, status, superseded_at, superseded_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    fact.id.to_string(),
                    fact.subject,
                    fact.predicate,
                    fact.value,
                    fact.context,
                    fact.importance,
                    decay_json,
                    status,
                    superseded_at,
                    fact.superseded_by.map(|id| id.to_string()),
                ],
            )?;
            Ok(())
        })
        .await
    }

    async fn active_in_slot(&self, subject: &str, predicate: &str) -> anyhow::Result<Option<Fact>> {
        let client = self.client.clone();
        let subject = subject.to_string();
        let predicate = predicate.to_string();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {SELECT_COLUMNS} FROM facts WHERE subject = ?1 AND predicate = ?2 AND status = 'active'");
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query_map(params![subject, predicate], row_to_fact)?;
            rows.next().transpose().map_err(Into::into)
        })
        .await
    }

    async fn get(&self, id: Uuid) -> anyhow::Result<Option<Fact>> {
        let client = self.client.clone();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {SELECT_COLUMNS} FROM facts WHERE id = ?1");
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query_map(params![id.to_string()], row_to_fact)?;
            rows.next().transpose().map_err(Into::into)
        })
        .await
    }

    async fn supersede(&self, old_id: Uuid, new_id: Uuid) -> anyhow::Result<()> {
        let client = self.client.clone();
        run_blocking(move || {
            client.lock().execute(
                "UPDATE facts SET status = 'superseded', superseded_at = ?1, superseded_by = ?2 WHERE id = ?3",
                params![Utc::now().to_rfc3339(), new_id.to_string(), old_id.to_string()],
            )?;
            Ok(())
        })
        .await
    }

    async fn save_decay(&self, id: Uuid, decay: Decay) -> anyhow::Result<()> {
        let client = self.client.clone();
        run_blocking(move || {
            let decay_json = serde_json::to_string(&decay)?;
            client.lock().execute("UPDATE facts SET decay = ?1 WHERE id = ?2", params![decay_json, id.to_string()])?;
            Ok(())
        })
        .await
    }

    async fn search(&self, query: &str, only_active: bool) -> anyhow::Result<Vec<Fact>> {
        let client = self.client.clone();
        let query = query.to_string();
        run_blocking(move || {
            const THRESHOLD: f64 = 0.15;
            let conn = client.lock();
            let sql = if only_active {
                format!("SELECT {SELECT_COLUMNS} FROM facts WHERE status = 'active'")
            } else {
                format!("SELECT {SELECT_COLUMNS} FROM facts")
            };
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], row_to_fact)?;
            let facts: Vec<Fact> = rows.collect::<Result<Vec<_>, _>>()?;

            let mut hits: Vec<(f64, Fact)> = facts
                .into_iter()
                .filter_map(|f| {
                    let sim = crude_similarity(&query, &f);
                    if memory::decay::clears_threshold(sim, &f.decay, THRESHOLD) {
                        Some((sim * f.decay.strength_now(), f))
                    } else {
                        None
                    }
                })
                .collect();
            hits.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
            Ok(hits.into_iter().map(|(_, f)| f).collect())
        })
        .await
    }

    async fn all(&self) -> anyhow::Result<Vec<Fact>> {
        let client = self.client.clone();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {SELECT_COLUMNS} FROM facts");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], row_to_fact)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (std::path::PathBuf, SqliteSemanticStore) {
        let dir = std::env::temp_dir().join(format!("semantic-store-test-{}-{}", std::process::id(), Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SqliteSemanticStore::open(dir.join("facts.sqlite3")).unwrap();
        (dir, store)
    }

    fn active_fact(subject: &str, predicate: &str, value: &str) -> Fact {
        Fact {
            id: Uuid::new_v4(),
            subject: subject.into(),
            predicate: predicate.into(),
            value: value.into(),
            context: None,
            importance: 0.7,
            decay: Decay::new(0.7, 24.0 * 3.0),
            status: FactStatus::Active,
            superseded_by: None,
        }
    }

    #[tokio::test]
    async fn round_trips_insert_and_active_in_slot() {
        let (dir, store) = temp_store();
        let fact = active_fact("person:abc", "role", "Senior PM at Google");
        let id = fact.id;
        store.insert(fact).await.unwrap();

        let found = store.active_in_slot("person:abc", "role").await.unwrap().unwrap();
        assert_eq!(found.id, id);
        assert_eq!(found.value, "Senior PM at Google");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn supersede_flips_status_and_excludes_from_active_in_slot() {
        let (dir, store) = temp_store();
        let old = active_fact("user", "db", "postgres");
        let old_id = old.id;
        store.insert(old).await.unwrap();
        let new = active_fact("user", "db", "redis");
        let new_id = new.id;
        store.insert(new).await.unwrap();

        store.supersede(old_id, new_id).await.unwrap();

        let old_after = store.get(old_id).await.unwrap().unwrap();
        assert!(matches!(old_after.status, FactStatus::Superseded { .. }));
        assert_eq!(old_after.superseded_by, Some(new_id));
        assert!(store.active_in_slot("user", "db").await.unwrap().is_some());
        assert_eq!(store.active_in_slot("user", "db").await.unwrap().unwrap().id, new_id);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn save_decay_round_trips_the_updated_decay() {
        let (dir, store) = temp_store();
        let fact = active_fact("user", "editor", "vim");
        let id = fact.id;
        store.insert(fact).await.unwrap();

        let mut decay = Decay::new(0.7, 72.0);
        decay.reinforce(0.2, 0.2);
        store.save_decay(id, decay.clone()).await.unwrap();

        let after = store.get(id).await.unwrap().unwrap();
        assert_eq!(after.decay.touches, decay.touches);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn search_only_active_excludes_superseded_facts() {
        let (dir, store) = temp_store();
        let old = active_fact("user", "db", "postgres");
        let old_id = old.id;
        store.insert(old).await.unwrap();
        let new = active_fact("user", "db", "redis");
        let new_id = new.id;
        store.insert(new).await.unwrap();
        store.supersede(old_id, new_id).await.unwrap();

        let results = store.search("db redis", true).await.unwrap();
        assert!(results.iter().all(|f| f.status == FactStatus::Active));
        assert!(results.iter().any(|f| f.id == new_id));

        let all_results = store.search("db", false).await.unwrap();
        assert!(all_results.iter().any(|f| f.id == old_id), "only_active=false should surface superseded facts too");

        std::fs::remove_dir_all(&dir).ok();
    }
}
