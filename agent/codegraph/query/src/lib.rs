//! # codegraph-query
//!
//! Structural queries over Kite's code graph: symbol search, callers/callees,
//! dependency and call graphs, impact, cycles, hot paths, entry points, module
//! summaries, related tests, PR context and graph traversal.
//!
//! The engine reads SQLite through `codegraph-store` and builds an in-memory
//! `Graph` for the algorithms. File imports are resolved on the fly (relative
//! module names to file nodes) so dependency and cycle queries work even though
//! import edges are stored against external module nodes.
//!
//! Semantic search lives in `codegraph-embed`; the packaging decision for ONNX is
//! still open (`plan/codegraph/02-architecture.md` §13).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use codegraph_core::{Edge, EdgeKind, Graph, Node, NodeKind, NodeQuery};
use codegraph_store::{FtsHit, SqliteStore};
use serde::Serialize;

/// Query failure.
#[derive(Debug, thiserror::Error)]
pub enum QueryError {
    /// Store failure.
    #[error("store: {0}")]
    Store(#[from] codegraph_store::StoreError),
    /// Invalid query.
    #[error("{0}")]
    Invalid(String),
}

/// Result type.
pub type Result<T> = std::result::Result<T, QueryError>;

/// Symbol search filters.
#[derive(Debug, Clone, Default)]
pub struct SearchOptions {
    /// Repository label.
    pub repo: Option<String>,
    /// Node kind.
    pub kind: Option<NodeKind>,
    /// Path prefix.
    pub path_prefix: Option<String>,
    /// Maximum rows.
    pub limit: Option<usize>,
}

/// One symbol search hit.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolHit {
    /// The node.
    pub node: Node,
    /// BM25 score (lower is better in FTS5).
    pub score: f32,
}

/// A node reached during traversal.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Neighbor {
    /// The node.
    pub node: Node,
    /// Hops from the start.
    pub depth: usize,
}

/// Symbol details with immediate relationships.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolInfo {
    /// The node.
    pub node: Node,
    /// Direct callers.
    pub callers: Vec<Node>,
    /// Direct callees.
    pub callees: Vec<Node>,
    /// Tests that appear related.
    pub tests: Vec<Node>,
}

/// Blast radius.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Impact {
    /// Direct dependents.
    pub direct: Vec<Node>,
    /// Transitive dependents.
    pub indirect: Vec<Node>,
    /// `low`, `medium` or `high`.
    pub risk: String,
}

/// One circular dependency cycle.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CircularDep {
    /// Files in the cycle (sorted).
    pub files: Vec<String>,
}

/// One entry point.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryPoint {
    /// The node.
    pub node: Node,
    /// `main`, `httpHandler`, `test` or `publicApi`.
    pub kind: String,
    /// HTTP route, when known.
    pub route: Option<String>,
    /// HTTP method, when known.
    pub method: Option<String>,
}

/// Directory summary.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleSummary {
    /// Directory prefix.
    pub directory: String,
    /// Files.
    pub files: usize,
    /// Functions.
    pub functions: usize,
    /// Classes.
    pub classes: usize,
    /// Interfaces.
    pub interfaces: usize,
    /// Import edges.
    pub imports: usize,
    /// Lines of code across nodes.
    pub lines: usize,
    /// Files by language.
    pub languages: BTreeMap<String, usize>,
    /// Largest functions by line span.
    pub top_complex: Vec<Node>,
    /// External modules imported from this directory.
    pub external_deps: Vec<String>,
}

/// One repository status.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrContext {
    /// Base branch or commit.
    pub base: String,
    /// Changed files.
    pub changed_files: Vec<String>,
    /// Changed functions.
    pub changed_functions: Vec<Node>,
    /// Direct callers of changed functions.
    pub callers: Vec<Node>,
    /// Related tests.
    pub tests: Vec<Node>,
    /// Changed functions with no related test.
    pub test_gaps: Vec<Node>,
    /// `low`, `medium` or `high`.
    pub risk: String,
}

/// The query engine.
pub struct QueryEngine {
    store: Arc<SqliteStore>,
}

impl QueryEngine {
    /// Build an engine over a store.
    pub fn new(store: Arc<SqliteStore>) -> Self {
        Self { store }
    }

    /// Access the store.
    pub fn store(&self) -> &SqliteStore {
        &self.store
    }

    /// BM25 symbol search, with a name-substring fallback.
    pub fn symbol_search(
        &self,
        org_id: &str,
        query: &str,
        opts: &SearchOptions,
    ) -> Result<Vec<SymbolHit>> {
        let limit = opts.limit.unwrap_or(20);
        let mut hits = Vec::new();
        for FtsHit { id, score } in self.store.search_fts(org_id, query, limit)? {
            if let Some(node) = self.store.node(org_id, &id)? {
                if matches(&node, opts) {
                    hits.push(SymbolHit { node, score });
                }
            }
        }
        if hits.is_empty() {
            let needle = query.to_ascii_lowercase();
            for node in self.store.find_nodes(
                org_id,
                &NodeQuery {
                    repo: opts.repo.clone(),
                    kind: opts.kind,
                    path: opts.path_prefix.clone(),
                    limit: None,
                    ..Default::default()
                },
            )? {
                if node.name.to_ascii_lowercase().contains(&needle) && matches(&node, opts) {
                    hits.push(SymbolHit { node, score: 0.0 });
                }
            }
        }
        hits.truncate(limit);
        Ok(hits)
    }

    /// Symbol details and immediate relationships.
    pub fn symbol_info(&self, org_id: &str, id: &str) -> Result<Option<SymbolInfo>> {
        let Some(node) = self.store.node(org_id, id)? else {
            return Ok(None);
        };
        let graph = self.graph(org_id, &node.repo)?;
        let callers = self.direct(
            &graph,
            id,
            &[EdgeKind::Calls, EdgeKind::Invokes, EdgeKind::Instantiates],
            true,
        );
        let callees = self.direct(
            &graph,
            id,
            &[EdgeKind::Calls, EdgeKind::Invokes, EdgeKind::Instantiates],
            false,
        );
        let tests = self.related_tests(org_id, id)?;
        Ok(Some(SymbolInfo {
            node,
            callers,
            callees,
            tests,
        }))
    }

    /// Direct or transitive callers.
    pub fn callers(&self, org_id: &str, id: &str, depth: usize) -> Result<Vec<Neighbor>> {
        let node = self.require(org_id, id)?;
        let graph = self.graph(org_id, &node.repo)?;
        Ok(self.traverse_graph(
            &graph,
            id,
            &[EdgeKind::Calls, EdgeKind::Invokes, EdgeKind::Instantiates],
            true,
            depth,
        ))
    }

    /// Direct or transitive callees.
    pub fn callees(&self, org_id: &str, id: &str, depth: usize) -> Result<Vec<Neighbor>> {
        let node = self.require(org_id, id)?;
        let graph = self.graph(org_id, &node.repo)?;
        Ok(self.traverse_graph(
            &graph,
            id,
            &[EdgeKind::Calls, EdgeKind::Invokes, EdgeKind::Instantiates],
            false,
            depth,
        ))
    }

    /// Custom traversal by edge kind.
    pub fn traverse(
        &self,
        org_id: &str,
        id: &str,
        kinds: &[EdgeKind],
        depth: usize,
        reverse: bool,
    ) -> Result<Vec<Neighbor>> {
        let node = self.require(org_id, id)?;
        let graph = self.graph(org_id, &node.repo)?;
        Ok(self.traverse_graph(&graph, id, kinds, reverse, depth))
    }

    /// Blast radius for a change to this symbol.
    pub fn impact(&self, org_id: &str, id: &str) -> Result<Impact> {
        let node = self.require(org_id, id)?;
        let graph = self.graph(org_id, &node.repo)?;
        let direct_nodes = self.direct(
            &graph,
            id,
            &[
                EdgeKind::Calls,
                EdgeKind::References,
                EdgeKind::Extends,
                EdgeKind::Implements,
            ],
            true,
        );
        let all = self.traverse_graph(
            &graph,
            id,
            &[
                EdgeKind::Calls,
                EdgeKind::References,
                EdgeKind::Extends,
                EdgeKind::Implements,
            ],
            true,
            3,
        );
        let direct_ids: HashSet<&str> = direct_nodes.iter().map(|n| n.id.as_str()).collect();
        let indirect = all
            .into_iter()
            .filter(|n| n.depth > 1 && !direct_ids.contains(n.node.id.as_str()))
            .map(|n| n.node)
            .collect::<Vec<_>>();
        let risk = if indirect.len() > 10 {
            "high"
        } else if !indirect.is_empty() || !direct_nodes.is_empty() {
            "medium"
        } else {
            "low"
        };
        Ok(Impact {
            direct: direct_nodes,
            indirect,
            risk: risk.to_string(),
        })
    }

    /// File-level dependency edges (relative imports resolved).
    pub fn dependency_graph(&self, org_id: &str, repo: &str) -> Result<Vec<(String, String)>> {
        let (file_nodes, edges) = self.repo_snapshot(org_id, repo)?;
        Ok(resolve_file_imports(&file_nodes, &edges))
    }

    /// Circular file dependencies.
    pub fn circular_deps(&self, org_id: &str, repo: &str) -> Result<Vec<CircularDep>> {
        let (file_nodes, edges) = self.repo_snapshot(org_id, repo)?;
        let paths: HashMap<String, String> = file_nodes
            .iter()
            .map(|n| (n.id.clone(), n.path.clone()))
            .collect();
        let pairs = resolve_file_imports(&file_nodes, &edges);
        let mut graph = Graph::default();
        for node in &file_nodes {
            graph.add_node(node.clone());
        }
        let by_path: HashMap<&str, &str> = file_nodes
            .iter()
            .map(|n| (n.path.as_str(), n.id.as_str()))
            .collect();
        for (from, to) in pairs {
            if let (Some(from_id), Some(to_id)) =
                (by_path.get(from.as_str()), by_path.get(to.as_str()))
            {
                graph.add_edge(Edge {
                    from: (*from_id).to_string(),
                    to: (*to_id).to_string(),
                    kind: EdgeKind::Imports,
                    line: 1,
                    props: Default::default(),
                });
            }
        }
        let mut out = Vec::new();
        for component in graph.strongly_connected_components() {
            if component.len() > 1 {
                let mut files: Vec<String> = component
                    .iter()
                    .filter_map(|id| paths.get(id).cloned())
                    .collect();
                files.sort();
                out.push(CircularDep { files });
            }
        }
        Ok(out)
    }

    /// Functions with the most callers.
    pub fn hot_paths(&self, org_id: &str, repo: &str, limit: usize) -> Result<Vec<Neighbor>> {
        let (_, edges) = self.repo_snapshot(org_id, repo)?;
        let mut counts: HashMap<String, usize> = HashMap::new();
        for edge in &edges {
            if edge.kind == EdgeKind::Calls {
                *counts.entry(edge.to.clone()).or_insert(0) += 1;
            }
        }
        let mut nodes = Vec::new();
        for (id, count) in counts {
            if let Some(node) = self.store.node(org_id, &id)? {
                if node.kind == NodeKind::Function {
                    nodes.push((node, count));
                }
            }
        }
        nodes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
        Ok(nodes
            .into_iter()
            .take(limit)
            .map(|(node, count)| Neighbor { node, depth: count })
            .collect())
    }

    /// Entry points: mains, HTTP handlers, tests and public APIs.
    pub fn entry_points(
        &self,
        org_id: &str,
        repo: &str,
        include_tests: bool,
    ) -> Result<Vec<EntryPoint>> {
        let nodes = self.store.find_nodes(
            org_id,
            &NodeQuery {
                repo: Some(repo.to_string()),
                ..Default::default()
            },
        )?;
        let mut out = Vec::new();
        for node in nodes {
            if node.kind != NodeKind::Function {
                continue;
            }
            let lower = node.name.to_ascii_lowercase();
            let is_test = node
                .props
                .get("is_test")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                || lower.starts_with("test")
                || lower.ends_with("_test");
            if is_test {
                if include_tests {
                    out.push(EntryPoint {
                        node,
                        kind: "test".into(),
                        route: None,
                        method: None,
                    });
                }
                continue;
            }
            if lower == "main" || lower == "__main__" {
                out.push(EntryPoint {
                    node,
                    kind: "main".into(),
                    route: None,
                    method: None,
                });
                continue;
            }
            if let Some(route) = node
                .props
                .get("route")
                .and_then(|v| v.as_str())
                .map(str::to_string)
            {
                let method = node
                    .props
                    .get("http_method")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                out.push(EntryPoint {
                    node,
                    kind: "httpHandler".into(),
                    route: Some(route),
                    method,
                });
                continue;
            }
            if node
                .visibility
                .as_deref()
                .is_some_and(|v| v.contains("public") || v.contains("pub"))
            {
                out.push(EntryPoint {
                    node,
                    kind: "publicApi".into(),
                    route: None,
                    method: None,
                });
            }
        }
        Ok(out)
    }

    /// Summarize a directory or repository.
    pub fn module_summary(
        &self,
        org_id: &str,
        repo: &str,
        directory: &str,
    ) -> Result<ModuleSummary> {
        let prefix = directory.trim_end_matches('/');
        let all = self.store.find_nodes(
            org_id,
            &NodeQuery {
                repo: Some(repo.to_string()),
                ..Default::default()
            },
        )?;
        let mut summary = ModuleSummary {
            directory: if prefix.is_empty() {
                ".".into()
            } else {
                prefix.into()
            },
            ..Default::default()
        };
        let mut selected = Vec::new();
        for node in all {
            if !prefix.is_empty()
                && node.path != prefix
                && !node.path.starts_with(&format!("{prefix}/"))
            {
                continue;
            }
            selected.push(node.clone());
            match node.kind {
                NodeKind::File => {
                    summary.files += 1;
                    if let Some(language) = node.language {
                        *summary.languages.entry(language).or_insert(0) += 1;
                    }
                }
                NodeKind::Function => summary.functions += 1,
                NodeKind::Class => summary.classes += 1,
                NodeKind::Interface => summary.interfaces += 1,
                _ => {}
            }
            summary.lines += node.line_end.saturating_sub(node.line_start) + 1;
        }
        let ids: HashSet<&str> = selected.iter().map(|n| n.id.as_str()).collect();
        let mut functions: Vec<Node> = selected
            .iter()
            .filter(|n| n.kind == NodeKind::Function)
            .cloned()
            .collect();
        functions.sort_by(|a, b| (b.line_end - b.line_start).cmp(&(a.line_end - a.line_start)));
        summary.top_complex = functions.into_iter().take(10).collect();
        let mut deps = HashSet::new();
        for edge in self.store.edges(org_id)? {
            if ids.contains(edge.from.as_str()) && edge.kind == EdgeKind::Imports {
                if let Some(module) = self.store.node(org_id, &edge.to)? {
                    if module.repo == "external" {
                        deps.insert(module.name);
                    }
                }
                summary.imports += 1;
            }
        }
        summary.external_deps = deps.into_iter().collect();
        Ok(summary)
    }

    /// Tests related to a symbol by call path, same file or name.
    pub fn related_tests(&self, org_id: &str, id: &str) -> Result<Vec<Node>> {
        let node = self.require(org_id, id)?;
        let graph = self.graph(org_id, &node.repo)?;
        let mut out = HashMap::new();
        for neighbor in self.traverse_graph(
            &graph,
            id,
            &[EdgeKind::Calls, EdgeKind::References],
            true,
            2,
        ) {
            if is_test(&neighbor.node) {
                out.insert(neighbor.node.id.clone(), neighbor.node);
            }
        }
        for candidate in self.store.find_nodes(
            org_id,
            &NodeQuery {
                repo: Some(node.repo.clone()),
                ..Default::default()
            },
        )? {
            if is_test(&candidate)
                && (candidate.path == node.path
                    || candidate
                        .name
                        .to_ascii_lowercase()
                        .contains(&node.name.to_ascii_lowercase()))
            {
                out.insert(candidate.id.clone(), candidate);
            }
        }
        Ok(out.into_values().collect())
    }

    /// Files importing a module name.
    pub fn by_imports(&self, org_id: &str, repo: &str, module_name: &str) -> Result<Vec<Node>> {
        let needle = module_name.to_ascii_lowercase();
        let (file_nodes, edges) = self.repo_snapshot(org_id, repo)?;
        let mut out = Vec::new();
        for edge in edges {
            if edge.kind != EdgeKind::Imports {
                continue;
            }
            if let Some(module) = self.store.node(org_id, &edge.to)? {
                if module.name.to_ascii_lowercase().contains(&needle) {
                    if let Some(node) = file_nodes.iter().find(|n| n.id == edge.from) {
                        out.push(node.clone());
                    }
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out.dedup_by(|a, b| a.id == b.id);
        Ok(out)
    }

    /// Functions matching a signature shape.
    pub fn by_signature(
        &self,
        org_id: &str,
        repo: &str,
        name_pattern: &str,
        min_params: usize,
        max_params: usize,
        return_type: Option<&str>,
    ) -> Result<Vec<Node>> {
        let pattern = name_pattern.replace('*', "").to_ascii_lowercase();
        let nodes = self.store.find_nodes(
            org_id,
            &NodeQuery {
                repo: Some(repo.to_string()),
                kind: Some(NodeKind::Function),
                ..Default::default()
            },
        )?;
        let mut out = Vec::new();
        for node in nodes {
            if !pattern.is_empty() && !node.name.to_ascii_lowercase().contains(&pattern) {
                continue;
            }
            let signature = node.signature.clone().unwrap_or_default();
            let params = param_count(&signature);
            if params < min_params || params > max_params {
                continue;
            }
            if let Some(expected) = return_type {
                if !signature
                    .to_ascii_lowercase()
                    .contains(&expected.to_ascii_lowercase())
                {
                    continue;
                }
            }
            out.push(node);
        }
        Ok(out)
    }

    /// Classes implementing or extending a type.
    pub fn implementors(&self, org_id: &str, id: &str) -> Result<Vec<Node>> {
        let node = self.require(org_id, id)?;
        let graph = self.graph(org_id, &node.repo)?;
        Ok(self.direct(&graph, id, &[EdgeKind::Implements, EdgeKind::Extends], true))
    }

    /// Substring search over name, signature and doc.
    pub fn pattern_search(&self, org_id: &str, repo: &str, pattern: &str) -> Result<Vec<Node>> {
        let needle = pattern.to_ascii_lowercase();
        let nodes = self.store.find_nodes(
            org_id,
            &NodeQuery {
                repo: Some(repo.to_string()),
                ..Default::default()
            },
        )?;
        Ok(nodes
            .into_iter()
            .filter(|n| {
                n.name.to_ascii_lowercase().contains(&needle)
                    || n.signature
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&needle))
                    || n.doc
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&needle))
            })
            .collect())
    }

    /// PR context for a base branch or commit.
    pub fn pr_context(&self, org_id: &str, repo: &str, base: &str) -> Result<PrContext> {
        let root = self
            .store
            .repo_root(org_id, repo)?
            .ok_or_else(|| QueryError::Invalid("Repository is not indexed".into()))?;
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["diff", "--name-only", &format!("{base}...HEAD")])
            .output()
            .map_err(|e| QueryError::Invalid(format!("git: {e}")))?;
        if !output.status.success() {
            return Err(QueryError::Invalid(format!("git diff failed for {base}")));
        }
        let changed_files: Vec<String> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
        let nodes = self.store.find_nodes(
            org_id,
            &NodeQuery {
                repo: Some(repo.to_string()),
                ..Default::default()
            },
        )?;
        let changed_set: HashSet<&str> = changed_files.iter().map(String::as_str).collect();
        let mut changed_functions = Vec::new();
        let mut callers = Vec::new();
        let mut tests = Vec::new();
        let mut test_gaps = Vec::new();
        for node in nodes {
            if node.kind != NodeKind::Function || !changed_set.contains(node.path.as_str()) {
                continue;
            }
            changed_functions.push(node.clone());
            let related = self.related_tests(org_id, &node.id)?;
            if related.is_empty() {
                test_gaps.push(node.clone());
            } else {
                tests.extend(related);
            }
            let impact = self.impact(org_id, &node.id)?;
            callers.extend(impact.direct);
        }
        let risk = if changed_functions.len() > 10
            || (!changed_functions.is_empty() && test_gaps.len() == changed_functions.len())
        {
            "high"
        } else if !changed_functions.is_empty() {
            "medium"
        } else {
            "low"
        };
        Ok(PrContext {
            base: base.to_string(),
            changed_files,
            changed_functions,
            callers,
            tests,
            test_gaps,
            risk: risk.to_string(),
        })
    }

    /// Dead relative imports: imported files with no call/reference from the importer.
    pub fn dead_imports(&self, org_id: &str, repo: &str) -> Result<Vec<String>> {
        let (file_nodes, edges) = self.repo_snapshot(org_id, repo)?;
        let pairs = resolve_file_imports(&file_nodes, &edges);
        let mut used: HashSet<(String, String)> = HashSet::new();
        for edge in &edges {
            if matches!(
                edge.kind,
                EdgeKind::Calls | EdgeKind::References | EdgeKind::Extends | EdgeKind::Implements
            ) {
                if let (Some(from), Some(to)) = (
                    file_nodes.iter().find(|n| n.id == edge.from),
                    file_nodes.iter().find(|n| n.id == edge.to),
                ) {
                    used.insert((from.path.clone(), to.path.clone()));
                }
            }
        }
        Ok(pairs
            .into_iter()
            .filter(|(from, to)| !used.contains(&(from.clone(), to.clone())))
            .map(|(_, to)| to)
            .collect())
    }

    fn require(&self, org_id: &str, id: &str) -> Result<Node> {
        self.store
            .node(org_id, id)?
            .ok_or_else(|| QueryError::Invalid(format!("No symbol `{id}`")))
    }

    fn repo_snapshot(&self, org_id: &str, repo: &str) -> Result<(Vec<Node>, Vec<Edge>)> {
        let nodes = self.store.find_nodes(
            org_id,
            &NodeQuery {
                repo: Some(repo.to_string()),
                ..Default::default()
            },
        )?;
        let ids: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        let edges = self
            .store
            .edges(org_id)?
            .into_iter()
            .filter(|e| ids.contains(e.from.as_str()))
            .collect();
        Ok((nodes, edges))
    }

    fn graph(&self, org_id: &str, repo: &str) -> Result<Graph> {
        let (nodes, edges) = self.repo_snapshot(org_id, repo)?;
        let mut graph = Graph::default();
        let mut ids: HashSet<String> = nodes.iter().map(|n| n.id.clone()).collect();
        for node in &nodes {
            graph.add_node(node.clone());
        }
        for edge in edges {
            if !ids.contains(&edge.to) {
                if edge.to.starts_with("module:") {
                    if let Some(module) = self.store.node(org_id, &edge.to)? {
                        ids.insert(module.id.clone());
                        graph.add_node(module);
                    }
                }
            }
            if ids.contains(&edge.from) && ids.contains(&edge.to) {
                graph.add_edge(edge);
            }
        }
        Ok(graph)
    }

    fn direct(&self, graph: &Graph, id: &str, kinds: &[EdgeKind], reverse: bool) -> Vec<Node> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for edge in graph.edges() {
            if !kinds.contains(&edge.kind) {
                continue;
            }
            let (source, target) = if reverse {
                (&edge.to, &edge.from)
            } else {
                (&edge.from, &edge.to)
            };
            if source == id && seen.insert(target.clone()) {
                if let Some(node) = graph.node(target) {
                    out.push(node.clone());
                }
            }
        }
        out
    }

    fn traverse_graph(
        &self,
        graph: &Graph,
        start: &str,
        kinds: &[EdgeKind],
        reverse: bool,
        max_depth: usize,
    ) -> Vec<Neighbor> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut queue = VecDeque::new();
        seen.insert(start.to_string());
        queue.push_back((start.to_string(), 0));
        while let Some((id, depth)) = queue.pop_front() {
            if depth > 0 {
                if let Some(node) = graph.node(&id) {
                    out.push(Neighbor {
                        node: node.clone(),
                        depth,
                    });
                }
            }
            if depth >= max_depth {
                continue;
            }
            for edge in graph.edges() {
                if !kinds.contains(&edge.kind) {
                    continue;
                }
                let next = if reverse {
                    if edge.to == id {
                        Some(&edge.from)
                    } else {
                        None
                    }
                } else if edge.from == id {
                    Some(&edge.to)
                } else {
                    None
                };
                if let Some(next) = next {
                    if seen.insert(next.clone()) {
                        queue.push_back((next.clone(), depth + 1));
                    }
                }
            }
        }
        out
    }
}

fn matches(node: &Node, opts: &SearchOptions) -> bool {
    opts.kind.is_none_or(|kind| node.kind == kind)
        && opts.repo.as_ref().is_none_or(|repo| &node.repo == repo)
        && opts
            .path_prefix
            .as_ref()
            .is_none_or(|prefix| node.path.starts_with(prefix))
}

fn is_test(node: &Node) -> bool {
    node.props
        .get("is_test")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || node.name.to_ascii_lowercase().starts_with("test")
        || node.path.contains("/tests/")
        || node.path.contains(".test.")
        || node.path.contains(".spec.")
}

fn param_count(signature: &str) -> usize {
    let Some(open) = signature.find('(') else {
        return 0;
    };
    let Some(close) = signature[open..].find(')').map(|i| open + i) else {
        return 0;
    };
    let inner = signature[open + 1..close].trim();
    if inner.is_empty() {
        0
    } else {
        inner.split(',').count()
    }
}

fn resolve_file_imports(file_nodes: &[Node], edges: &[Edge]) -> Vec<(String, String)> {
    let paths: HashSet<&str> = file_nodes.iter().map(|n| n.path.as_str()).collect();
    let by_id: HashMap<&str, &str> = file_nodes
        .iter()
        .map(|n| (n.id.as_str(), n.path.as_str()))
        .collect();
    let mut out = Vec::new();
    for edge in edges {
        if edge.kind != EdgeKind::Imports {
            continue;
        }
        let Some(from) = by_id.get(edge.from.as_str()) else {
            continue;
        };
        let Some(module) = edge.to.strip_prefix("module:") else {
            continue;
        };
        if let Some(target) = resolve_module(from, module, &paths) {
            out.push((from.to_string(), target));
        }
    }
    out.sort();
    out.dedup();
    out
}

fn resolve_module(from: &str, module: &str, paths: &HashSet<&str>) -> Option<String> {
    if !module.starts_with('.') && !module.starts_with('/') && !module.starts_with('@') {
        return None;
    }
    let mut base = if module.starts_with('/') {
        module.trim_start_matches('/').to_string()
    } else {
        let dir = Path::new(from).parent().unwrap_or(Path::new(""));
        let joined = dir.join(module);
        normalize(&joined.to_string_lossy())
    };
    if let Some(stripped) = base.strip_prefix("@/") {
        base = stripped.to_string();
    }
    let candidates = [
        base.clone(),
        format!("{base}.ts"),
        format!("{base}.tsx"),
        format!("{base}.js"),
        format!("{base}.jsx"),
        format!("{base}.py"),
        format!("{base}.cs"),
        format!("{base}.kt"),
        format!("{base}.java"),
        format!("{base}.php"),
        format!("{base}.rs"),
        format!("{base}.go"),
        format!("{base}/index.ts"),
        format!("{base}/index.tsx"),
        format!("{base}/index.js"),
        format!("{base}/__init__.py"),
    ];
    candidates
        .into_iter()
        .find(|candidate| paths.contains(candidate.as_str()))
}

fn normalize(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_resolution_handles_relative_and_index_files() {
        let paths: HashSet<&str> = ["src/a.ts", "src/b.ts", "src/dir/index.ts"]
            .into_iter()
            .collect();
        assert_eq!(
            resolve_module("src/a.ts", "./b", &paths).as_deref(),
            Some("src/b.ts")
        );
        assert_eq!(
            resolve_module("src/a.ts", "./dir", &paths).as_deref(),
            Some("src/dir/index.ts")
        );
        assert_eq!(resolve_module("src/a.ts", "react", &paths), None);
    }

    #[test]
    fn parameter_count_reads_signatures() {
        assert_eq!(param_count("(a: string, b: number) -> bool"), 2);
        assert_eq!(param_count("()"), 0);
        assert_eq!(param_count("(id: int)"), 1);
    }
}
