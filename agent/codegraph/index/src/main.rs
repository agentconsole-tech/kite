//! `codegraph-indexer` CLI: scan a project into a SQLite code graph.
//!
//! ```bash
//! cargo run -p codegraph-index --features "tier2 extra-languages" -- \
//!   --db /tmp/codegraph.sqlite3 --org demo --root /path/to/project
//! ```

use std::path::PathBuf;
use std::sync::Arc;

use codegraph_index::{CancelToken, IndexOptions, Indexer};
use codegraph_registry::Registry;
use codegraph_store::SqliteStore;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(root) = flag(&args, "--root") else {
        eprintln!("usage: codegraph-indexer --db <path> --org <id> --root <dir> [--max-files N] [--record-job]");
        std::process::exit(2);
    };
    let db = flag(&args, "--db").unwrap_or_else(|| "codegraph.sqlite3".to_string());
    let org = flag(&args, "--org").unwrap_or_else(|| "local".to_string());
    let max_files = flag(&args, "--max-files")
        .and_then(|value| value.parse().ok())
        .unwrap_or(20_000);
    let record_job = args.iter().any(|arg| arg == "--record-job");

    let store = Arc::new(
        SqliteStore::open(&PathBuf::from(db)).unwrap_or_else(|error| {
            eprintln!("open store: {error}");
            std::process::exit(1);
        }),
    );
    let indexer = Indexer::new(store, Registry::all());
    let options = IndexOptions {
        max_files,
        record_job,
        ..Default::default()
    };
    let mut progress = |value: codegraph_index::IndexProgress| {
        if value.files_seen % 500 == 0 || value.files_parsed > 0 && value.files_seen % 100 == 0 {
            eprintln!(
                "{}: seen {} parsed {} skipped {} errors {}",
                value.repo, value.files_seen, value.files_parsed, value.files_skipped, value.errors
            );
        }
    };
    match indexer.scan(
        &org,
        &[PathBuf::from(root)],
        &options,
        &mut progress,
        &CancelToken::default(),
    ) {
        Ok(report) => println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        ),
        Err(error) => {
            eprintln!("scan failed: {error}");
            std::process::exit(1);
        }
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
}
