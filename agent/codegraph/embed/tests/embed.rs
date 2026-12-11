//! Embedding pipeline integration: index a small repository, embed symbols and run
//! hybrid retrieval.

use std::sync::Arc;

use codegraph_embed::{embed_store, hybrid_search, HashEmbedder};
use codegraph_index::{CancelToken, IndexOptions, Indexer};
use codegraph_registry::Registry;
use codegraph_store::SqliteStore;
use tempfile::TempDir;

fn fixture() -> (TempDir, Arc<SqliteStore>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/a.ts"),
        "export class User { save() { db.write(this); } }\nexport function helper() { new User().save(); }\n",
    )
    .unwrap();
    let store = Arc::new(SqliteStore::open(&root.join(".kite/db.sqlite3")).unwrap());
    let indexer = Indexer::new(store.clone(), Registry::tier1());
    indexer
        .scan(
            "org",
            &[root.to_path_buf()],
            &IndexOptions::default(),
            &mut |_| {},
            &CancelToken::default(),
        )
        .unwrap();
    (dir, store)
}

#[test]
fn embeds_symbols_and_hybrid_search_finds_them() {
    let (_dir, store) = fixture();
    let embedder = HashEmbedder::default();
    let report = embed_store(&store, "org", &embedder, 100).unwrap();
    assert!(report.nodes >= 2, "{report:?}");
    assert_eq!(report.dim, 384);

    let hits = hybrid_search(&store, "org", "User", &embedder, 5).unwrap();
    assert!(!hits.is_empty(), "{hits:?}");
    let first = store.node("org", &hits[0].id).unwrap().unwrap();
    assert!(
        first.name.to_ascii_lowercase().contains("user"),
        "{first:?}"
    );
    assert!(hits.iter().any(|hit| hit.from_fts), "{hits:?}");
}
