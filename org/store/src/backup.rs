//! Database health and backups (`instance-operations/backup` and
//! `diagnostics`: `db:backup`, the doctor's database check).
//!
//! A backup is SQLite's `VACUUM INTO`: one consistent, compacted copy taken
//! while Kite keeps running (WAL readers aren't blocked). It never writes
//! over an existing file. Restoring is only ever *checked into a separate
//! copy* (`verify_backup`: restored to a throwaway file, integrity-checked,
//! counted, deleted),
//! Kite never swaps a backup in over the live database.
//! The same helpers work for Kite's other databases (Brain, People, agent
//! store) through `backup_sqlite_file` and `verify_sqlite_file`.

use std::path::Path;

use org_core::{OrgError, Result, Timestamp};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};

use crate::schema::MIGRATIONS;
use crate::{sql, OrgStore};

/// A run still marked running after this long is called stuck.
const STUCK_RUN_HOURS: i64 = 6;

/// The company database's health, for the doctor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DbHealth {
    /// `ok`, or SQLite's first complaint from `PRAGMA quick_check`.
    pub integrity: String,
    pub schema_version: usize,
    /// The newest version this build knows.
    pub latest_version: usize,
    /// Database size (pages × page size), WAL not counted.
    pub bytes: u64,
    pub orgs: i64,
    /// Runs queued or running now.
    pub live_runs: i64,
    /// Runs marked running that started more than 6 hours ago.
    pub stuck_runs: i64,
}

/// What a backup file holds, read from a throwaway restored copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupCheck {
    pub path: String,
    /// True when the integrity check passed and the schema is one this build can open.
    pub restorable: bool,
    pub integrity: String,
    pub schema_version: Option<usize>,
    pub bytes: u64,
    /// `bytes` in words.
    pub size: String,
    /// Row counts of the main tables (company backups only; empty otherwise).
    pub counts: Vec<(String, i64)>,
    /// Tables in the file (any database).
    pub tables: i64,
}

/// One top-level item of Kite's data folder and its size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageItem {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    /// `bytes` in words, e.g. `3.4 MB`.
    pub size: String,
    pub is_dir: bool,
}

/// What `backup_all` wrote and how each copy checked out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupReport {
    /// The new folder holding the copies.
    pub folder: String,
    /// One per database, each restored into a throwaway copy and checked.
    pub files: Vec<BackupCheck>,
    /// Every copy checked out.
    pub ok: bool,
    /// Total size in words.
    pub size: String,
}

fn quick_check(c: &Connection) -> Result<String> {
    c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))
        .map_err(sql::err)
}

fn db_bytes(c: &Connection) -> Result<u64> {
    let pages: i64 = c
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .map_err(sql::err)?;
    let size: i64 = c
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .map_err(sql::err)?;
    Ok((pages.max(0) * size.max(0)) as u64)
}

fn vacuum_into(c: &Connection, dest: &Path) -> Result<u64> {
    if dest.exists() {
        return Err(OrgError::conflict(
            format!(
                "{} already exists; a backup never overwrites a file",
                dest.display()
            ),
            None,
        ));
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| OrgError::storage(format!("Can't create {}: {e}", dir.display())))?;
    }
    let target = dest
        .to_str()
        .ok_or_else(|| OrgError::invalid("The backup path isn't valid text"))?;
    c.execute("VACUUM INTO ?1", [target])
        .map_err(|e| OrgError::storage(format!("The backup failed: {e}")))?;
    Ok(std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0))
}

impl OrgStore {
    /// The database's health: quick integrity check, schema version, size, live and stuck runs.
    pub fn db_health(&self, now: Timestamp) -> Result<DbHealth> {
        self.read(|c| {
            let count = |q: &str, p: &[&dyn rusqlite::ToSql]| {
                c.query_row(q, p, |r| r.get::<_, i64>(0)).map_err(sql::err)
            };
            let stuck_before = sql::ts(now - chrono::Duration::hours(STUCK_RUN_HOURS));
            Ok(DbHealth {
                integrity: quick_check(c)?,
                schema_version: count("SELECT version FROM schema_version", &[])? as usize,
                latest_version: MIGRATIONS.len(),
                bytes: db_bytes(c)?,
                orgs: count("SELECT COUNT(*) FROM orgs", &[])?,
                live_runs: count(
                    "SELECT COUNT(*) FROM runs WHERE status IN ('queued', 'running')",
                    &[],
                )?,
                stuck_runs: count(
                    "SELECT COUNT(*) FROM runs WHERE status = 'running' AND started_at < ?1",
                    &[&stuck_before],
                )?,
            })
        })
    }

    /// Write a consistent copy of the company database to `dest` (which must not exist); returns its size.
    pub fn backup_to(&self, dest: &Path) -> Result<u64> {
        self.read(|c| vacuum_into(c, dest))
    }
}

/// Back up any SQLite file (Brain, People, agent store) to `dest` from a read-only connection.
pub fn backup_sqlite_file(src: &Path, dest: &Path) -> Result<u64> {
    let c = Connection::open_with_flags(
        src,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| OrgError::storage(format!("Can't open {}: {e}", src.display())))?;
    vacuum_into(&c, dest)
}

/// Restore `path` into a throwaway copy, run `f` on that copy, then delete it.
/// The backup itself is only read (some checks, e.g. FTS5's, need a writable file).
fn on_scratch_copy<T>(path: &Path, f: impl FnOnce(&Connection) -> T) -> Result<T> {
    if !path.is_file() {
        return Err(OrgError::invalid(format!(
            "{} isn't a file",
            path.display()
        )));
    }
    let scratch = std::env::temp_dir().join(format!("kite-restore-check-{}.sqlite3", uuid_like()));
    std::fs::copy(path, &scratch)
        .map_err(|e| OrgError::storage(format!("Couldn't copy the backup to check it: {e}")))?;
    let out = Connection::open_with_flags(
        &scratch,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map(|c| f(&c));
    for ext in ["", "-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(format!("{}{ext}", scratch.display()));
    }
    out.map_err(|e| OrgError::invalid(format!("Can't open {}: {e}", path.display())))
}

fn uuid_like() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

fn integrity_and_tables(c: &Connection) -> (String, i64) {
    let integrity = c
        .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
        .unwrap_or_else(|e| e.to_string());
    let tables = c
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    (integrity, tables)
}

/// Check any SQLite backup by restoring it into a throwaway copy: integrity and table count.
pub fn verify_sqlite_file(path: &Path) -> Result<BackupCheck> {
    let (integrity, tables) = on_scratch_copy(path, integrity_and_tables)?;
    Ok(BackupCheck {
        path: path.display().to_string(),
        restorable: integrity == "ok" && tables > 0,
        integrity,
        schema_version: None,
        bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        size: org_core::doctor::human_bytes(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)),
        counts: vec![],
        tables,
    })
}

/// Check a company-database backup by restoring it into a separate throwaway
/// copy (verify restore only into a separate disposable target):
/// the integrity check, a schema this build can open, and row counts. Neither
/// the backup nor the live database is changed.
pub fn verify_backup(path: &Path) -> Result<BackupCheck> {
    let (integrity, tables, version, counts) = on_scratch_copy(path, |c| {
        let (integrity, tables) = integrity_and_tables(c);
        let version: Option<i64> = c
            .query_row("SELECT version FROM schema_version", [], |r| r.get(0))
            .ok();
        let counts: Vec<(String, i64)> = ["orgs", "agents", "tasks", "runs", "ledger"]
            .iter()
            .filter_map(|t| {
                c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| {
                    r.get::<_, i64>(0)
                })
                .ok()
                .map(|n| (t.to_string(), n))
            })
            .collect();
        (integrity, tables, version, counts)
    })?;
    let schema_version = version.map(|v| v as usize);
    Ok(BackupCheck {
        path: path.display().to_string(),
        restorable: integrity == "ok"
            && tables > 0
            && schema_version.is_some_and(|v| (1..=MIGRATIONS.len()).contains(&v)),
        integrity,
        schema_version,
        bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        size: org_core::doctor::human_bytes(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)),
        counts,
        tables,
    })
}

fn size_of(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        std::fs::read_dir(path)
            .map(|it| it.flatten().map(|e| size_of(&e.path())).sum())
            .unwrap_or(0)
    } else {
        meta.len()
    }
}

/// Kite's data folder, what's in it and the total, for Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageReport {
    pub data_dir: String,
    pub items: Vec<StorageItem>,
    /// Total size in words.
    pub size: String,
}

/// `storage_usage` plus the folder and the total.
pub fn storage_report(root: &Path) -> StorageReport {
    let items = storage_usage(root);
    let total = items.iter().map(|i| i.bytes).sum();
    StorageReport {
        data_dir: root.display().to_string(),
        items,
        size: org_core::doctor::human_bytes(total),
    }
}

/// Top-level items of Kite's data folder with their sizes, biggest first (links aren't followed).
pub fn storage_usage(root: &Path) -> Vec<StorageItem> {
    let mut out: Vec<StorageItem> = std::fs::read_dir(root)
        .map(|it| {
            it.flatten()
                .map(|e| {
                    let path = e.path();
                    let bytes = size_of(&path);
                    StorageItem {
                        name: e.file_name().to_string_lossy().into(),
                        bytes,
                        size: org_core::doctor::human_bytes(bytes),
                        is_dir: path.is_dir(),
                        path: path.display().to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    out
}

/// Folders under the data folder that hold no databases worth backing up (code checkouts, scratch).
const SKIP_DIRS: [&str; 7] = [
    "workspaces",
    "team-workspaces",
    "runs",
    "backups",
    "node_modules",
    ".git",
    "worktrees",
];

/// Every SQLite database under `data_dir` (up to 3 folders deep), relative paths, sorted.
pub fn databases_under(data_dir: &Path) -> Vec<std::path::PathBuf> {
    fn walk(dir: &Path, base: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let name = e.file_name().to_string_lossy().to_string();
            if meta.is_dir() {
                if depth < 3 && !SKIP_DIRS.contains(&name.as_str()) {
                    walk(&path, base, depth + 1, out);
                }
            } else if meta.is_file()
                && [".sqlite3", ".sqlite", ".db"]
                    .iter()
                    .any(|x| name.ends_with(x))
            {
                out.push(path.strip_prefix(base).unwrap_or(&path).to_path_buf());
            }
        }
    }
    let mut out = Vec::new();
    walk(data_dir, data_dir, 0, &mut out);
    out.sort();
    out
}

/// Back up every database in `data_dir` into a new folder `kite-backup-<stamp>`
/// under `dest_dir`, keeping their relative paths; the company database comes
/// from `store` (`org_rel` is its path inside `data_dir`). Each copy is then
/// restored into a throwaway file and checked. A copy that fails is reported,
/// not hidden; the folder is kept either way.
pub fn backup_all(
    store: &OrgStore,
    org_rel: &Path,
    data_dir: &Path,
    dest_dir: &Path,
    stamp: &str,
) -> Result<BackupReport> {
    let folder = dest_dir.join(format!("kite-backup-{stamp}"));
    // A backup inside the data folder dies with it.
    if dest_dir.starts_with(data_dir) {
        return Err(OrgError::invalid(
            "Pick a folder outside Kite's data folder",
        ));
    }
    if folder.exists() {
        return Err(OrgError::conflict(
            format!("{} already exists", folder.display()),
            None,
        ));
    }
    let mut files = Vec::new();
    let mut total = 0u64;
    for rel in databases_under(data_dir) {
        let dest = folder.join(&rel);
        let written = if rel == org_rel {
            store.backup_to(&dest)
        } else {
            backup_sqlite_file(&data_dir.join(&rel), &dest)
        };
        let check = match written {
            Ok(n) => {
                total += n;
                if rel == org_rel {
                    verify_backup(&dest)
                } else {
                    verify_sqlite_file(&dest)
                }
            }
            Err(e) => Err(e),
        };
        files.push(check.unwrap_or_else(|e| BackupCheck {
            path: dest.display().to_string(),
            restorable: false,
            integrity: e.to_string(),
            schema_version: None,
            bytes: 0,
            size: "0 B".into(),
            counts: vec![],
            tables: 0,
        }));
    }
    if files.is_empty() {
        return Err(OrgError::invalid("No databases found to back up"));
    }
    Ok(BackupReport {
        folder: folder.display().to_string(),
        ok: files.iter().all(|f| f.restorable),
        files,
        size: org_core::doctor::human_bytes(total),
    })
}
