//! # codegraph-spike
//!
//! CG1 spike: walk a real directory, discover nested git repositories, parse
//! TypeScript/JavaScript and C# with tree-sitter, build the in-memory graph, and
//! print counts. It is read-only: it never writes to the scanned repository.
//!
//! Behaviour reference: CodeGraph's indexer and parser pipeline. This is a spike,
//! not the product indexer (CG6) and not full language coverage (CG3–CG5).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use codegraph_core::{stable_id, Edge, EdgeKind, Graph, Node, NodeKind};
use codegraph_parser::{EntityKind, ParsedFile};
use codegraph_registry::Registry;
use serde::Serialize;

/// Directories that are never source for the spike.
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

#[derive(Debug, Clone)]
struct FileEntry {
    path: PathBuf,
    repo: PathBuf,
}

#[derive(Debug, Default)]
struct Discovered {
    files: Vec<FileEntry>,
    repos: BTreeSet<String>,
    seen: usize,
    truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FileCount {
    path: String,
    repo: String,
    nodes: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    root: String,
    repos: Vec<String>,
    files_seen: usize,
    files_parsed: usize,
    parse_errors: usize,
    errors_by_language: BTreeMap<String, usize>,
    truncated: bool,
    nodes: usize,
    nodes_by_kind: BTreeMap<String, usize>,
    nodes_by_repo: BTreeMap<String, usize>,
    files_by_language: BTreeMap<String, usize>,
    edges: usize,
    edges_by_kind: BTreeMap<String, usize>,
    external_calls: usize,
    routes: usize,
    type_refs: usize,
    unresolved_calls: usize,
    unresolved_bases: usize,
    duration_ms: u128,
    top_files: Vec<FileCount>,
}

#[derive(Debug, Clone)]
struct PendingCall {
    repo: String,
    caller: Option<String>,
    callee: String,
    file_id: String,
    line: usize,
}

#[derive(Debug, Clone)]
struct PendingBase {
    repo: String,
    from: String,
    to: String,
    kind: codegraph_parser::BaseKind,
    line: usize,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root_arg = args
        .get(1)
        .filter(|a| !a.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| ".".into());
    let json = args.iter().any(|a| a == "--json");
    if args.iter().any(|a| a == "--diagnostics") {
        for row in Registry::matrix() {
            println!(
                "{:<16} {:<10} {}",
                row.tier,
                row.language,
                row.extensions.join(",")
            );
        }
        return;
    }
    let max_files = flag(&args, "--max-files").unwrap_or(20_000);
    let top = flag(&args, "--top").unwrap_or(10);
    let excludes = multi_flag(&args, "--exclude");

    let root = PathBuf::from(&root_arg)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(&root_arg));
    let started = Instant::now();

    let registry = Registry::all();
    let mut discovered = Discovered::default();
    discover(
        &root,
        &root,
        &root,
        max_files,
        &excludes,
        &registry,
        &mut discovered,
    );
    if root.join(".git").is_dir() {
        discovered.repos.insert(".".to_string());
    }
    let mut graph = Graph::default();
    let mut qualified: HashMap<(String, String), Vec<String>> = HashMap::new();
    let mut functions: HashMap<(String, String), Vec<String>> = HashMap::new();
    let mut types: HashMap<(String, String), Vec<String>> = HashMap::new();
    let mut global_functions: HashMap<String, Vec<String>> = HashMap::new();
    let mut global_types: HashMap<String, Vec<String>> = HashMap::new();
    let mut pending_calls: Vec<PendingCall> = Vec::new();
    let mut pending_bases: Vec<PendingBase> = Vec::new();
    let mut node_counts: HashMap<(String, String), usize> = HashMap::new();
    let mut parsed = 0usize;
    let mut parse_errors = 0usize;
    let mut errors_by_language: BTreeMap<String, usize> = BTreeMap::new();
    let mut routes = 0usize;
    let mut type_refs = 0usize;
    let mut files_by_language: BTreeMap<String, usize> = BTreeMap::new();

    for entry in &discovered.files {
        let rel_repo = relative(&entry.repo, &entry.path);
        let repo = if entry.repo == root {
            ".".to_string()
        } else {
            relative(&root, &entry.repo)
        };
        let Some(parser) = registry.parser_for(&entry.path) else {
            continue;
        };
        let Ok(source) = fs::read_to_string(&entry.path) else {
            continue;
        };
        let parsed_file = match parser.parse(&entry.path, &source) {
            Ok(parsed_file) => parsed_file,
            Err(_) => {
                parse_errors += 1;
                *errors_by_language
                    .entry(parser.language().to_string())
                    .or_insert(0) += 1;
                continue;
            }
        };
        parsed += 1;
        routes += parsed_file.routes.len();
        type_refs += parsed_file.type_refs.len();
        *files_by_language
            .entry(parser.language().to_string())
            .or_insert(0) += 1;

        let file_id = stable_id(&repo, &rel_repo, NodeKind::File, &rel_repo);
        add(
            &mut graph,
            &mut qualified,
            &mut functions,
            &mut types,
            &mut global_functions,
            &mut global_types,
            Node {
                id: file_id.clone(),
                kind: NodeKind::File,
                name: rel_repo.clone(),
                repo: repo.clone(),
                path: rel_repo.clone(),
                line_start: 1,
                line_end: source.lines().count().max(1),
                col_start: 0,
                col_end: 0,
                language: Some(parser.language().to_string()),
                visibility: None,
                signature: None,
                doc: None,
                parent: None,
                props: Default::default(),
            },
        );
        add_count(&mut node_counts, &repo, &rel_repo);

        add_entities(
            &mut graph,
            &mut qualified,
            &mut functions,
            &mut types,
            &mut global_functions,
            &mut global_types,
            &mut node_counts,
            &repo,
            &rel_repo,
            &file_id,
            parser.language(),
            &parsed_file,
        );
        collect_edges(
            &repo,
            &file_id,
            &parsed_file,
            &mut graph,
            &mut pending_calls,
            &mut pending_bases,
        );
    }

    let mut external_calls = 0usize;
    let mut unresolved_calls = 0usize;
    for call in pending_calls {
        let known =
            global_functions.contains_key(&call.callee) || global_types.contains_key(&call.callee);
        if !known {
            external_calls += 1;
            continue;
        }
        let Some(target) = resolve(&call.repo, &call.callee, &functions, &global_functions) else {
            unresolved_calls += 1;
            continue;
        };
        let Some(from) = call
            .caller
            .as_ref()
            .and_then(|caller| unique(&call.repo, caller, &qualified))
            .or_else(|| Some(call.file_id.clone()))
        else {
            unresolved_calls += 1;
            continue;
        };
        graph.add_edge(Edge {
            from,
            to: target,
            kind: EdgeKind::Calls,
            line: call.line,
            props: Default::default(),
        });
    }

    let mut unresolved_bases = 0usize;
    for base in pending_bases {
        let Some(from) = unique(&base.repo, &base.from, &qualified) else {
            unresolved_bases += 1;
            continue;
        };
        let Some(to) = resolve(&base.repo, &base.to, &types, &global_types) else {
            unresolved_bases += 1;
            continue;
        };
        let kind = match base.kind {
            codegraph_parser::BaseKind::Extends => EdgeKind::Extends,
            codegraph_parser::BaseKind::Implements => EdgeKind::Implements,
        };
        graph.add_edge(Edge {
            from,
            to,
            kind,
            line: base.line,
            props: Default::default(),
        });
    }

    let stats = graph.stats();
    let mut nodes_by_repo: BTreeMap<String, usize> = BTreeMap::new();
    for ((repo, _), count) in &node_counts {
        *nodes_by_repo.entry(repo.clone()).or_insert(0) += *count;
    }
    let mut top_files: Vec<FileCount> = node_counts
        .into_iter()
        .map(|((repo, path), nodes)| FileCount { repo, path, nodes })
        .collect();
    top_files.sort_by(|a, b| b.nodes.cmp(&a.nodes).then_with(|| a.path.cmp(&b.path)));
    top_files.truncate(top);

    let report = Report {
        root: root.display().to_string(),
        repos: discovered.repos.into_iter().collect(),
        files_seen: discovered.seen,
        files_parsed: parsed,
        parse_errors,
        errors_by_language,
        truncated: discovered.truncated,
        nodes: stats.nodes,
        nodes_by_kind: stats.nodes_by_kind,
        nodes_by_repo,
        files_by_language,
        edges: stats.edges,
        edges_by_kind: stats.edges_by_kind,
        external_calls,
        routes,
        type_refs,
        unresolved_calls,
        unresolved_bases,
        duration_ms: started.elapsed().as_millis(),
        top_files,
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        print_report(&report);
    }
}

fn flag(args: &[String], name: &str) -> Option<usize> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
}

fn multi_flag(args: &[String], name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == name {
            if let Some(value) = args.get(i + 1).filter(|v| !v.starts_with("--")) {
                out.push(value.clone());
                i += 1;
            }
        }
        i += 1;
    }
    out
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn discover(
    root: &Path,
    dir: &Path,
    repo: &Path,
    max_files: usize,
    extra_skips: &[String],
    registry: &Registry,
    out: &mut Discovered,
) {
    if dir != root && dir.join(".git").is_dir() {
        out.repos.insert(relative(root, dir));
    }
    let current_repo = if dir.join(".git").is_dir() { dir } else { repo };

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.truncated {
            return;
        }
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.')
                || SKIP_DIRS.contains(&name.as_str())
                || extra_skips.iter().any(|e| e == &name)
            {
                continue;
            }
            discover(
                root,
                &path,
                current_repo,
                max_files,
                extra_skips,
                registry,
                out,
            );
        } else if file_type.is_file() {
            if registry.parser_for(&path).is_none() {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if SKIP_FILES.contains(&name) || name.ends_with(".min.js") || name.ends_with(".min.mjs")
            {
                continue;
            }
            out.seen += 1;
            if out.files.len() >= max_files {
                out.truncated = true;
                return;
            }
            out.files.push(FileEntry {
                path,
                repo: current_repo.to_path_buf(),
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn add_entities(
    graph: &mut Graph,
    qualified: &mut HashMap<(String, String), Vec<String>>,
    functions: &mut HashMap<(String, String), Vec<String>>,
    types: &mut HashMap<(String, String), Vec<String>>,
    global_functions: &mut HashMap<String, Vec<String>>,
    global_types: &mut HashMap<String, Vec<String>>,
    node_counts: &mut HashMap<(String, String), usize>,
    repo: &str,
    rel_path: &str,
    file_id: &str,
    language: &str,
    parsed: &ParsedFile,
) {
    for entity in &parsed.entities {
        let kind = node_kind(entity.kind);
        let id = stable_id(repo, rel_path, kind, &entity.qualified);
        add(
            graph,
            qualified,
            functions,
            types,
            global_functions,
            global_types,
            Node {
                id: id.clone(),
                kind,
                name: entity.name.clone(),
                repo: repo.to_string(),
                path: rel_path.to_string(),
                line_start: entity.line_start,
                line_end: entity.line_end,
                col_start: 0,
                col_end: 0,
                language: Some(language.to_string()),
                visibility: entity.visibility.clone(),
                signature: entity.signature.clone(),
                doc: None,
                parent: entity.parent.clone(),
                props: Default::default(),
            },
        );
        add_count(node_counts, repo, rel_path);
        graph.add_edge(Edge {
            from: file_id.to_string(),
            to: id.clone(),
            kind: EdgeKind::Contains,
            line: entity.line_start,
            props: Default::default(),
        });
        if let Some(parent) = &entity.parent {
            if let Some(parent_id) = unique(repo, parent, qualified) {
                graph.add_edge(Edge {
                    from: parent_id,
                    to: id,
                    kind: EdgeKind::Contains,
                    line: entity.line_start,
                    props: Default::default(),
                });
            }
        }
    }
}

fn collect_edges(
    repo: &str,
    file_id: &str,
    parsed: &ParsedFile,
    graph: &mut Graph,
    pending_calls: &mut Vec<PendingCall>,
    pending_bases: &mut Vec<PendingBase>,
) {
    for import in &parsed.imports {
        let id = format!("module:{}", import.module);
        if graph.node(&id).is_none() {
            graph.add_node(Node {
                id: id.clone(),
                kind: NodeKind::Module,
                name: import.module.clone(),
                repo: "external".to_string(),
                path: String::new(),
                line_start: 1,
                line_end: 1,
                col_start: 0,
                col_end: 0,
                language: None,
                visibility: None,
                signature: None,
                doc: None,
                parent: None,
                props: Default::default(),
            });
        }
        graph.add_edge(Edge {
            from: file_id.to_string(),
            to: id,
            kind: EdgeKind::Imports,
            line: import.line,
            props: Default::default(),
        });
    }
    for call in &parsed.calls {
        pending_calls.push(PendingCall {
            repo: repo.to_string(),
            caller: call.caller.clone(),
            callee: call.callee.clone(),
            file_id: file_id.to_string(),
            line: call.line,
        });
    }
    for base in &parsed.bases {
        pending_bases.push(PendingBase {
            repo: repo.to_string(),
            from: base.from.clone(),
            to: base.to.clone(),
            kind: base.kind,
            line: base.line,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn add(
    graph: &mut Graph,
    qualified: &mut HashMap<(String, String), Vec<String>>,
    functions: &mut HashMap<(String, String), Vec<String>>,
    types: &mut HashMap<(String, String), Vec<String>>,
    global_functions: &mut HashMap<String, Vec<String>>,
    global_types: &mut HashMap<String, Vec<String>>,
    node: Node,
) -> String {
    let id = node.id.clone();
    let repo = node.repo.clone();
    let name = node.name.clone();
    let kind = node.kind;
    qualified
        .entry((repo.clone(), node.name.clone()))
        .or_default()
        .push(id.clone());
    match kind {
        NodeKind::Function => {
            functions
                .entry((repo.clone(), name.clone()))
                .or_default()
                .push(id.clone());
            global_functions.entry(name).or_default().push(id.clone());
        }
        NodeKind::Class | NodeKind::Interface => {
            types
                .entry((repo.clone(), name.clone()))
                .or_default()
                .push(id.clone());
            global_types.entry(name).or_default().push(id.clone());
        }
        _ => {}
    }
    graph.add_node(node);
    id
}

fn add_count(counts: &mut HashMap<(String, String), usize>, repo: &str, path: &str) {
    *counts
        .entry((repo.to_string(), path.to_string()))
        .or_insert(0) += 1;
}

fn unique(repo: &str, name: &str, map: &HashMap<(String, String), Vec<String>>) -> Option<String> {
    let ids = map.get(&(repo.to_string(), name.to_string()))?;
    (ids.len() == 1).then(|| ids[0].clone())
}

fn resolve(
    repo: &str,
    name: &str,
    local: &HashMap<(String, String), Vec<String>>,
    global: &HashMap<String, Vec<String>>,
) -> Option<String> {
    if let Some(id) = unique(repo, name, local) {
        return Some(id);
    }
    let ids = global.get(name)?;
    (ids.len() == 1).then(|| ids[0].clone())
}

fn node_kind(kind: EntityKind) -> NodeKind {
    match kind {
        EntityKind::Function => NodeKind::Function,
        EntityKind::Class => NodeKind::Class,
        EntityKind::Interface => NodeKind::Interface,
        EntityKind::Module => NodeKind::Module,
        EntityKind::Variable => NodeKind::Variable,
        EntityKind::Type => NodeKind::Type,
    }
}

fn print_report(report: &Report) {
    println!("CodeGraph CG1 spike");
    println!("root: {}", report.root);
    println!(
        "repos: {} [{}]",
        report.repos.len(),
        report.repos.join(", ")
    );
    println!("files seen: {}", report.files_seen);
    println!("files parsed: {}", report.files_parsed);
    println!("parse errors: {}", report.parse_errors);
    for (language, count) in &report.errors_by_language {
        println!("  {language}: {count}");
    }
    if report.truncated {
        println!("truncated: yes");
    }
    println!("files by language:");
    for (language, count) in &report.files_by_language {
        println!("  {language}: {count}");
    }
    println!("nodes: {}", report.nodes);
    for (kind, count) in &report.nodes_by_kind {
        println!("  {kind}: {count}");
    }
    println!("nodes by repo:");
    for (repo, count) in &report.nodes_by_repo {
        println!("  {repo}: {count}");
    }
    println!("edges: {}", report.edges);
    for (kind, count) in &report.edges_by_kind {
        println!("  {kind}: {count}");
    }
    println!("routes: {}", report.routes);
    println!("type refs: {}", report.type_refs);
    println!("external calls: {}", report.external_calls);
    println!("unresolved calls: {}", report.unresolved_calls);
    println!("unresolved bases: {}", report.unresolved_bases);
    println!("duration: {} ms", report.duration_ms);
    if !report.top_files.is_empty() {
        println!("top files:");
        for file in &report.top_files {
            println!("  {:>4}  {}  {}", file.nodes, file.repo, file.path);
        }
    }
}
