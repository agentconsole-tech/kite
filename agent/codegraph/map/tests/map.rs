//! Map projection integration: index an umbrella folder and project one repo.

use std::sync::Arc;

use codegraph_index::{CancelToken, IndexOptions, Indexer};
use codegraph_map::project_repo;
use codegraph_registry::Registry;
use codegraph_store::SqliteStore;
use tempfile::TempDir;

fn fixture() -> (TempDir, Arc<SqliteStore>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    for repo in ["a", "b", "shared"] {
        std::fs::create_dir_all(root.join(repo).join(".git")).unwrap();
        std::fs::create_dir_all(root.join(repo).join("src")).unwrap();
    }
    std::fs::create_dir_all(root.join("shared/Shared.Core")).unwrap();
    std::fs::write(
        root.join("a/src/a.ts"),
        "import { b } from \"b\";\nimport { shared } from \"Shared.Core.lib\";\nimport Stripe from \"stripe\";\nexport class Api { @Get(\"/users\") list() { return b() + shared(); } }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("b/src/b.ts"),
        "export function b() { return \"b\"; }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("shared/Shared.Core/lib.ts"),
        "export function shared() { return 1; }\n",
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
fn projects_services_routes_vendors_and_cross_repo_edges() {
    let (dir, store) = fixture();
    let map = project_repo(&store, "org", &dir.path().join("a")).unwrap();
    let again = project_repo(&store, "org", &dir.path().join("a")).unwrap();
    assert_eq!(
        serde_json::to_string(&map).unwrap(),
        serde_json::to_string(&again).unwrap(),
        "same graph, same Map"
    );
    assert!(map.nodes.iter().any(|node| node.id == "service:a"));
    assert!(map.nodes.iter().any(|node| node.id == "vendor:stripe"));
    assert!(map
        .nodes
        .iter()
        .find(|node| node.id == "service:a")
        .unwrap()
        .routes
        .iter()
        .any(|route| route.path == "/users"));
    assert!(map.edges.iter().any(|edge| edge.to == "vendor:stripe"));
    assert!(map.edges.iter().any(|edge| edge.to == "service:b"));
    assert!(
        map.edges.iter().any(|edge| edge.to == "service:shared"),
        "a namespace import resolves to the repo that owns the folder: {:?}",
        map.edges
    );
}
