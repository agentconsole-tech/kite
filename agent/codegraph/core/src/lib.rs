//! # codegraph-core
//!
//! The graph model behind Kite's code intelligence: nodes, edges, properties,
//! stable IDs, traversal algorithms and summary statistics. It is pure data and
//! algorithms — no filesystem, no SQLite, no Tauri and no org logic.
//!
//! Behaviour reference: CodeGraph's graph entity/relationship model
//! (`crates/codegraph`), rewritten for Kite. Kite adds stable IDs because
//! CodeGraph assigns sequential IDs that are not stable across reindexes.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

/// A stable node identifier.
pub type NodeId = String;

/// A property value stored with a node or edge.
pub type PropertyValue = serde_json::Value;

/// Extra properties keyed by name.
pub type PropertyMap = BTreeMap<String, PropertyValue>;

/// Keys that must never reach a Map snapshot or a review export.
const MAP_UNSAFE_KEYS: &[&str] = &[
    "body",
    "body_prefix",
    "source",
    "source_text",
    "content",
    "text",
    "doc",
    "docstring",
];

/// What a graph node represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    /// A source file.
    File,
    /// A function, method or procedure.
    Function,
    /// A class, struct or type definition.
    Class,
    /// An interface, trait or protocol.
    Interface,
    /// A module, namespace or package.
    Module,
    /// A variable, constant or field.
    Variable,
    /// A type alias or primitive type.
    Type,
    /// A custom entity.
    Generic,
}

impl NodeKind {
    /// Lower-case label used in stable IDs and reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Function => "function",
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Module => "module",
            Self::Variable => "variable",
            Self::Type => "type",
            Self::Generic => "generic",
        }
    }
}

/// What an edge means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EdgeKind {
    /// File A imports file B.
    Imports,
    /// File A imports symbols from B.
    ImportsFrom,
    /// A parent contains a child.
    Contains,
    /// Function A calls function B.
    Calls,
    /// Function invokes a method.
    Invokes,
    /// Function creates an instance.
    Instantiates,
    /// Class A extends class B.
    Extends,
    /// Class implements an interface or trait.
    Implements,
    /// Generic usage.
    Uses,
    /// Module defines an entity.
    Defines,
    /// Generic reference.
    References,
    /// An HTTP client call reaches a route handler.
    RuntimeCalls,
}

impl EdgeKind {
    /// Lower-case label used in reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Imports => "imports",
            Self::ImportsFrom => "importsFrom",
            Self::Contains => "contains",
            Self::Calls => "calls",
            Self::Invokes => "invokes",
            Self::Instantiates => "instantiates",
            Self::Extends => "extends",
            Self::Implements => "implements",
            Self::Uses => "uses",
            Self::Defines => "defines",
            Self::References => "references",
            Self::RuntimeCalls => "runtimeCalls",
        }
    }
}

/// One node in the graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    /// Stable ID.
    pub id: NodeId,
    /// What it is.
    pub kind: NodeKind,
    /// Display name.
    pub name: String,
    /// Repository label.
    pub repo: String,
    /// Path relative to the repository root.
    pub path: String,
    /// First line (1-based).
    pub line_start: usize,
    /// Last line (1-based).
    pub line_end: usize,
    /// First column (0-based).
    pub col_start: usize,
    /// Last column (0-based).
    pub col_end: usize,
    /// Language, when known.
    pub language: Option<String>,
    /// Visibility, when known.
    pub visibility: Option<String>,
    /// Signature, when known.
    pub signature: Option<String>,
    /// Documentation, when known.
    pub doc: Option<String>,
    /// Parent qualified name, when known.
    pub parent: Option<String>,
    /// Extra properties (complexity, flags, route, ...).
    #[serde(default)]
    pub props: PropertyMap,
}

/// One edge in the graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    /// Source node.
    pub from: NodeId,
    /// Target node.
    pub to: NodeId,
    /// What the edge means.
    pub kind: EdgeKind,
    /// Where the relationship appears.
    pub line: usize,
    /// Extra properties.
    #[serde(default)]
    pub props: PropertyMap,
}

/// Counts by node and edge kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphStats {
    /// Total nodes.
    pub nodes: usize,
    /// Nodes by kind label.
    pub nodes_by_kind: BTreeMap<String, usize>,
    /// Total edges.
    pub edges: usize,
    /// Edges by kind label.
    pub edges_by_kind: BTreeMap<String, usize>,
}

/// A simple node filter used by the store and query layers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeQuery {
    /// Company scope.
    pub org_id: Option<String>,
    /// Repository label.
    pub repo: Option<String>,
    /// Node kind.
    pub kind: Option<NodeKind>,
    /// Exact name.
    pub name: Option<String>,
    /// Path prefix.
    pub path: Option<String>,
    /// Maximum rows.
    pub limit: Option<usize>,
}

impl NodeQuery {
    /// Does this node match the filter?
    pub fn matches(&self, node: &Node) -> bool {
        self.kind.is_none_or(|kind| node.kind == kind)
            && self.name.as_ref().is_none_or(|name| &node.name == name)
            && self
                .path
                .as_ref()
                .is_none_or(|path| node.path.starts_with(path))
    }
}

/// An in-memory graph.
///
/// A SQLite-backed graph is the product store; this type is the pure model used by
/// the spike and by tests.
#[derive(Debug, Default)]
pub struct Graph {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    by_id: HashMap<NodeId, usize>,
    by_name: HashMap<String, Vec<NodeId>>,
    outgoing: HashMap<NodeId, Vec<NodeId>>,
    incoming: HashMap<NodeId, Vec<NodeId>>,
}

impl Graph {
    /// Add a node and return its ID. A duplicate ID replaces the previous node's
    /// data but keeps its position, so reindexing a file is stable.
    pub fn add_node(&mut self, node: Node) -> NodeId {
        let id = node.id.clone();
        if let Some(&index) = self.by_id.get(&id) {
            let old_name = self.nodes[index].name.clone();
            if old_name != node.name {
                if let Some(ids) = self.by_name.get_mut(&old_name) {
                    ids.retain(|existing| existing != &id);
                }
                self.by_name
                    .entry(node.name.clone())
                    .or_default()
                    .push(id.clone());
            }
            self.nodes[index] = node;
        } else {
            let index = self.nodes.len();
            self.by_id.insert(id.clone(), index);
            self.by_name
                .entry(node.name.clone())
                .or_default()
                .push(id.clone());
            self.outgoing.entry(id.clone()).or_default();
            self.incoming.entry(id.clone()).or_default();
            self.nodes.push(node);
        }
        id
    }

    /// Add an edge. Duplicate edges are ignored.
    pub fn add_edge(&mut self, edge: Edge) {
        if self
            .edges
            .iter()
            .any(|e| e.from == edge.from && e.to == edge.to && e.kind == edge.kind)
        {
            return;
        }
        self.outgoing
            .entry(edge.from.clone())
            .or_default()
            .push(edge.to.clone());
        self.incoming
            .entry(edge.to.clone())
            .or_default()
            .push(edge.from.clone());
        self.edges.push(edge);
    }

    /// Get a node by ID.
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.by_id.get(id).map(|&i| &self.nodes[i])
    }

    /// IDs of nodes with this display name.
    pub fn find_by_name(&self, name: &str) -> &[NodeId] {
        self.by_name.get(name).map_or(&[], Vec::as_slice)
    }

    /// All nodes.
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// All edges.
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Outgoing neighbors of a node.
    pub fn out_neighbors(&self, id: &str) -> &[NodeId] {
        self.outgoing.get(id).map_or(&[], Vec::as_slice)
    }

    /// Incoming neighbors of a node.
    pub fn in_neighbors(&self, id: &str) -> &[NodeId] {
        self.incoming.get(id).map_or(&[], Vec::as_slice)
    }

    /// Breadth-first traversal from `start`, up to `max_depth` edges.
    pub fn bfs(&self, start: &str, max_depth: usize) -> Vec<NodeId> {
        if self.node(start).is_none() {
            return Vec::new();
        }
        let mut seen: HashSet<NodeId> = HashSet::new();
        let mut queue: VecDeque<(NodeId, usize)> = VecDeque::new();
        let mut out = Vec::new();
        seen.insert(start.to_string());
        queue.push_back((start.to_string(), 0));
        while let Some((id, depth)) = queue.pop_front() {
            out.push(id.clone());
            if depth >= max_depth {
                continue;
            }
            for next in self.out_neighbors(&id) {
                if seen.insert(next.clone()) {
                    queue.push_back((next.clone(), depth + 1));
                }
            }
        }
        out
    }

    /// Depth-first preorder traversal from `start`, up to `max_depth` edges.
    pub fn dfs(&self, start: &str, max_depth: usize) -> Vec<NodeId> {
        if self.node(start).is_none() {
            return Vec::new();
        }
        let mut seen: HashSet<NodeId> = HashSet::new();
        let mut stack: Vec<(NodeId, usize)> = vec![(start.to_string(), 0)];
        let mut out = Vec::new();
        while let Some((id, depth)) = stack.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            out.push(id.clone());
            if depth >= max_depth {
                continue;
            }
            for next in self.out_neighbors(&id).iter().rev() {
                if !seen.contains(next) {
                    stack.push((next.clone(), depth + 1));
                }
            }
        }
        out
    }

    /// Strongly connected components (Kosaraju, iterative).
    pub fn strongly_connected_components(&self) -> Vec<Vec<NodeId>> {
        let mut visited: HashSet<NodeId> = HashSet::new();
        let mut order: Vec<NodeId> = Vec::new();

        for node in &self.nodes {
            if visited.contains(&node.id) {
                continue;
            }
            let mut stack: Vec<(NodeId, bool)> = vec![(node.id.clone(), false)];
            while let Some((id, expanded)) = stack.pop() {
                if expanded {
                    order.push(id);
                    continue;
                }
                if !visited.insert(id.clone()) {
                    continue;
                }
                stack.push((id.clone(), true));
                for next in self.out_neighbors(&id).iter().rev() {
                    if !visited.contains(next) {
                        stack.push((next.clone(), false));
                    }
                }
            }
        }

        let mut assigned: HashSet<NodeId> = HashSet::new();
        let mut components = Vec::new();
        for id in order.into_iter().rev() {
            if !assigned.insert(id.clone()) {
                continue;
            }
            let mut component = Vec::new();
            let mut stack = vec![id];
            while let Some(current) = stack.pop() {
                component.push(current.clone());
                for previous in self.in_neighbors(&current) {
                    if assigned.insert(previous.clone()) {
                        stack.push(previous.clone());
                    }
                }
            }
            component.sort();
            components.push(component);
        }
        components
    }

    /// All simple paths from `from` to `to`, up to `max_depth` edges.
    pub fn find_paths(&self, from: &str, to: &str, max_depth: usize) -> Vec<Vec<NodeId>> {
        let mut result = Vec::new();
        if self.node(from).is_none() || self.node(to).is_none() {
            return result;
        }
        let mut path = vec![from.to_string()];
        let mut seen = HashSet::from([from.to_string()]);
        self.paths(from, to, max_depth, &mut path, &mut seen, &mut result);
        result
    }

    fn paths(
        &self,
        current: &str,
        target: &str,
        max_depth: usize,
        path: &mut Vec<NodeId>,
        seen: &mut HashSet<NodeId>,
        result: &mut Vec<Vec<NodeId>>,
    ) {
        if current == target {
            result.push(path.clone());
            return;
        }
        if path.len() > max_depth {
            return;
        }
        for next in self.out_neighbors(current) {
            if !seen.insert(next.clone()) {
                continue;
            }
            path.push(next.clone());
            self.paths(next, target, max_depth, path, seen, result);
            path.pop();
            seen.remove(next);
        }
    }

    /// Summary counts.
    pub fn stats(&self) -> GraphStats {
        let mut stats = GraphStats {
            nodes: self.nodes.len(),
            edges: self.edges.len(),
            ..Default::default()
        };
        for node in &self.nodes {
            *stats
                .nodes_by_kind
                .entry(node.kind.as_str().to_string())
                .or_insert(0) += 1;
        }
        for edge in &self.edges {
            *stats
                .edges_by_kind
                .entry(edge.kind.as_str().to_string())
                .or_insert(0) += 1;
        }
        stats
    }
}

/// Build a stable node ID.
///
/// Format: `repo:path:kind:qualified-name`. Callers pass a qualified name that is
/// unique inside the file; the spike falls back to `parent:line` when a language
/// gives no name.
pub fn stable_id(repo: &str, path: &str, kind: NodeKind, qualified: &str) -> String {
    format!("{repo}:{path}:{}:{qualified}", kind.as_str())
}

/// Copy properties that are safe for a Map snapshot or a review export.
///
/// Source bodies and docs stay in the graph/vector store; they never reach
/// `.kite/map.json`.
pub fn map_safe_props(props: &PropertyMap) -> PropertyMap {
    props
        .iter()
        .filter(|(key, _)| !MAP_UNSAFE_KEYS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn edge(from: &str, to: &str) -> Edge {
        Edge {
            from: from.to_string(),
            to: to.to_string(),
            kind: EdgeKind::Calls,
            line: 1,
            props: PropertyMap::new(),
        }
    }

    fn chain() -> Graph {
        let mut graph = Graph::default();
        for (id, name) in [("a", "a"), ("b", "b"), ("c", "c")] {
            graph.add_node(node(id, NodeKind::Function, name));
        }
        graph.add_edge(edge("a", "b"));
        graph.add_edge(edge("b", "c"));
        graph
    }

    #[test]
    fn stable_ids_name_repo_path_kind_and_symbol() {
        assert_eq!(
            stable_id("repo", "src/a.ts", NodeKind::Function, "User.save"),
            "repo:src/a.ts:function:User.save"
        );
    }

    #[test]
    fn graph_replaces_duplicate_nodes_and_dedupes_edges() {
        let mut graph = Graph::default();
        graph.add_node(node("a", NodeKind::File, "a"));
        graph.add_node(node("b", NodeKind::Function, "run"));
        graph.add_node(node("b", NodeKind::Function, "run"));
        graph.add_edge(edge("a", "b"));
        graph.add_edge(edge("a", "b"));

        let stats = graph.stats();
        assert_eq!(stats.nodes, 2);
        assert_eq!(stats.edges, 1);
        assert_eq!(graph.find_by_name("run"), ["b".to_string()]);
    }

    #[test]
    fn traversals_visit_the_expected_nodes() {
        let graph = chain();
        assert_eq!(graph.bfs("a", 2), ["a", "b", "c"]);
        assert_eq!(graph.dfs("a", 2), ["a", "b", "c"]);
        assert_eq!(
            graph.find_paths("a", "c", 2),
            vec![vec!["a".to_string(), "b".to_string(), "c".to_string()]]
        );
    }

    #[test]
    fn scc_finds_the_cycle_and_singletons() {
        let mut graph = chain();
        graph.add_edge(edge("c", "a"));
        let components = graph.strongly_connected_components();
        assert!(components.iter().any(|c| c.len() == 3));
    }

    #[test]
    fn map_safe_props_drops_source_and_docs() {
        let mut props = PropertyMap::new();
        props.insert("body_prefix".into(), serde_json::json!("secret"));
        props.insert("doc".into(), serde_json::json!("docs"));
        props.insert("complexity".into(), serde_json::json!(7));
        let safe = map_safe_props(&props);
        assert_eq!(safe.len(), 1);
        assert!(safe.contains_key("complexity"));
    }
}
