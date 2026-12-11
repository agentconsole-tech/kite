//! # codegraph-index
//!
//! Incremental repository indexing for Kite's code intelligence: discover the
//! repositories under a project, walk each with its own ignore rules, parse changed
//! files, write the graph to SQLite, and report progress and metrics.
//!
//! **Ignore rules:** each repository is walked separately with its own `.gitignore`
//! and `.kiteignore`. The umbrella's `.gitignore` is deliberately not applied, so
//! nested repositories stay visible. Built-in build/dependency folders and lockfiles
//! are skipped.
//!
//! **Incremental:** content hashes skip unchanged files; changed files replace their
//! old nodes, edges, FTS rows and vectors; deleted files are removed.

mod build;
pub mod watch;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use codegraph_core::{Node, NodeKind, NodeQuery};
use codegraph_registry::Registry;
use codegraph_store::SqliteStore;
use codegraph_workspace::{discover_repos, Repo};
use ignore::WalkBuilder;
use serde::Serialize;

pub use build::NameIndex;

/// Indexing limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexOptions {
    /// Maximum files to visit across all repositories.
    pub max_files: usize,
    /// Files larger than this are skipped.
    pub max_file_size: u64,
    /// Maximum directory depth.
    pub max_depth: usize,
    /// Extra directory names to skip.
    pub extra_excludes: Vec<String>,
    /// Write a `cg_jobs` row for the scan.
    pub record_job: bool,
}

impl Default for IndexOptions {
    fn default() -> Self {
        Self {
            max_files: 20_000,
            max_file_size: 1024 * 1024,
            max_depth: 40,
            extra_excludes: Vec::new(),
            record_job: false,
        }
    }
}

/// Progress from one repository walk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexProgress {
    /// Repository label.
    pub repo: String,
    /// Files visited.
    pub files_seen: usize,
    /// Files parsed.
    pub files_parsed: usize,
    /// Files skipped as unchanged, binary or too large.
    pub files_skipped: usize,
    /// Parse or read errors.
    pub errors: usize,
}

/// What a scan did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexReport {
    /// Repository labels scanned.
    pub repos: Vec<String>,
    /// Files visited.
    pub files_seen: usize,
    /// Files parsed.
    pub files_parsed: usize,
    /// Files skipped.
    pub files_skipped: usize,
    /// Errors.
    pub errors: usize,
    /// Files removed because they disappeared.
    pub removed: usize,
    /// Nodes written.
    pub nodes: usize,
    /// Edges written.
    pub edges: usize,
    /// Hit `max_files`.
    pub truncated: bool,
    /// Cancelled before finishing.
    pub cancelled: bool,
    /// Files by language.
    pub languages: BTreeMap<String, usize>,
    /// Duration in milliseconds.
    pub duration_ms: u128,
}

/// Cancellation token shared by the UI and the scan.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// Ask the scan to stop at the next file.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Is cancellation requested?
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Indexing failure.
#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    /// Store failure.
    #[error("store: {0}")]
    Store(#[from] codegraph_store::StoreError),
    /// Invalid input.
    #[error("{0}")]
    Invalid(String),
    /// Watcher failure.
    #[error("watch: {0}")]
    Watch(String),
}

/// Result type.
pub type Result<T> = std::result::Result<T, IndexError>;

/// Incremental indexer.
pub struct Indexer {
    store: Arc<SqliteStore>,
    registry: Registry,
}

impl Indexer {
    /// Build an indexer over a store and parser registry.
    pub fn new(store: Arc<SqliteStore>, registry: Registry) -> Self {
        Self { store, registry }
    }

    /// Access the store.
    pub fn store(&self) -> &SqliteStore {
        &self.store
    }

    /// Scan one or more project roots.
    pub fn scan(
        &self,
        org_id: &str,
        roots: &[PathBuf],
        options: &IndexOptions,
        progress: &mut dyn FnMut(IndexProgress),
        cancel: &CancelToken,
    ) -> Result<IndexReport> {
        let started = Instant::now();
        let job = if options.record_job {
            Some(self.store.create_job(org_id, "scan")?)
        } else {
            None
        };
        let mut report = IndexReport::default();
        let before = self.store.stats(org_id)?;

        let outcome: Result<()> = (|| {
            for root in roots {
                if cancel.is_cancelled() {
                    report.cancelled = true;
                    return Ok(());
                }
                if !root.is_dir() {
                    return Err(IndexError::Invalid(format!(
                        "{} isn't a folder",
                        root.display()
                    )));
                }
                let mut repos = discover_repos(root);
                if repos.is_empty() {
                    let name = root
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("project")
                        .to_string();
                    repos.push(Repo {
                        name,
                        root: root.canonicalize().unwrap_or_else(|_| root.to_path_buf()),
                        relative: ".".to_string(),
                        is_root: true,
                    });
                }
                for repo in &repos {
                    if cancel.is_cancelled() {
                        report.cancelled = true;
                        break;
                    }
                    let repo_report = self.scan_repo(
                        org_id,
                        repo,
                        &repos,
                        options,
                        progress,
                        cancel,
                        &mut report,
                    )?;
                    report.repos.push(repo_report.name);
                    if let Some(job) = &job {
                        let _ = self
                            .store
                            .update_job(job, &serde_json::to_string(&report).unwrap_or_default());
                    }
                    report.files_seen += repo_report.files_seen;
                    report.files_parsed += repo_report.files_parsed;
                    report.files_skipped += repo_report.files_skipped;
                    report.errors += repo_report.errors;
                    report.removed += repo_report.removed;
                    report.nodes += repo_report.nodes;
                    report.edges += repo_report.edges;
                    report.truncated |= repo_report.truncated;
                    report.cancelled |= repo_report.cancelled;
                    for (language, count) in repo_report.languages {
                        *report.languages.entry(language).or_insert(0) += count;
                    }
                    if report.truncated || report.cancelled {
                        break;
                    }
                }
                if report.truncated || report.cancelled {
                    break;
                }
            }
            Ok(())
        })();

        if let Ok(after) = self.store.stats(org_id) {
            report.nodes = after.nodes.saturating_sub(before.nodes);
            report.edges = after.edges.saturating_sub(before.edges);
        }
        report.duration_ms = started.elapsed().as_millis();
        if let Some(job) = &job {
            let _ = self
                .store
                .update_job(job, &serde_json::to_string(&report).unwrap_or_default());
        }
        if let Some(job) = &job {
            match &outcome {
                Ok(()) if report.cancelled => self.store.finish_job(job, "cancelled", None)?,
                Ok(()) => self.store.finish_job(job, "done", None)?,
                Err(error) => self
                    .store
                    .finish_job(job, "failed", Some(&error.to_string()))?,
            }
        }
        outcome.map(|_| report)
    }

    fn scan_repo(
        &self,
        org_id: &str,
        repo: &Repo,
        all_repos: &[Repo],
        options: &IndexOptions,
        progress: &mut dyn FnMut(IndexProgress),
        cancel: &CancelToken,
        _report: &mut IndexReport,
    ) -> Result<RepoMetrics> {
        let mut metrics = RepoMetrics {
            name: repo.name.clone(),
            ..Default::default()
        };
        let head = git_head(&repo.root);
        self.store.upsert_repo(
            org_id,
            &repo.name,
            &repo.root.to_string_lossy(),
            if repo.is_root { "root" } else { "nested" },
            None,
            head.as_deref(),
            false,
        )?;

        let existing = self.store.find_nodes(
            org_id,
            &NodeQuery {
                repo: Some(repo.name.clone()),
                ..Default::default()
            },
        )?;
        let mut names = NameIndex::from_nodes(&existing);

        let nested: HashSet<PathBuf> = all_repos
            .iter()
            .filter(|other| other.root != repo.root)
            .filter(|other| other.root.starts_with(&repo.root))
            .map(|other| other.root.clone())
            .collect();
        let extra = options.extra_excludes.clone();
        let mut builder = WalkBuilder::new(&repo.root);
        builder
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .parents(false)
            .add_custom_ignore_filename(".kiteignore")
            .add_custom_ignore_filename(".codegraphignore")
            .max_depth(Some(options.max_depth));
        builder.filter_entry(move |entry| {
            let path = entry.path();
            if nested.contains(path) {
                return false;
            }
            let name = entry.file_name().to_string_lossy();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir
                && (SKIP_DIRS.contains(&name.as_ref())
                    || extra.iter().any(|skip| skip == name.as_ref()))
            {
                return false;
            }
            !(entry.file_type().map(|t| t.is_file()).unwrap_or(false)
                && (SKIP_FILES.contains(&name.as_ref())
                    || is_generated_name(&name)
                    || is_secret_name(&name)))
        });

        let mut seen: HashSet<String> = HashSet::new();
        for entry in builder.build() {
            if cancel.is_cancelled() {
                metrics.cancelled = true;
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    metrics.errors += 1;
                    continue;
                }
            };
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let path = entry.path();
            let Some(parser) = self.registry.parser_for(path) else {
                continue;
            };
            metrics.files_seen += 1;
            if metrics.files_seen + _report.files_seen > options.max_files {
                metrics.truncated = true;
                break;
            }
            let rel = path
                .strip_prefix(&repo.root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/");
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(_) => {
                    metrics.errors += 1;
                    continue;
                }
            };
            if metadata.len() > options.max_file_size {
                metrics.files_skipped += 1;
                seen.insert(rel);
                continue;
            }
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(_) => {
                    metrics.errors += 1;
                    continue;
                }
            };
            if bytes.iter().any(|byte| *byte == 0) {
                metrics.files_skipped += 1;
                seen.insert(rel);
                continue;
            }
            let Ok(source) = std::str::from_utf8(&bytes) else {
                metrics.files_skipped += 1;
                seen.insert(rel);
                continue;
            };
            let hash = fnv1a(&bytes);
            if self
                .store
                .file_hash(org_id, &repo.name, &rel)?
                .is_some_and(|old| old == hash as i64)
            {
                metrics.files_skipped += 1;
                seen.insert(rel);
                continue;
            }
            let parsed = match parser.parse(path, source) {
                Ok(parsed) => parsed,
                Err(_) => {
                    metrics.errors += 1;
                    continue;
                }
            };
            let (mut nodes, edges) = build::file_graph(
                &repo.name,
                &rel,
                parser.language(),
                source.lines().count(),
                &parsed,
                &mut names,
            );
            annotate_complexity(&mut nodes, source);
            self.store
                .replace_file(org_id, &repo.name, &rel, &nodes, &edges)?;
            self.store
                .upsert_file(org_id, &repo.name, &rel, hash as i64, metadata.len() as i64)?;
            metrics.files_parsed += 1;
            metrics.nodes += nodes.len();
            metrics.edges += edges.len();
            *metrics
                .languages
                .entry(parser.language().to_string())
                .or_insert(0) += 1;
            seen.insert(rel);
            if metrics.files_seen % 100 == 0 {
                progress(IndexProgress {
                    repo: repo.name.clone(),
                    files_seen: metrics.files_seen,
                    files_parsed: metrics.files_parsed,
                    files_skipped: metrics.files_skipped,
                    errors: metrics.errors,
                });
            }
        }

        if !metrics.cancelled {
            for (path, _) in self.store.files(org_id, &repo.name)? {
                if !seen.contains(&path) {
                    self.store.remove_file(org_id, &repo.name, &path)?;
                    metrics.removed += 1;
                }
            }
        }

        let dominant = metrics
            .languages
            .iter()
            .max_by_key(|(_, count)| **count)
            .map(|(language, _)| language.clone());
        self.store.upsert_repo(
            org_id,
            &repo.name,
            &repo.root.to_string_lossy(),
            if repo.is_root { "root" } else { "nested" },
            dominant.as_deref(),
            head.as_deref(),
            metrics.truncated,
        )?;
        self.store.set_repo_stats(
            org_id,
            &repo.name,
            metrics.files_seen,
            metrics.files_parsed,
            metrics.files_skipped,
            metrics.errors,
        )?;
        progress(IndexProgress {
            repo: repo.name.clone(),
            files_seen: metrics.files_seen,
            files_parsed: metrics.files_parsed,
            files_skipped: metrics.files_skipped,
            errors: metrics.errors,
        });
        Ok(metrics)
    }
}

#[derive(Debug, Default)]
struct RepoMetrics {
    name: String,
    files_seen: usize,
    files_parsed: usize,
    files_skipped: usize,
    errors: usize,
    removed: usize,
    nodes: usize,
    edges: usize,
    truncated: bool,
    cancelled: bool,
    languages: BTreeMap<String, usize>,
}

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "bin",
    "obj",
    "coverage",
    "logs",
    "tmp",
    "vendor",
    "venv",
    ".venv",
    "__pycache__",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".parcel-cache",
    ".cache",
    ".cargo",
    ".bundle",
    ".gradle",
    ".kotlin",
    "Pods",
    "DerivedData",
    "packages",
    "artifacts",
    "TestResults",
];

const SKIP_FILES: &[&str] = &[
    "pnpm-lock.yaml",
    "package-lock.json",
    "yarn.lock",
    "Cargo.lock",
    "composer.lock",
    "Gemfile.lock",
    "poetry.lock",
    "Pipfile.lock",
    "go.sum",
];

fn is_generated_name(name: &str) -> bool {
    name.ends_with(".min.js") || name.ends_with(".min.mjs") || name.ends_with(".min.css")
}

fn is_secret_name(name: &str) -> bool {
    matches!(
        name,
        ".env" | "id_rsa" | "id_ed25519" | "known_hosts" | "authorized_keys"
    ) || name.starts_with(".env.")
        || [".pem", ".key", ".p12", ".pfx", ".crt", ".gpg", ".kdbx"]
            .iter()
            .any(|ext| name.ends_with(ext))
}

/// Approximate cyclomatic complexity from a function's source text.
///
/// One point for the function itself, plus decision points. It is deliberately
/// language-agnostic: parsers don't all expose a complexity field, but every
/// function has a line range. Comments can inflate it slightly; Guard treats it
/// as a hint, not a hard rule.
fn annotate_complexity(nodes: &mut [Node], source: &str) {
    let lines: Vec<&str> = source.lines().collect();
    for node in nodes
        .iter_mut()
        .filter(|node| node.kind == NodeKind::Function)
    {
        let start = node.line_start.saturating_sub(1).min(lines.len());
        let end = node.line_end.min(lines.len());
        if start >= end {
            continue;
        }
        let text = lines[start..end].join("\n");
        if node.props.contains_key("complexity") {
            continue;
        }
        let score = 1 + decision_points(&text);
        node.props
            .insert("complexity".into(), serde_json::json!(score));
    }
}

fn decision_points(text: &str) -> usize {
    let mut score = 0;
    for token in
        text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '&' || c == '|' || c == '?'))
    {
        score += match token {
            "if" | "for" | "while" | "case" | "catch" | "when" | "elif" | "elseif" => 1,
            "&&" | "||" | "?" => 1,
            _ => 0,
        };
    }
    score
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn git_head(root: &Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let head = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!head.is_empty()).then_some(head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp() -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("codegraph-index-{nanos}"))
    }

    #[test]
    fn complexity_counts_language_neutral_decisions() {
        assert_eq!(decision_points("let x = 1;"), 0);
        assert_eq!(decision_points("if (a && b) { for (;;) {} }"), 3);
        assert_eq!(decision_points("switch (n) { case 1: break; }"), 1);
        assert_eq!(decision_points("try {} catch (e) {}"), 1);
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("git");
        assert!(output.status.success(), "git {args:?}");
    }

    fn repo_at(path: &Path) {
        fs::create_dir_all(path).unwrap();
        git(path, &["init", "-q", "-b", "main"]);
        git(path, &["config", "user.name", "Test"]);
        git(path, &["config", "user.email", "test@example.com"]);
    }

    #[test]
    fn scans_nested_repos_and_honours_kiteignore_and_lockfiles() {
        let root = temp();
        repo_at(&root);
        repo_at(&root.join("nested"));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(".gitignore"), "nested/\n").unwrap();
        fs::write(root.join(".kiteignore"), "src/ignored.ts\n").unwrap();
        fs::write(
            root.join("src/app.ts"),
            "import { db } from \"./db\";\nclass User { save() { db.write(this); } }\n",
        )
        .unwrap();
        fs::write(root.join("src/ignored.ts"), "export const ignored = 1;\n").unwrap();
        fs::write(root.join("pnpm-lock.yaml"), "lock: true\n").unwrap();
        fs::write(
            root.join("nested/Program.cs"),
            "namespace Shop { class Order { } }\n",
        )
        .unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);

        let store = Arc::new(SqliteStore::open(&root.join(".kite/codegraph.sqlite3")).unwrap());
        let indexer = Indexer::new(store.clone(), Registry::tier1());
        let mut progress = |_| {};
        let report = indexer
            .scan(
                "org",
                &[root.clone()],
                &IndexOptions::default(),
                &mut progress,
                &CancelToken::default(),
            )
            .unwrap();

        assert_eq!(report.repos.len(), 2, "{report:?}");
        assert!(report.files_parsed >= 2, "{report:?}");
        assert_eq!(report.errors, 0);
        assert!(report.languages.contains_key("typescript"));
        assert!(report.languages.contains_key("csharp"));
        assert!(store
            .search_fts("org", "User", 10)
            .unwrap()
            .iter()
            .any(|h| h.id.contains("User")));
        assert!(!store
            .find_nodes(
                "org",
                &NodeQuery {
                    name: Some("ignored".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .iter()
            .any(|n| n.path.ends_with("ignored.ts")));
        assert!(!store
            .find_nodes(
                "org",
                &NodeQuery {
                    path: Some("pnpm-lock".into()),
                    ..Default::default()
                }
            )
            .unwrap()
            .iter()
            .any(|n| n.path.contains("pnpm-lock")));

        // Second scan skips unchanged files.
        let report2 = indexer
            .scan(
                "org",
                &[root.clone()],
                &IndexOptions::default(),
                &mut progress,
                &CancelToken::default(),
            )
            .unwrap();
        assert_eq!(report2.files_parsed, 0, "{report2:?}");
        assert!(report2.files_skipped >= 2);

        // A changed file is parsed again; a deleted file is removed.
        fs::write(root.join("src/app.ts"), "export const changed = 1;\n").unwrap();
        fs::remove_file(root.join("nested/Program.cs")).unwrap();
        let report3 = indexer
            .scan(
                "org",
                &[root.clone()],
                &IndexOptions::default(),
                &mut progress,
                &CancelToken::default(),
            )
            .unwrap();
        assert!(report3.files_parsed >= 1, "{report3:?}");
        assert!(report3.removed >= 1, "{report3:?}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancellation_stops_the_scan() {
        let root = temp();
        repo_at(&root);
        fs::write(root.join("a.ts"), "export const a = 1;\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "init"]);
        let store = Arc::new(SqliteStore::open(&root.join(".kite/db.sqlite3")).unwrap());
        let indexer = Indexer::new(store, Registry::tier1());
        let token = CancelToken::default();
        token.cancel();
        let report = indexer
            .scan(
                "org",
                &[root.clone()],
                &IndexOptions::default(),
                &mut |_| {},
                &token,
            )
            .unwrap();
        assert!(report.cancelled);
        assert_eq!(report.files_parsed, 0);
        let _ = fs::remove_dir_all(&root);
    }
}
