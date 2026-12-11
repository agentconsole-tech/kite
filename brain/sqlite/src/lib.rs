//! # sqlite
//!
//! Just the client. This crate's only job is: open a SQLite file (or an
//! in-memory one for tests) and hand back a connection you can actually
//! use. It doesn't know what an "episode" or a "fact" is — that wiring
//! (a `memory::EpisodicStore` / `ProceduralStore` impl backed by this)
//! comes later, once this client is proven solid on its own. Same
//! pattern as `llm`: get the plumbing right and boring first, worry
//! about what flows through it after.
//!
//! ## why SQLite gets picked for this later
//!
//! Episodic memory (the raw message log) and procedural memory
//! (patterns) are both "structured, exact-match" data - look up by id,
//! filter by a flag, order by time. That's what a plain relational table
//! is good at, and SQLite gives us that with zero setup (one file, no
//! server to run) and real ACID guarantees, which matters for "the
//! conversation must survive a crash." Semantic memory is a different
//! shape of problem - see the `polaris` crate for why that one wants a
//! vector store instead.
//!
//! ## on locking
//!
//! `rusqlite::Connection` is `Send` but not `Sync`, so it can't just sit
//! behind a `&self` shared reference the way an async-native driver
//! could - we wrap it in a `std::sync::Mutex`. That means every query
//! briefly blocks the thread it runs on. Fine for now (SQLite queries on
//! a local file are fast), but once this is wired into an async trait
//! impl, each call should go through `tokio::task::spawn_blocking` so it
//! doesn't stall the async runtime. Not needed yet - just flagging it so
//! future-us doesn't forget.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::Connection;

pub struct SqliteClient {
    conn: Mutex<Connection>,
}

impl SqliteClient {
    /// Opens (or creates) a SQLite file at `path`. Also turns on WAL mode
    /// - it lets reads and writes happen without blocking each other,
    /// which is the right default for "one app, occasional reads while
    /// a write is in flight" rather than SQLite's default rollback-journal
    /// mode.
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        // More than one `SqliteClient` can now point at the same file (e.g.
        // episodes + scheduled_tasks), each writing from its own background
        // task. WAL lets readers and writers avoid blocking each other, but
        // two concurrent *writers* still serialize at the file level -
        // without a busy timeout, the loser gets an immediate SQLITE_BUSY
        // instead of waiting its turn.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// An in-memory database - gone the moment this is dropped. Good for
    /// tests, no good for "trackable" persistence (the whole point of
    /// using SQLite in the first place), so don't reach for this outside
    /// tests.
    pub fn open_in_memory() -> anyhow::Result<Self> {
        let conn = Connection::open_in_memory()?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Hands out the lock so callers can run real queries. Deliberately
    /// the whole public surface for now - no `insert_episode` or
    /// anything domain-shaped here yet. That comes with the actual
    /// `memory::EpisodicStore` impl, later.
    pub fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().expect("sqlite connection mutex poisoned")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_in_memory_and_actually_runs_a_query() {
        let client = SqliteClient::open_in_memory().unwrap();
        let conn = client.lock();
        let answer: i64 = conn.query_row("SELECT 1 + 1", [], |row| row.get(0)).unwrap();
        assert_eq!(answer, 2);
    }

    #[test]
    fn a_real_file_survives_being_reopened() {
        let dir = std::env::temp_dir().join(format!("sqlite-client-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("smoke.db");
        let _ = std::fs::remove_file(&path);

        {
            let client = SqliteClient::open(&path).unwrap();
            let conn = client.lock();
            conn.execute("CREATE TABLE greeting (text TEXT NOT NULL)", []).unwrap();
            conn.execute("INSERT INTO greeting (text) VALUES ('hi')", []).unwrap();
        } // client (and its connection) dropped here

        let reopened = SqliteClient::open(&path).unwrap();
        let conn = reopened.lock();
        let text: String = conn.query_row("SELECT text FROM greeting", [], |row| row.get(0)).unwrap();
        assert_eq!(text, "hi");

        std::fs::remove_dir_all(&dir).ok();
    }
}
