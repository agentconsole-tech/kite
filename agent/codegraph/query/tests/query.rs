//! Query-engine integration: index a small TypeScript repository, then exercise
//! search, callers/callees, impact, cycles, entry points, summaries and tests.

use std::sync::Arc;

use codegraph_index::{CancelToken, IndexOptions, Indexer};
use codegraph_query::{QueryEngine, SearchOptions};
use codegraph_registry::Registry;
use codegraph_store::SqliteStore;
use tempfile::TempDir;

fn fixture() -> (TempDir, Arc<SqliteStore>, QueryEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/a.ts"),
        r#"
import { b } from "./b";

export class User {
  @Get("/users")
  save() { b(); }
}

export function main() {
  new User().save();
}
"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/b.ts"),
        r#"
import { main } from "./a";

export function b() {
  main();
}

export function testSave() {
  b();
}
"#,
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
    let engine = QueryEngine::new(store.clone());
    (dir, store, engine)
}

fn repo_of(store: &SqliteStore) -> String {
    store
        .find_nodes(
            "org",
            &codegraph_core::NodeQuery {
                kind: Some(codegraph_core::NodeKind::File),
                ..Default::default()
            },
        )
        .unwrap()
        .into_iter()
        .next()
        .expect("a file")
        .repo
}

fn id_of(store: &SqliteStore, name: &str) -> String {
    store
        .find_nodes(
            "org",
            &codegraph_core::NodeQuery {
                name: Some(name.into()),
                ..Default::default()
            },
        )
        .unwrap()
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("missing {name}"))
        .id
}

#[test]
fn search_info_calls_and_impact_work() {
    let (_dir, store, engine) = fixture();
    let hits = engine
        .symbol_search("org", "User", &SearchOptions::default())
        .unwrap();
    assert!(hits.iter().any(|hit| hit.node.name == "User"), "{hits:?}");

    let save = id_of(&store, "save");
    let info = engine.symbol_info("org", &save).unwrap().unwrap();
    assert_eq!(info.node.name, "save");
    assert!(info.callers.iter().any(|n| n.name == "main"), "{info:?}");

    let callers = engine.callers("org", &save, 2).unwrap();
    assert!(callers.iter().any(|n| n.node.name == "main"), "{callers:?}");

    let impact = engine.impact("org", &save).unwrap();
    assert!(impact.direct.iter().any(|n| n.name == "main"), "{impact:?}");
}

#[test]
fn dependency_cycles_entry_points_and_summaries_work() {
    let (_dir, _store, engine) = fixture();

    let repo = repo_of(engine.store());
    let cycles = engine.circular_deps("org", &repo).unwrap();
    assert!(!cycles.is_empty(), "{cycles:?}");
    assert!(cycles
        .iter()
        .any(|cycle| cycle.files.iter().any(|f| f.ends_with("a.ts"))));

    let entries = engine.entry_points("org", &repo, false).unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| entry.route.as_deref() == Some("/users")),
        "{entries:?}"
    );

    let summary = engine.module_summary("org", &repo, "src").unwrap();
    assert!(summary.files >= 2);
    assert!(summary.functions >= 4, "{summary:?}");

    let users = engine.by_imports("org", &repo, "./b").unwrap();
    assert!(
        users.iter().any(|node| node.path.ends_with("a.ts")),
        "{users:?}"
    );
}

#[test]
fn relation_and_pr_queries_work() {
    let (_dir, store, engine) = fixture();
    let repo = repo_of(&store);
    let b = id_of(&store, "b");
    let tests = engine.related_tests("org", &b).unwrap();
    assert!(
        tests.iter().any(|node| node.name == "testSave"),
        "{tests:?}"
    );

    let signatures = engine.by_signature("org", &repo, "b", 0, 2, None).unwrap();
    assert!(signatures.iter().any(|node| node.name == "b"));

    let pattern = engine.pattern_search("org", &repo, "User").unwrap();
    assert!(pattern.iter().any(|node| node.name == "User"));
}
