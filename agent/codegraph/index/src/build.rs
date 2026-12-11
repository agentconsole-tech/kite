//! Convert one parsed file into graph nodes and edges.
//!
//! Stable IDs are `repo:path:kind:qualified-name`. Calls and base types resolve
//! against the repository's name index; unresolved names are left for CG7.

use std::collections::HashMap;

use serde_json::json;

use codegraph_core::{stable_id, Edge, EdgeKind, Node, NodeId, NodeKind, PropertyMap};
use codegraph_parser::{BaseKind, EntityKind, ParsedFile};

/// Functions and types by simple name, for call/base resolution.
#[derive(Debug, Default)]
pub struct NameIndex {
    functions: HashMap<String, Vec<NodeId>>,
    types: HashMap<String, Vec<NodeId>>,
}

impl NameIndex {
    /// Build from existing graph nodes.
    pub fn from_nodes(nodes: &[Node]) -> Self {
        let mut index = Self::default();
        for node in nodes {
            index.add(node);
        }
        index
    }

    /// Add a node to the index.
    pub fn add(&mut self, node: &Node) {
        match node.kind {
            NodeKind::Function => self
                .functions
                .entry(node.name.clone())
                .or_default()
                .push(node.id.clone()),
            NodeKind::Class | NodeKind::Interface => self
                .types
                .entry(node.name.clone())
                .or_default()
                .push(node.id.clone()),
            _ => {}
        }
    }

    /// Resolve a function name only when it is unique.
    pub fn function(&self, name: &str) -> Option<&NodeId> {
        self.unique(self.functions.get(name)?)
    }

    /// Resolve a type name only when it is unique.
    pub fn type_name(&self, name: &str) -> Option<&NodeId> {
        self.unique(self.types.get(name)?)
    }

    fn unique<'a>(&self, ids: &'a [NodeId]) -> Option<&'a NodeId> {
        (ids.len() == 1).then(|| &ids[0])
    }
}

/// Build the nodes and edges one file contributes.
#[allow(clippy::too_many_arguments)]
pub fn file_graph(
    repo: &str,
    path: &str,
    language: &str,
    line_count: usize,
    parsed: &ParsedFile,
    names: &mut NameIndex,
) -> (Vec<Node>, Vec<Edge>) {
    let file_id = stable_id(repo, path, NodeKind::File, path);
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut qualified: HashMap<String, NodeId> = HashMap::new();
    let routes: HashMap<String, (String, String)> = parsed
        .routes
        .iter()
        .map(|route| {
            (
                route.handler.clone(),
                (route.method.clone(), route.path.clone()),
            )
        })
        .collect();

    nodes.push(Node {
        id: file_id.clone(),
        kind: NodeKind::File,
        name: path.to_string(),
        repo: repo.to_string(),
        path: path.to_string(),
        line_start: 1,
        line_end: line_count.max(1),
        col_start: 0,
        col_end: 0,
        language: Some(language.to_string()),
        visibility: None,
        signature: None,
        doc: None,
        parent: None,
        props: PropertyMap::new(),
    });

    for entity in &parsed.entities {
        let kind = node_kind(entity.kind);
        let id = stable_id(repo, path, kind, &entity.qualified);
        let mut props = PropertyMap::new();
        if !entity.attributes.is_empty() {
            props.insert("attributes".into(), json!(entity.attributes));
        }
        if let Some((method, route_path)) = routes.get(&entity.qualified) {
            props.insert("route".into(), json!(route_path));
            props.insert("http_method".into(), json!(method));
        }
        let name_lower = entity.name.to_ascii_lowercase();
        let is_test = name_lower.starts_with("test")
            || name_lower.ends_with("_test")
            || path.contains("/tests/")
            || path.contains("/test/")
            || path.contains(".test.")
            || path.contains(".spec.");
        if is_test {
            props.insert("is_test".into(), json!(true));
        }
        let node = Node {
            id: id.clone(),
            kind,
            name: entity.name.clone(),
            repo: repo.to_string(),
            path: path.to_string(),
            line_start: entity.line_start,
            line_end: entity.line_end,
            col_start: 0,
            col_end: 0,
            language: Some(language.to_string()),
            visibility: entity.visibility.clone(),
            signature: entity.signature.clone(),
            doc: None,
            parent: entity.parent.clone(),
            props,
        };
        names.add(&node);
        qualified.insert(entity.qualified.clone(), id.clone());
        nodes.push(node);
        edges.push(edge(&file_id, &id, EdgeKind::Contains, entity.line_start));
        if let Some(parent) = entity.parent.as_ref().and_then(|p| qualified.get(p)) {
            edges.push(edge(parent, &id, EdgeKind::Contains, entity.line_start));
        }
    }

    for import in &parsed.imports {
        let module_id = format!("module:{}", import.module);
        if !nodes.iter().any(|n| n.id == module_id) {
            nodes.push(Node {
                id: module_id.clone(),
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
                props: PropertyMap::new(),
            });
        }
        edges.push(edge(&file_id, &module_id, EdgeKind::Imports, import.line));
    }

    for call in &parsed.calls {
        let Some(target) = names.function(&call.callee) else {
            continue;
        };
        let from = call
            .caller
            .as_ref()
            .and_then(|caller| qualified.get(caller))
            .unwrap_or(&file_id);
        edges.push(edge(from, target, EdgeKind::Calls, call.line));
    }

    for base in &parsed.bases {
        let Some(target) = names.type_name(&base.to) else {
            continue;
        };
        let Some(from) = qualified.get(&base.from) else {
            continue;
        };
        let kind = match base.kind {
            BaseKind::Extends => EdgeKind::Extends,
            BaseKind::Implements => EdgeKind::Implements,
        };
        edges.push(edge(from, target, kind, base.line));
    }

    for reference in &parsed.type_refs {
        let Some(target) = names.type_name(&reference.name) else {
            continue;
        };
        let from = reference
            .from
            .as_ref()
            .and_then(|name| qualified.get(name))
            .unwrap_or(&file_id);
        edges.push(edge(from, target, EdgeKind::References, reference.line));
    }

    (nodes, edges)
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

fn edge(from: &str, to: &str, kind: EdgeKind, line: usize) -> Edge {
    Edge {
        from: from.to_string(),
        to: to.to_string(),
        kind,
        line,
        props: PropertyMap::new(),
    }
}
