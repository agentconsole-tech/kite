//! This server's storage. A `memory::EpisodicStore` impl backed by
//! SQLite (via the `sqlite` client crate) instead of a JSON file — same
//! contract as before, just a real database under it now.
//!
//! The whole point of `memory::EpisodicStore` being a trait is that this
//! file is the *only* place that knows episodes live in SQLite. Nothing
//! in `memory`, `pipeline`, or even `main.rs`'s handlers cares — they
//! just hold a `&dyn EpisodicStore` (or here, a concrete type used the
//! same way). Want to try a different local db later — sled, redb,
//! whatever — that's a new struct in a new file implementing the same
//! four trait methods, and a one-line change in `main.rs` to construct
//! it instead. That's the "plug and play" part.
//!
//! Async note: rusqlite is synchronous, so every call here hops onto a
//! blocking thread via `spawn_blocking` rather than running the query
//! directly on the async runtime's worker thread. For a local, one-user
//! SQLite file this is a *very* short blocking window either way, but
//! doing it "for real" now means we're not lying to ourselves about what
//! async means here.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use memory::{Episode, EpisodeRole, EpisodicStore};
use rusqlite::params;
use sqlite::SqliteClient;
use uuid::Uuid;

use crate::sqlite_support::run_blocking;

pub struct SqliteEpisodicStore {
    client: Arc<SqliteClient>,
}

impl SqliteEpisodicStore {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent)?;
        }
        let client = SqliteClient::open(path)?;
        client.lock().execute(
            "CREATE TABLE IF NOT EXISTS episodes (
                id           TEXT PRIMARY KEY,
                role         TEXT NOT NULL,
                content      TEXT NOT NULL,
                created_at   TEXT NOT NULL,
                consolidated INTEGER NOT NULL DEFAULT 0
            )",
            [],
        )?;
        Ok(Self { client: Arc::new(client) })
    }

    /// Not part of `EpisodicStore` — clearing the whole thread is a
    /// server-specific "start over" affordance, not a general memory
    /// operation (real forgetting is `pipeline`'s job, not a wipe).
    pub async fn reset(&self) -> anyhow::Result<()> {
        let client = self.client.clone();
        run_blocking(move || {
            client.lock().execute("DELETE FROM episodes", [])?;
            Ok(())
        })
        .await
    }
}

fn role_to_str(role: EpisodeRole) -> &'static str {
    match role {
        EpisodeRole::User => "user",
        EpisodeRole::Assistant => "assistant",
    }
}

fn role_from_str(s: &str) -> anyhow::Result<EpisodeRole> {
    match s {
        "user" => Ok(EpisodeRole::User),
        "assistant" => Ok(EpisodeRole::Assistant),
        other => anyhow::bail!("unknown episode role in database: {other:?}"),
    }
}

fn row_to_episode(row: &rusqlite::Row) -> rusqlite::Result<Episode> {
    let id: String = row.get(0)?;
    let role: String = row.get(1)?;
    let content: String = row.get(2)?;
    let created_at: String = row.get(3)?;
    let consolidated: i64 = row.get(4)?;

    // rusqlite wants a `rusqlite::Error` back from this closure, but our
    // parsing can fail in ways that aren't a SQL error (bad UUID, bad
    // role, bad timestamp) - stash those as a generic message rather than
    // trying to shoehorn them into rusqlite's error enum.
    let id = Uuid::parse_str(&id)
        .map_err(|e| rusqlite::Error::InvalidColumnType(0, format!("bad uuid: {e}"), rusqlite::types::Type::Text))?;
    let role = role_from_str(&role)
        .map_err(|e| rusqlite::Error::InvalidColumnType(1, format!("{e}"), rusqlite::types::Type::Text))?;
    let created_at = DateTime::parse_from_rfc3339(&created_at)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| rusqlite::Error::InvalidColumnType(3, format!("bad timestamp: {e}"), rusqlite::types::Type::Text))?;

    Ok(Episode { id, role, content, created_at, consolidated: consolidated != 0 })
}

const SELECT_COLUMNS: &str = "id, role, content, created_at, consolidated";

#[async_trait]
impl EpisodicStore for SqliteEpisodicStore {
    async fn append(&self, episode: Episode) -> anyhow::Result<()> {
        let client = self.client.clone();
        run_blocking(move || {
            client.lock().execute(
                "INSERT INTO episodes (id, role, content, created_at, consolidated) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    episode.id.to_string(),
                    role_to_str(episode.role),
                    episode.content,
                    episode.created_at.to_rfc3339(),
                    episode.consolidated as i64,
                ],
            )?;
            Ok(())
        })
        .await
    }

    async fn unconsolidated(&self) -> anyhow::Result<Vec<Episode>> {
        let client = self.client.clone();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {SELECT_COLUMNS} FROM episodes WHERE consolidated = 0 ORDER BY created_at ASC");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], row_to_episode)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }

    async fn mark_consolidated(&self, ids: &[Uuid]) -> anyhow::Result<()> {
        let client = self.client.clone();
        let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
        run_blocking(move || {
            let mut conn = client.lock();
            let tx = conn.transaction()?;
            for id in &ids {
                tx.execute("UPDATE episodes SET consolidated = 1 WHERE id = ?1", params![id])?;
            }
            tx.commit()?;
            Ok(())
        })
        .await
    }

    async fn all(&self) -> anyhow::Result<Vec<Episode>> {
        let client = self.client.clone();
        run_blocking(move || {
            let conn = client.lock();
            let sql = format!("SELECT {SELECT_COLUMNS} FROM episodes ORDER BY created_at ASC");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], row_to_episode)?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
    }
}
