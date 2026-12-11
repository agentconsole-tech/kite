//! SQLite store tests: persistence, FTS5, vectors, org isolation and cleanup.

use codegraph_core::{Edge, EdgeKind, Node, NodeKind, NodeQuery, PropertyMap};
use codegraph_store::SqliteStore;
use tempfile::TempDir;

fn node(id: &str, kind: NodeKind, name: &str) -> Node {
    Node {
        id: id.to_string(),
        kind,
        name: name.to_string(),
        repo: "repo".to_string(),
        path: "src/a.ts".to_string(),
        line_start: 1,
        line_end: 2,
        col_start: 0,
        col_end: 1,
        language: Some("typescript".to_string()),
        visibility: None,
        signature: None,
        doc: None,
        parent: None,
        props: PropertyMap::new(),
    }
}

fn edge(from: &str, to: &str, kind: EdgeKind) -> Edge {
    Edge {
        from: from.to_string(),
        to: to.to_string(),
        kind,
        line: 1,
        props: PropertyMap::new(),
    }
}

fn fixture() -> (TempDir, SqliteStore) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SqliteStore::open(&dir.path().join("codegraph.sqlite3")).expect("open");
    (dir, store)
}

#[test]
fn persists_graph_fts_and_vectors_across_reopen() {
    let (dir, store) = fixture();
    let file = node("repo:src/a.ts:file:src/a.ts", NodeKind::File, "src/a.ts");
    let func = node(
        "repo:src/a.ts:function:validateEmail",
        NodeKind::Function,
        "validateEmail",
    );
    let class = node("repo:src/a.ts:class:User", NodeKind::Class, "User");

    store
        .replace_file(
            "org",
            "repo",
            "src/a.ts",
            &[file.clone(), func.clone(), class.clone()],
            &[
                edge(&file.id, &func.id, EdgeKind::Contains),
                edge(&func.id, &class.id, EdgeKind::Calls),
            ],
        )
        .expect("replace");
    store
        .upsert_file("org", "repo", "src/a.ts", 42, 10)
        .expect("file");

    assert_eq!(store.schema_version().unwrap(), 4);
    assert_eq!(
        store.node("org", &func.id).unwrap().unwrap().name,
        "validateEmail"
    );
    assert_eq!(
        store
            .find_nodes(
                "org",
                &NodeQuery {
                    kind: Some(NodeKind::Function),
                    ..Default::default()
                }
            )
            .unwrap()
            .len(),
        1
    );
    assert_eq!(store.edges("org").unwrap().len(), 2);
    assert_eq!(
        store.file_hash("org", "repo", "src/a.ts").unwrap(),
        Some(42)
    );

    let stats = store.stats("org").unwrap();
    assert_eq!(stats.nodes, 3);
    assert_eq!(stats.edges, 2);
    assert_eq!(stats.nodes_by_kind.get("function"), Some(&1));

    let hits = store.search_fts("org", "validate", 10).unwrap();
    assert_eq!(hits.first().map(|h| h.id.as_str()), Some(func.id.as_str()));

    store
        .upsert_vector("org", &func.id, "bge-small", &[1.0, 0.0], "bge-small")
        .unwrap();
    store
        .upsert_vector("org", &class.id, "bge-small", &[0.0, 1.0], "bge-small")
        .unwrap();
    let vectors = store
        .search_vectors("org", "bge-small", &[1.0, 0.0], 5)
        .unwrap();
    assert_eq!(
        vectors.first().map(|h| h.id.as_str()),
        Some(func.id.as_str())
    );

    drop(store);
    let store = SqliteStore::open(&dir.path().join("codegraph.sqlite3")).expect("reopen");
    assert_eq!(store.schema_version().unwrap(), 4);
    assert!(store.node("org", &func.id).unwrap().is_some());
    assert_eq!(store.vector_count("org").unwrap(), 2);
}

#[test]
fn replace_file_removes_old_nodes_edges_fts_and_vectors() {
    let (_, store) = fixture();
    let old = node("repo:src/a.ts:function:old", NodeKind::Function, "old");
    let old_class = node("repo:src/a.ts:class:OldClass", NodeKind::Class, "OldClass");
    store
        .replace_file(
            "org",
            "repo",
            "src/a.ts",
            &[old.clone(), old_class.clone()],
            &[edge(&old.id, &old_class.id, EdgeKind::Calls)],
        )
        .unwrap();
    store
        .upsert_vector("org", &old.id, "bge-small", &[1.0], "s")
        .unwrap();

    let new = node("repo:src/a.ts:function:new", NodeKind::Function, "new");
    store
        .replace_file("org", "repo", "src/a.ts", &[new.clone()], &[])
        .unwrap();

    assert!(store.node("org", &old.id).unwrap().is_none());
    assert!(store.search_fts("org", "old", 10).unwrap().is_empty());
    assert_eq!(store.vector_count("org").unwrap(), 0);
    assert_eq!(store.edges("org").unwrap().len(), 0);
    assert!(store.node("org", &new.id).unwrap().is_some());
}

#[test]
fn remove_file_clears_hash_and_rows() {
    let (_, store) = fixture();
    let file = node("repo:src/a.ts:file:src/a.ts", NodeKind::File, "src/a.ts");
    store
        .replace_file("org", "repo", "src/a.ts", &[file.clone()], &[])
        .unwrap();
    store.upsert_file("org", "repo", "src/a.ts", 7, 3).unwrap();

    store.remove_file("org", "repo", "src/a.ts").unwrap();

    assert!(store.node("org", &file.id).unwrap().is_none());
    assert_eq!(store.file_hash("org", "repo", "src/a.ts").unwrap(), None);
    assert_eq!(store.stats("org").unwrap().nodes, 0);
}

#[test]
fn orgs_are_isolated_even_with_the_same_node_id() {
    let (_, store) = fixture();
    let one = node("repo:src/a.ts:function:run", NodeKind::Function, "run");
    let mut two = one.clone();
    two.name = "runAgain".to_string();

    store
        .replace_file("org1", "repo", "src/a.ts", &[one.clone()], &[])
        .unwrap();
    store
        .replace_file("org2", "repo", "src/a.ts", &[two.clone()], &[])
        .unwrap();
    store
        .upsert_vector("org1", &one.id, "m", &[1.0], "s")
        .unwrap();
    store
        .upsert_vector("org2", &two.id, "m", &[1.0], "s")
        .unwrap();

    assert_eq!(store.stats("org1").unwrap().nodes, 1);
    assert_eq!(store.stats("org2").unwrap().nodes, 1);
    assert_eq!(store.node("org1", &one.id).unwrap().unwrap().name, "run");
    assert_eq!(
        store.node("org2", &two.id).unwrap().unwrap().name,
        "runAgain"
    );

    store.delete_project("org1").unwrap();
    assert_eq!(store.stats("org1").unwrap().nodes, 0);
    assert_eq!(store.vector_count("org1").unwrap(), 0);
    assert_eq!(store.stats("org2").unwrap().nodes, 1);
    assert_eq!(store.vector_count("org2").unwrap(), 1);
}

#[test]
fn vector_search_orders_by_cosine() {
    let (_, store) = fixture();
    for (id, vec) in [("a", [1.0f32, 0.0]), ("b", [0.0, 1.0]), ("c", [0.8, 0.2])] {
        store.upsert_vector("org", id, "m", &vec, "s").unwrap();
    }
    let hits = store.search_vectors("org", "m", &[1.0, 0.0], 3).unwrap();
    let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["a", "c", "b"]);
}

#[test]
fn delete_project_clears_everything() {
    let (_, store) = fixture();
    let func = node("repo:src/a.ts:function:run", NodeKind::Function, "run");
    store
        .replace_file("org", "repo", "src/a.ts", &[func.clone()], &[])
        .unwrap();
    store.upsert_file("org", "repo", "src/a.ts", 1, 1).unwrap();
    store
        .upsert_vector("org", &func.id, "m", &[1.0], "s")
        .unwrap();

    store.delete_project("org").unwrap();

    assert_eq!(store.stats("org").unwrap().nodes, 0);
    assert_eq!(store.stats("org").unwrap().edges, 0);
    assert!(store.search_fts("org", "run", 10).unwrap().is_empty());
    assert_eq!(store.vector_count("org").unwrap(), 0);
    assert_eq!(store.file_hash("org", "repo", "src/a.ts").unwrap(), None);
}

#[test]
fn all_node_and_edge_kinds_round_trip() {
    let (_, store) = fixture();
    let node_kinds = [
        NodeKind::File,
        NodeKind::Function,
        NodeKind::Class,
        NodeKind::Interface,
        NodeKind::Module,
        NodeKind::Variable,
        NodeKind::Type,
        NodeKind::Generic,
    ];
    let edge_kinds = [
        EdgeKind::Imports,
        EdgeKind::ImportsFrom,
        EdgeKind::Contains,
        EdgeKind::Calls,
        EdgeKind::Invokes,
        EdgeKind::Instantiates,
        EdgeKind::Extends,
        EdgeKind::Implements,
        EdgeKind::Uses,
        EdgeKind::Defines,
        EdgeKind::References,
        EdgeKind::RuntimeCalls,
    ];

    let nodes: Vec<Node> = node_kinds
        .iter()
        .enumerate()
        .map(|(index, kind)| {
            let mut value = node(&format!("n{index}"), *kind, &format!("n{index}"));
            value
                .props
                .insert("complexity".into(), serde_json::json!(index));
            value
        })
        .collect();
    let edges: Vec<Edge> = edge_kinds
        .iter()
        .enumerate()
        .map(|(index, kind)| edge("n0", &format!("n{}", index % node_kinds.len()), *kind))
        .collect();

    store
        .replace_file("org", "repo", "src/a.ts", &nodes, &edges)
        .expect("replace");

    let read = store.find_nodes("org", &NodeQuery::default()).unwrap();
    assert_eq!(read.len(), node_kinds.len());
    assert!(read
        .iter()
        .any(|n| n.kind == NodeKind::Generic && n.props.contains_key("complexity")));

    let read_edges = store.edges("org").unwrap();
    assert_eq!(read_edges.len(), edge_kinds.len());
    for kind in edge_kinds {
        assert!(
            read_edges.iter().any(|e| e.kind == kind),
            "missing {kind:?}"
        );
    }
}

#[test]
fn memory_round_trips_searches_and_clears_with_the_project() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("db.sqlite3");
    let store = SqliteStore::open(&path).expect("open");
    let note = store
        .put_memory(
            "org",
            Some("api"),
            "decision",
            "Use WAL(fast)",
            "The graph uses WAL so reads don't block writes.",
            &["sqlite".into(), "storage".into()],
        )
        .expect("remember");
    assert_eq!(note.kind, "decision");
    assert_eq!(store.memories("org", 10).unwrap().len(), 1);

    let hits = store.search_memory("org", "WAL", 10).expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "Use WAL(fast)");
    assert_eq!(hits[0].tags, vec!["sqlite", "storage"]);
    // A query that breaks FTS syntax still finds by substring.
    assert_eq!(store.search_memory("org", "WAL(", 10).unwrap().len(), 1);
    assert!(store
        .search_memory("other-org", "WAL", 10)
        .unwrap()
        .is_empty());

    // Reopen: memory is on disk.
    drop(store);
    let store = SqliteStore::open(&path).expect("reopen");
    assert_eq!(store.memories("org", 10).unwrap()[0].title, "Use WAL(fast)");

    store.delete_project("org").expect("delete");
    assert!(store.memories("org", 10).unwrap().is_empty());
    assert!(store.search_memory("org", "WAL", 10).unwrap().is_empty());
}
