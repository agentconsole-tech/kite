//! # codegraph-store
//!
//! SQLite persistence for Kite's code graph: nodes, edges, files, FTS5 search and
//! symbol vectors. One database, WAL mode, hand-rolled numbered migrations — the
//! same conventions as `org-store` and `agent-store`.
//!
//! Behaviour reference: CodeGraph's graph persistence and FTS/vector stores,
//! rewritten for Kite. RocksDB and the global `~/.codegraph` layout are not
//! ported; Kite uses SQLite under its own data folder.
//!
//! **Scope rule:** source bodies live in the graph/vector store for search and
//! embeddings. They never go into a Map snapshot or a review export; use
//! [`codegraph_core::map_safe_props`] before writing those.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use codegraph_core::{Edge, EdgeKind, GraphStats, Node, NodeId, NodeKind, NodeQuery, PropertyMap};
use rusqlite::{
    params, params_from_iter, types::Value, Connection, OptionalExtension, Transaction,
};
use serde::{Deserialize, Serialize};

/// Result type for the store.
pub type Result<T> = std::result::Result<T, StoreError>;

/// Store failure.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// SQLite error.
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// JSON (de)serialization error.
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    /// Filesystem error.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// Invalid input.
    #[error("{0}")]
    Invalid(String),
}

/// One indexed repository row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoInfo {
    /// Repository label.
    pub label: String,
    /// Absolute root path.
    pub root: String,
    /// Dominant language.
    pub language: Option<String>,
    /// Hit the file limit.
    pub truncated: bool,
    /// Files the walker saw with a parser.
    pub files_seen: usize,
    /// Files parsed into the graph.
    pub files_parsed: usize,
    /// Files skipped (too large, binary, …).
    pub files_skipped: usize,
    /// Files that failed to parse.
    pub errors: usize,
}

/// A remembered note: a decision, fact or pointer an agent wants next run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    /// Stable id.
    pub id: String,
    /// Repository label, when it is about one.
    pub repo: Option<String>,
    /// `note`, `decision` or `fact`.
    pub kind: String,
    /// Short title.
    pub title: String,
    /// Body text.
    pub body: String,
    /// Tags.
    pub tags: Vec<String>,
    /// When it was written.
    pub created_at: String,
}

/// One FTS hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FtsHit {
    /// Node ID.
    pub id: NodeId,
    /// BM25 score (lower is better in SQLite FTS5).
    pub score: f32,
}

/// One vector hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VectorHit {
    /// Node ID.
    pub id: NodeId,
    /// Cosine similarity (higher is better).
    pub score: f32,
}

/// A SQLite-backed code graph.
pub struct SqliteStore {
    conn: Mutex<Connection>,
}

impl SqliteStore {
    /// Open (or create) the database and run migrations.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Current schema version.
    pub fn schema_version(&self) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_version",
            [],
            |r| r.get(0),
        )?)
    }

    /// Insert or update a repository row.
    pub fn upsert_repo(
        &self,
        org_id: &str,
        repo: &str,
        root: &str,
        kind: &str,
        language: Option<&str>,
        head: Option<&str>,
        truncated: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO cg_repos (org_id, repo, root, kind, language, indexed_at, head, truncated)
             VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%fZ','now'), ?6, ?7)
             ON CONFLICT(org_id, repo) DO UPDATE SET
                root = excluded.root,
                kind = excluded.kind,
                language = excluded.language,
                indexed_at = excluded.indexed_at,
                head = excluded.head,
                truncated = excluded.truncated",
            params![org_id, repo, root, kind, language, head, truncated as i64],
        )?;
        Ok(())
    }

    /// Store the file counters from the last scan of a repository.
    pub fn set_repo_stats(
        &self,
        org_id: &str,
        repo: &str,
        files_seen: usize,
        files_parsed: usize,
        files_skipped: usize,
        errors: usize,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE cg_repos SET files_seen = ?3, files_parsed = ?4, files_skipped = ?5, errors = ?6
             WHERE org_id = ?1 AND repo = ?2",
            params![
                org_id,
                repo,
                files_seen as i64,
                files_parsed as i64,
                files_skipped as i64,
                errors as i64
            ],
        )?;
        Ok(())
    }

    /// Remove one repository's graph, FTS rows, vectors, files and memory.
    pub fn delete_repo(&self, org_id: &str, repo: &str) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM cg_symbols_fts WHERE rowid IN (
                SELECT f.rowid FROM cg_fts_ids f
                JOIN cg_nodes n ON n.org_id = f.org_id AND n.id = f.id
                WHERE f.org_id = ?1 AND n.repo = ?2)",
            params![org_id, repo],
        )?;
        tx.execute(
            "DELETE FROM cg_fts_ids WHERE org_id = ?1 AND id IN (
                SELECT id FROM cg_nodes WHERE org_id = ?1 AND repo = ?2)",
            params![org_id, repo],
        )?;
        tx.execute(
            "DELETE FROM cg_vectors WHERE org_id = ?1 AND symbol_id IN (
                SELECT id FROM cg_nodes WHERE org_id = ?1 AND repo = ?2)",
            params![org_id, repo],
        )?;
        tx.execute(
            "DELETE FROM cg_edges WHERE org_id = ?1 AND repo = ?2",
            params![org_id, repo],
        )?;
        tx.execute(
            "DELETE FROM cg_nodes WHERE org_id = ?1 AND repo = ?2",
            params![org_id, repo],
        )?;
        tx.execute(
            "DELETE FROM cg_files WHERE org_id = ?1 AND repo = ?2",
            params![org_id, repo],
        )?;
        tx.execute(
            "DELETE FROM cg_memory WHERE org_id = ?1 AND repo = ?2",
            params![org_id, repo],
        )?;
        tx.execute(
            "DELETE FROM cg_repos WHERE org_id = ?1 AND repo = ?2",
            params![org_id, repo],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Node and edge counts for one repository.
    pub fn repo_counts(&self, org_id: &str, repo: &str) -> Result<(usize, usize)> {
        let conn = self.conn.lock().unwrap();
        let nodes: i64 = conn.query_row(
            "SELECT COUNT(*) FROM cg_nodes WHERE org_id = ?1 AND repo = ?2",
            params![org_id, repo],
            |r| r.get(0),
        )?;
        let edges: i64 = conn.query_row(
            "SELECT COUNT(*) FROM cg_edges WHERE org_id = ?1 AND repo = ?2",
            params![org_id, repo],
            |r| r.get(0),
        )?;
        Ok((nodes as usize, edges as usize))
    }

    /// Indexed file count for one repository (used when older rows have no scan counters).
    pub fn repo_file_count(&self, org_id: &str, repo: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM cg_files WHERE org_id = ?1 AND repo = ?2",
            params![org_id, repo],
            |r| r.get(0),
        )?;
        Ok(count as usize)
    }

    /// Symbol ids that already have a vector for this model.
    pub fn vector_ids(&self, org_id: &str, model: &str) -> Result<HashSet<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT symbol_id FROM cg_vectors WHERE org_id = ?1 AND model = ?2")?;
        let rows = stmt.query_map(params![org_id, model], |r| r.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    /// Embedded and embeddable symbols in a repository.
    pub fn embedding_coverage(
        &self,
        org_id: &str,
        repo: &str,
        model: &str,
    ) -> Result<(usize, usize)> {
        let conn = self.conn.lock().unwrap();
        let embedded: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT v.symbol_id)
             FROM cg_vectors v
             JOIN cg_nodes n ON n.org_id = v.org_id AND n.id = v.symbol_id
             WHERE v.org_id = ?1 AND n.repo = ?2 AND v.model = ?3
               AND n.kind IN ('function', 'class', 'interface')",
            params![org_id, repo, model],
            |r| r.get(0),
        )?;
        let embeddable: i64 = conn.query_row(
            "SELECT COUNT(*) FROM cg_nodes
             WHERE org_id = ?1 AND repo = ?2 AND kind IN ('function', 'class', 'interface')",
            params![org_id, repo],
            |r| r.get(0),
        )?;
        Ok((embedded as usize, embeddable as usize))
    }

    /// Insert or update a file's hash state.
    pub fn upsert_file(
        &self,
        org_id: &str,
        repo: &str,
        path: &str,
        hash: i64,
        size: i64,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO cg_files (org_id, repo, path, hash, size, indexed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%fZ','now'))
             ON CONFLICT(org_id, repo, path) DO UPDATE SET
                hash = excluded.hash,
                size = excluded.size,
                indexed_at = excluded.indexed_at",
            params![org_id, repo, path, hash, size],
        )?;
        Ok(())
    }

    /// Create a background job row.
    pub fn create_job(&self, org_id: &str, kind: &str) -> Result<String> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let id = format!("job-{millis}-{}", SEQ.fetch_add(1, Ordering::Relaxed));
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO cg_jobs (id, org_id, kind, status, progress, created_at)
             VALUES (?1, ?2, ?3, 'queued', '{}', strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
            params![id, org_id, kind],
        )?;
        Ok(id)
    }

    /// Update a job's progress JSON.
    pub fn update_job(&self, id: &str, progress: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE cg_jobs SET status = 'running', progress = ?2,
                started_at = COALESCE(started_at, strftime('%Y-%m-%dT%H:%M:%fZ','now'))
             WHERE id = ?1",
            params![id, progress],
        )?;
        Ok(())
    }

    /// Finish a job.
    pub fn finish_job(&self, id: &str, status: &str, error: Option<&str>) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE cg_jobs SET status = ?2, error = ?3,
                finished_at = strftime('%Y-%m-%dT%H:%M:%fZ','now')
             WHERE id = ?1",
            params![id, status, error],
        )?;
        Ok(())
    }

    /// Indexed files and hashes for a repository.
    pub fn files(&self, org_id: &str, repo: &str) -> Result<Vec<(String, i64)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT path, hash FROM cg_files WHERE org_id = ?1 AND repo = ?2 ORDER BY path",
        )?;
        let rows = stmt.query_map(params![org_id, repo], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Last indexed content hash for a file, if any.
    pub fn file_hash(&self, org_id: &str, repo: &str, path: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT hash FROM cg_files WHERE org_id = ?1 AND repo = ?2 AND path = ?3",
                params![org_id, repo, path],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Replace every node and edge for one file in a single transaction.
    ///
    /// The caller passes the file node plus all entities and edges discovered in
    /// that file. Edges may point at nodes outside the file; insert their rows
    /// first, then call this for the file that owns them.
    pub fn replace_file(
        &self,
        org_id: &str,
        repo: &str,
        path: &str,
        nodes: &[Node],
        edges: &[Edge],
    ) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        delete_nodes_for_path(&tx, org_id, repo, path)?;
        for node in nodes {
            insert_node(&tx, org_id, node)?;
        }
        for edge in edges {
            insert_edge(&tx, org_id, repo, edge)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Delete one file's nodes, edges, FTS rows, vectors and hash state.
    pub fn remove_file(&self, org_id: &str, repo: &str, path: &str) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        delete_nodes_for_path(&tx, org_id, repo, path)?;
        tx.execute(
            "DELETE FROM cg_files WHERE org_id = ?1 AND repo = ?2 AND path = ?3",
            params![org_id, repo, path],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Delete every row for one company.
    pub fn delete_project(&self, org_id: &str) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        for table in [
            "cg_edges",
            "cg_symbols_fts",
            "cg_fts_ids",
            "cg_vectors",
            "cg_nodes",
            "cg_files",
            "cg_repos",
            "cg_jobs",
            "cg_memory_fts",
            "cg_memory",
        ] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE org_id = ?1"),
                params![org_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Get one node.
    pub fn node(&self, org_id: &str, id: &str) -> Result<Option<Node>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, kind, name, repo, path, line_start, line_end, col_start, col_end,
                    language, visibility, signature, doc, parent, props
             FROM cg_nodes WHERE org_id = ?1 AND id = ?2",
        )?;
        Ok(stmt
            .query_row(params![org_id, id], node_from_row)
            .optional()?)
    }

    /// Find nodes matching a filter.
    pub fn find_nodes(&self, org_id: &str, query: &NodeQuery) -> Result<Vec<Node>> {
        let conn = self.conn.lock().unwrap();
        let mut sql = String::from(
            "SELECT id, kind, name, repo, path, line_start, line_end, col_start, col_end,
                    language, visibility, signature, doc, parent, props
             FROM cg_nodes WHERE org_id = ?",
        );
        let mut values: Vec<Value> = vec![org_id.to_string().into()];
        if let Some(repo) = &query.repo {
            sql.push_str(" AND repo = ?");
            values.push(repo.clone().into());
        }
        if let Some(kind) = query.kind {
            sql.push_str(" AND kind = ?");
            values.push(kind.as_str().to_string().into());
        }
        if let Some(name) = &query.name {
            sql.push_str(" AND name = ?");
            values.push(name.clone().into());
        }
        if let Some(path) = &query.path {
            sql.push_str(" AND path LIKE ?");
            values.push(format!("{path}%").into());
        }
        sql.push_str(" ORDER BY path, line_start");
        if let Some(limit) = query.limit {
            sql.push_str(" LIMIT ?");
            values.push((limit as i64).into());
        }
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values.iter()), node_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// All indexed repositories for a company.
    pub fn repos(&self, org_id: &str) -> Result<Vec<RepoInfo>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT repo, root, language, truncated, files_seen, files_parsed, files_skipped, errors
             FROM cg_repos WHERE org_id = ?1 ORDER BY repo",
        )?;
        let rows = stmt.query_map(params![org_id], |r| {
            Ok(RepoInfo {
                label: r.get(0)?,
                root: r.get(1)?,
                language: r.get(2)?,
                truncated: r.get::<_, i64>(3)? != 0,
                files_seen: r.get::<_, i64>(4)? as usize,
                files_parsed: r.get::<_, i64>(5)? as usize,
                files_skipped: r.get::<_, i64>(6)? as usize,
                errors: r.get::<_, i64>(7)? as usize,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Remember a note for later runs.
    pub fn put_memory(
        &self,
        org_id: &str,
        repo: Option<&str>,
        kind: &str,
        title: &str,
        body: &str,
        tags: &[String],
    ) -> Result<Memory> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let id = format!("mem-{millis}-{}", SEQ.fetch_add(1, Ordering::Relaxed));
        let tags_json = serde_json::to_string(tags)?;
        let created_at = {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{now}")
        };
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO cg_memory (org_id, id, repo, kind, title, body, tags, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![org_id, id, repo, kind, title, body, tags_json, created_at],
        )?;
        conn.execute(
            "INSERT INTO cg_memory_fts (id, org_id, title, body, tags)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, org_id, title, body, tags_json],
        )?;
        Ok(Memory {
            id,
            repo: repo.map(str::to_string),
            kind: kind.to_string(),
            title: title.to_string(),
            body: body.to_string(),
            tags: tags.to_vec(),
            created_at,
        })
    }

    /// Search remembered notes by full text. Falls back to a substring match when
    /// the query isn't valid FTS syntax.
    pub fn search_memory(&self, org_id: &str, query: &str, limit: usize) -> Result<Vec<Memory>> {
        let conn = self.conn.lock().unwrap();
        let limit = limit.clamp(1, 100) as i64;
        let mut out: Vec<Memory>;
        {
            let sql = "SELECT m.id, m.repo, m.kind, m.title, m.body, m.tags, m.created_at
                       FROM cg_memory_fts f
                       JOIN cg_memory m ON m.org_id = f.org_id AND m.id = f.id
                       WHERE f.org_id = ?1 AND cg_memory_fts MATCH ?2
                       ORDER BY rank LIMIT ?3";
            let result = (|| -> Result<Vec<Memory>> {
                let mut stmt = conn.prepare(sql)?;
                let rows = stmt.query_map(params![org_id, query, limit], memory_from_row)?;
                let mut hits = Vec::new();
                for row in rows {
                    hits.push(row?);
                }
                Ok(hits)
            })();
            out = result.unwrap_or_default();
        }
        if out.is_empty() {
            let like = format!("%{}%", query.replace('%', "\\%").replace('_', "\\_"));
            let mut stmt = conn.prepare(
                "SELECT id, repo, kind, title, body, tags, created_at
                 FROM cg_memory
                 WHERE org_id = ?1 AND (title LIKE ?2 ESCAPE '\\' OR body LIKE ?2 ESCAPE '\\' OR tags LIKE ?2 ESCAPE '\\')
                 ORDER BY created_at DESC LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![org_id, like, limit], memory_from_row)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }

    /// All remembered notes for a company, newest first.
    pub fn memories(&self, org_id: &str, limit: usize) -> Result<Vec<Memory>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, repo, kind, title, body, tags, created_at
             FROM cg_memory WHERE org_id = ?1 ORDER BY created_at DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![org_id, limit.clamp(1, 200) as i64], memory_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Repositories whose indexed files start with `prefix` as a path component.    ///
    /// `Snape2_x` matches `Snape2_x.Core/...` and `Snape2_x/...`, not
    /// `Snape2_xylophone`. Used to resolve an import that names another repo's
    /// namespace (C#, Java, Kotlin) or folder (TypeScript, Python).
    pub fn repos_with_prefix(&self, org_id: &str, prefix: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT repo FROM cg_nodes
             WHERE org_id = ?1 AND (path = ?2 OR path LIKE ?2 || '/%' OR path LIKE ?2 || '.%')
             ORDER BY repo",
        )?;
        let rows = stmt.query_map(params![org_id, prefix], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Repository label for an indexed root.
    pub fn repo_label(&self, org_id: &str, root: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT repo FROM cg_repos WHERE org_id = ?1 AND root = ?2",
                params![org_id, root],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Root path of a repository label.
    pub fn repo_root(&self, org_id: &str, repo: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT root FROM cg_repos WHERE org_id = ?1 AND repo = ?2",
                params![org_id, repo],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// All edges for a company.
    pub fn edges(&self, org_id: &str) -> Result<Vec<Edge>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT from_id, to_id, kind, line, props FROM cg_edges WHERE org_id = ?1 ORDER BY line",
        )?;
        let rows = stmt.query_map(params![org_id], edge_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Edges leaving a node.
    pub fn edges_from(&self, org_id: &str, id: &str) -> Result<Vec<Edge>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT from_id, to_id, kind, line, props FROM cg_edges
             WHERE org_id = ?1 AND from_id = ?2 ORDER BY line",
        )?;
        let rows = stmt.query_map(params![org_id, id], edge_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Counts by node and edge kind.
    pub fn stats(&self, org_id: &str) -> Result<GraphStats> {
        let conn = self.conn.lock().unwrap();
        let mut stats = GraphStats::default();
        {
            let mut stmt = conn
                .prepare("SELECT kind, COUNT(*) FROM cg_nodes WHERE org_id = ?1 GROUP BY kind")?;
            let rows = stmt.query_map(params![org_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (kind, count) = row?;
                stats.nodes += count as usize;
                stats.nodes_by_kind.insert(kind, count as usize);
            }
        }
        {
            let mut stmt = conn
                .prepare("SELECT kind, COUNT(*) FROM cg_edges WHERE org_id = ?1 GROUP BY kind")?;
            let rows = stmt.query_map(params![org_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (kind, count) = row?;
                stats.edges += count as usize;
                stats.edges_by_kind.insert(kind, count as usize);
            }
        }
        Ok(stats)
    }

    /// BM25 full-text search over symbol names, signatures, docs and bodies.
    pub fn search_fts(&self, org_id: &str, query: &str, limit: usize) -> Result<Vec<FtsHit>> {
        let Some(query) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, bm25(cg_symbols_fts) FROM cg_symbols_fts
             WHERE cg_symbols_fts MATCH ?1 AND org_id = ?2
             ORDER BY bm25(cg_symbols_fts) LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![query, org_id, limit as i64], |r| {
            Ok(FtsHit {
                id: r.get(0)?,
                score: r.get::<_, f64>(1)? as f32,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Insert or replace one symbol vector.
    pub fn upsert_vector(
        &self,
        org_id: &str,
        symbol_id: &str,
        model: &str,
        vector: &[f32],
        stamp: &str,
    ) -> Result<()> {
        if vector.is_empty() {
            return Err(StoreError::Invalid("vector is empty".into()));
        }
        let norm = vector
            .iter()
            .map(|v| (*v as f64) * (*v as f64))
            .sum::<f64>()
            .sqrt() as f32;
        let bytes: Vec<u8> = vector.iter().flat_map(|v| v.to_le_bytes()).collect();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO cg_vectors (org_id, symbol_id, model, dim, vec, norm, stamp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                org_id,
                symbol_id,
                model,
                vector.len() as i64,
                bytes,
                norm,
                stamp
            ],
        )?;
        Ok(())
    }

    /// Cosine search over the vectors for one company and model.
    pub fn search_vectors(
        &self,
        org_id: &str,
        model: &str,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<VectorHit>> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let query_norm = query
            .iter()
            .map(|v| (*v as f64) * (*v as f64))
            .sum::<f64>()
            .sqrt() as f32;
        if query_norm == 0.0 {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT symbol_id, vec, norm FROM cg_vectors WHERE org_id = ?1 AND model = ?2",
        )?;
        let rows = stmt.query_map(params![org_id, model], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, f32>(2)?,
            ))
        })?;
        let mut hits = Vec::new();
        for row in rows {
            let (id, bytes, norm) = row?;
            if bytes.len() != query.len() * 4 || norm == 0.0 {
                continue;
            }
            let stored: Vec<f32> = bytes
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            let dot: f32 = query.iter().zip(&stored).map(|(a, b)| a * b).sum();
            hits.push(VectorHit {
                id,
                score: dot / (norm * query_norm),
            });
        }
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        hits.truncate(limit);
        Ok(hits)
    }

    /// Number of vectors for a company.
    pub fn vector_count(&self, org_id: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM cg_vectors WHERE org_id = ?1",
            params![org_id],
            |r| r.get(0),
        )?;
        Ok(count as usize)
    }
}

fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);")?;
    let current: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_version",
        [],
        |r| r.get(0),
    )?;
    for (index, sql) in MIGRATIONS.iter().enumerate() {
        let version = (index + 1) as i64;
        if version <= current {
            continue;
        }
        conn.execute_batch(sql)?;
        conn.execute(
            "INSERT INTO schema_version (version) VALUES (?1)",
            params![version],
        )?;
    }
    Ok(())
}

/// Numbered migrations. Append only.
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE cg_repos (
    org_id     TEXT NOT NULL,
    repo       TEXT NOT NULL,
    root       TEXT NOT NULL,
    kind       TEXT NOT NULL,
    language   TEXT,
    indexed_at TEXT,
    head       TEXT,
    truncated  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (org_id, repo)
);

CREATE TABLE cg_nodes (
    id         TEXT NOT NULL,
    org_id     TEXT NOT NULL,
    repo       TEXT NOT NULL,
    kind       TEXT NOT NULL,
    name       TEXT NOT NULL,
    path       TEXT NOT NULL,
    line_start INTEGER NOT NULL,
    line_end   INTEGER NOT NULL,
    col_start  INTEGER NOT NULL DEFAULT 0,
    col_end    INTEGER NOT NULL DEFAULT 0,
    language   TEXT,
    visibility TEXT,
    signature  TEXT,
    doc        TEXT,
    parent     TEXT,
    props      TEXT NOT NULL DEFAULT '{}',
    PRIMARY KEY (org_id, id)
);
CREATE INDEX cg_nodes_repo_path ON cg_nodes(org_id, repo, path);
CREATE INDEX cg_nodes_name      ON cg_nodes(org_id, name);
CREATE INDEX cg_nodes_kind      ON cg_nodes(org_id, kind);

CREATE TABLE cg_edges (
    id      TEXT NOT NULL,
    org_id  TEXT NOT NULL,
    repo    TEXT NOT NULL,
    from_id TEXT NOT NULL,
    to_id   TEXT NOT NULL,
    kind    TEXT NOT NULL,
    line    INTEGER NOT NULL DEFAULT 1,
    props   TEXT NOT NULL DEFAULT '{}',
    PRIMARY KEY (org_id, id)
);
CREATE INDEX cg_edges_from ON cg_edges(org_id, from_id);
CREATE INDEX cg_edges_to   ON cg_edges(org_id, to_id);
CREATE INDEX cg_edges_kind ON cg_edges(org_id, kind);

CREATE TABLE cg_files (
    org_id     TEXT NOT NULL,
    repo       TEXT NOT NULL,
    path       TEXT NOT NULL,
    hash       INTEGER NOT NULL,
    size       INTEGER NOT NULL DEFAULT 0,
    indexed_at TEXT NOT NULL,
    PRIMARY KEY (org_id, repo, path)
);

CREATE VIRTUAL TABLE cg_symbols_fts USING fts5(
    id UNINDEXED,
    org_id UNINDEXED,
    repo UNINDEXED,
    name,
    signature,
    doc,
    body,
    tokenize = 'unicode61'
);

CREATE TABLE cg_vectors (
    org_id    TEXT NOT NULL,
    symbol_id TEXT NOT NULL,
    model     TEXT NOT NULL,
    dim       INTEGER NOT NULL,
    vec       BLOB NOT NULL,
    norm      REAL NOT NULL,
    stamp     TEXT NOT NULL,
    PRIMARY KEY (org_id, symbol_id, model)
);
CREATE INDEX cg_vectors_model ON cg_vectors(org_id, model);

CREATE TABLE cg_jobs (
    id          TEXT PRIMARY KEY,
    org_id      TEXT NOT NULL,
    kind        TEXT NOT NULL,
    status      TEXT NOT NULL,
    progress    TEXT NOT NULL DEFAULT '{}',
    error       TEXT,
    created_at  TEXT NOT NULL,
    started_at  TEXT,
    finished_at TEXT
);
CREATE INDEX cg_jobs_org ON cg_jobs(org_id, status);
"#,
    r#"
CREATE TABLE cg_fts_ids (
    org_id TEXT NOT NULL,
    id     TEXT NOT NULL,
    rowid  INTEGER NOT NULL,
    PRIMARY KEY (org_id, id)
);
"#,
    r#"
CREATE TABLE cg_memory (
    org_id     TEXT NOT NULL,
    id         TEXT NOT NULL,
    repo       TEXT,
    kind       TEXT NOT NULL,
    title      TEXT NOT NULL,
    body       TEXT NOT NULL,
    tags       TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL,
    PRIMARY KEY (org_id, id)
);
CREATE INDEX cg_memory_org ON cg_memory(org_id, kind);

CREATE VIRTUAL TABLE cg_memory_fts USING fts5(
    id UNINDEXED,
    org_id UNINDEXED,
    title,
    body,
    tags,
    tokenize = 'unicode61'
);
"#,
    r#"
ALTER TABLE cg_repos ADD COLUMN files_seen INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cg_repos ADD COLUMN files_parsed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cg_repos ADD COLUMN files_skipped INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cg_repos ADD COLUMN errors INTEGER NOT NULL DEFAULT 0;
"#,
];

fn memory_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Memory> {
    let tags: String = row.get(5)?;
    Ok(Memory {
        id: row.get(0)?,
        repo: row.get(1)?,
        kind: row.get(2)?,
        title: row.get(3)?,
        body: row.get(4)?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        created_at: row.get(6)?,
    })
}

fn insert_node(tx: &Transaction<'_>, org_id: &str, node: &Node) -> Result<()> {
    let old_rowid: Option<i64> = tx
        .query_row(
            "SELECT rowid FROM cg_fts_ids WHERE org_id = ?1 AND id = ?2",
            params![org_id, node.id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(rowid) = old_rowid {
        tx.execute(
            "DELETE FROM cg_symbols_fts WHERE rowid = ?1",
            params![rowid],
        )?;
        tx.execute(
            "DELETE FROM cg_fts_ids WHERE org_id = ?1 AND id = ?2",
            params![org_id, node.id],
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO cg_nodes
         (id, org_id, repo, kind, name, path, line_start, line_end, col_start, col_end,
          language, visibility, signature, doc, parent, props)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            node.id,
            org_id,
            node.repo,
            node.kind.as_str(),
            node.name,
            node.path,
            node.line_start as i64,
            node.line_end as i64,
            node.col_start as i64,
            node.col_end as i64,
            node.language,
            node.visibility,
            node.signature,
            node.doc,
            node.parent,
            serde_json::to_string(&node.props)?,
        ],
    )?;
    let body = node
        .props
        .get("body_prefix")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    tx.execute(
        "INSERT INTO cg_symbols_fts (id, org_id, repo, name, signature, doc, body)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            node.id,
            org_id,
            node.repo,
            node.name,
            node.signature.as_deref().unwrap_or(""),
            node.doc.as_deref().unwrap_or(""),
            body,
        ],
    )?;
    let rowid = tx.last_insert_rowid();
    tx.execute(
        "INSERT OR REPLACE INTO cg_fts_ids (org_id, id, rowid) VALUES (?1, ?2, ?3)",
        params![org_id, node.id, rowid],
    )?;
    Ok(())
}

fn insert_edge(tx: &Transaction<'_>, org_id: &str, repo: &str, edge: &Edge) -> Result<()> {
    let id = format!("{}:{}:{}", edge.from, edge.kind.as_str(), edge.to);
    tx.execute(
        "INSERT OR REPLACE INTO cg_edges (id, org_id, repo, from_id, to_id, kind, line, props)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id,
            org_id,
            repo,
            edge.from,
            edge.to,
            edge.kind.as_str(),
            edge.line as i64,
            serde_json::to_string(&edge.props)?,
        ],
    )?;
    Ok(())
}

fn delete_nodes_for_path(tx: &Transaction<'_>, org_id: &str, repo: &str, path: &str) -> Result<()> {
    let ids: Vec<String> = {
        let mut stmt =
            tx.prepare("SELECT id FROM cg_nodes WHERE org_id = ?1 AND repo = ?2 AND path = ?3")?;
        let rows = stmt.query_map(params![org_id, repo, path], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<String>>>()?
    };
    for id in &ids {
        tx.execute(
            "DELETE FROM cg_edges WHERE org_id = ?1 AND (from_id = ?2 OR to_id = ?2)",
            params![org_id, id],
        )?;
        if let Some(rowid) = tx
            .query_row(
                "SELECT rowid FROM cg_fts_ids WHERE org_id = ?1 AND id = ?2",
                params![org_id, id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            tx.execute(
                "DELETE FROM cg_symbols_fts WHERE rowid = ?1",
                params![rowid],
            )?;
            tx.execute(
                "DELETE FROM cg_fts_ids WHERE org_id = ?1 AND id = ?2",
                params![org_id, id],
            )?;
        }
        tx.execute(
            "DELETE FROM cg_vectors WHERE org_id = ?1 AND symbol_id = ?2",
            params![org_id, id],
        )?;
    }
    tx.execute(
        "DELETE FROM cg_nodes WHERE org_id = ?1 AND repo = ?2 AND path = ?3",
        params![org_id, repo, path],
    )?;
    Ok(())
}

fn node_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Node> {
    let kind: String = r.get(1)?;
    let props: String = r.get(14)?;
    Ok(Node {
        id: r.get(0)?,
        kind: parse_node_kind(&kind),
        name: r.get(2)?,
        repo: r.get(3)?,
        path: r.get(4)?,
        line_start: r.get::<_, i64>(5)? as usize,
        line_end: r.get::<_, i64>(6)? as usize,
        col_start: r.get::<_, i64>(7)? as usize,
        col_end: r.get::<_, i64>(8)? as usize,
        language: r.get(9)?,
        visibility: r.get(10)?,
        signature: r.get(11)?,
        doc: r.get(12)?,
        parent: r.get(13)?,
        props: serde_json::from_str::<PropertyMap>(&props).unwrap_or_default(),
    })
}

fn edge_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Edge> {
    let kind: String = r.get(2)?;
    let props: String = r.get(4)?;
    Ok(Edge {
        from: r.get(0)?,
        to: r.get(1)?,
        kind: parse_edge_kind(&kind),
        line: r.get::<_, i64>(3)? as usize,
        props: serde_json::from_str::<PropertyMap>(&props).unwrap_or_default(),
    })
}

fn parse_node_kind(value: &str) -> NodeKind {
    match value {
        "file" => NodeKind::File,
        "function" => NodeKind::Function,
        "class" => NodeKind::Class,
        "interface" => NodeKind::Interface,
        "module" => NodeKind::Module,
        "variable" => NodeKind::Variable,
        "type" => NodeKind::Type,
        _ => NodeKind::Generic,
    }
}

fn parse_edge_kind(value: &str) -> EdgeKind {
    match value {
        "imports" => EdgeKind::Imports,
        "importsFrom" => EdgeKind::ImportsFrom,
        "contains" => EdgeKind::Contains,
        "calls" => EdgeKind::Calls,
        "invokes" => EdgeKind::Invokes,
        "instantiates" => EdgeKind::Instantiates,
        "extends" => EdgeKind::Extends,
        "implements" => EdgeKind::Implements,
        "uses" => EdgeKind::Uses,
        "defines" => EdgeKind::Defines,
        "references" => EdgeKind::References,
        "runtimeCalls" => EdgeKind::RuntimeCalls,
        _ => EdgeKind::Uses,
    }
}

fn fts_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|token| !token.is_empty())
        .map(|token| format!("\"{token}\"*"))
        .collect();
    (!tokens.is_empty()).then(|| tokens.join(" OR "))
}
