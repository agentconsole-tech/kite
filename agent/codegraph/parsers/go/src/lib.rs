//! # codegraph-parsers-go
//!
//! Go extraction for Kite's code graph: packages, imports, functions, methods,
//! structs, interfaces, calls, embedding and type references.
//!
//! Behaviour reference: CodeGraph's Go parser (`codegraph-go`), rewritten for
//! Kite's parser contract.

use std::path::Path;

use codegraph_parser::{
    BaseKind, BaseRef, Call, Entity, EntityKind, Import, ParseError, ParsedFile, TypeRef,
};
use tree_sitter::{Node, Parser as TreeSitterParser};

/// Go extractor.
pub struct GoParser;

impl codegraph_parser::Parser for GoParser {
    fn language(&self) -> &'static str {
        "go"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["go"]
    }

    fn parse(&self, _path: &Path, source: &str) -> Result<ParsedFile, ParseError> {
        let language: tree_sitter::Language = tree_sitter_go::LANGUAGE.into();
        let mut parser = TreeSitterParser::new();
        parser
            .set_language(&language)
            .map_err(|e| ParseError::new(format!("set_language: {e}")))?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| ParseError::new("tree-sitter returned no tree"))?;

        let mut out = ParsedFile::default();
        walk(tree.root_node(), source, &Ctx::default(), &mut out);
        Ok(out)
    }
}

#[derive(Debug, Clone, Default)]
struct Ctx {
    parent: Option<String>,
    function: Option<String>,
}

fn text<'a>(node: Node<'a>, source: &'a str) -> &'a str {
    node.utf8_text(source.as_bytes()).unwrap_or("")
}

fn line(node: Node<'_>) -> usize {
    node.start_position().row + 1
}

fn end_line(node: Node<'_>) -> usize {
    node.end_position().row + 1
}

fn qualify(parent: &Option<String>, name: &str) -> String {
    match parent {
        Some(parent) if !parent.is_empty() => format!("{parent}.{name}"),
        _ => name.to_string(),
    }
}

fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn all_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).collect()
}

fn walk_children(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    for child in children(node) {
        walk(child, source, ctx, out);
    }
}

fn walk(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    match node.kind() {
        "package_clause" => {
            let name = text(node, source)
                .trim()
                .trim_start_matches("package")
                .trim()
                .to_string();
            if !name.is_empty() {
                out.entities.push(Entity {
                    kind: EntityKind::Module,
                    name: name.clone(),
                    qualified: name,
                    parent: None,
                    line_start: line(node),
                    line_end: end_line(node),
                    signature: None,
                    visibility: None,
                    attributes: Vec::new(),
                });
            }
        }
        "import_declaration" => {
            for spec in descendants(node, "import_spec") {
                if let Some(path) = spec.child_by_field_name("path") {
                    let module = text(path, source).trim_matches(['"', '`']).to_string();
                    if !module.is_empty() {
                        out.imports.push(Import {
                            module,
                            line: line(spec),
                        });
                    }
                }
            }
        }
        "type_declaration" => {
            for spec in children(node) {
                if spec.kind() == "type_spec" {
                    walk_type_spec(spec, source, ctx, out);
                }
            }
        }
        "function_declaration" | "method_declaration" => {
            walk_function(node, source, ctx, out);
        }
        "call_expression" => {
            if let Some(callee) = callee(node, source) {
                out.calls.push(Call {
                    caller: ctx.function.clone(),
                    callee,
                    line: line(node),
                });
            }
            walk_children(node, source, ctx, out);
        }
        _ => walk_children(node, source, ctx, out),
    }
}

fn walk_type_spec(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    let name = text(name_node, source).to_string();
    let qualified = qualify(&ctx.parent, &name);
    let ty = node.child_by_field_name("type");
    let kind = match ty.map(|n| n.kind()) {
        Some("interface_type") => EntityKind::Interface,
        Some("struct_type") => EntityKind::Class,
        _ => EntityKind::Type,
    };
    out.entities.push(Entity {
        kind,
        name,
        qualified: qualified.clone(),
        parent: ctx.parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: ty.map(|n| text(n, source).trim().to_string()),
        visibility: visibility(&qualified),
        attributes: Vec::new(),
    });

    if let Some(ty) = ty {
        if ty.kind() == "interface_type" {
            for elem in descendants(ty, "type_elem") {
                for embedded in children(elem) {
                    let to = type_name(embedded, source);
                    if !to.is_empty() {
                        out.bases.push(BaseRef {
                            from: qualified.clone(),
                            to,
                            kind: BaseKind::Extends,
                            line: line(embedded),
                        });
                    }
                }
            }
        }
    }
}

fn walk_function(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    let Some(name_node) = node.child_by_field_name("name") else {
        walk_children(node, source, ctx, out);
        return;
    };
    let name = text(name_node, source).to_string();
    let receiver = node
        .child_by_field_name("receiver")
        .and_then(|r| descendants(r, "type_identifier").into_iter().next())
        .map(|n| text(n, source).to_string());
    let parent = receiver.or_else(|| ctx.parent.clone());
    let qualified = qualify(&parent, &name);
    out.entities.push(Entity {
        kind: EntityKind::Function,
        name,
        qualified: qualified.clone(),
        parent,
        line_start: line(node),
        line_end: end_line(node),
        signature: signature(node, source),
        visibility: visibility(&qualified),
        attributes: Vec::new(),
    });
    collect_type_refs(node, source, &qualified, out);

    let child_ctx = Ctx {
        parent: Some(qualified.clone()),
        function: Some(qualified),
    };
    if let Some(body) = node.child_by_field_name("body") {
        walk_children(body, source, &child_ctx, out);
    }
}

fn type_name(node: Node<'_>, source: &str) -> String {
    if matches!(node.kind(), "type_identifier" | "qualified_type") {
        return text(node, source).to_string();
    }
    for child in children(node) {
        let found = type_name(child, source);
        if !found.is_empty() {
            return found;
        }
    }
    String::new()
}

fn signature(node: Node<'_>, source: &str) -> Option<String> {
    let params = node
        .child_by_field_name("parameters")
        .map(|n| text(n, source).trim().to_string());
    let result = node
        .child_by_field_name("result")
        .map(|n| text(n, source).trim().to_string());
    match (params, result) {
        (Some(params), Some(result)) => Some(format!("{params} {result}")),
        (Some(params), None) => Some(params),
        (None, Some(result)) => Some(result),
        (None, None) => None,
    }
}

fn visibility(qualified: &str) -> Option<String> {
    let name = qualified.rsplit('.').next().unwrap_or(qualified);
    Some(
        if name.chars().next().is_some_and(|c| c.is_uppercase()) {
            "public"
        } else {
            "private"
        }
        .to_string(),
    )
}

fn collect_type_refs(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if let Some(params) = node.child_by_field_name("parameters") {
        for parameter in descendants(params, "parameter_declaration") {
            if let Some(ty) = parameter.child_by_field_name("type") {
                collect_types(ty, source, from, out);
            }
        }
    }
    if let Some(result) = node.child_by_field_name("result") {
        collect_types(result, source, from, out);
    }
}

fn collect_types(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if matches!(node.kind(), "type_identifier" | "qualified_type") {
        let name = text(node, source).to_string();
        if !is_builtin(&name) {
            out.type_refs.push(TypeRef {
                from: Some(from.to_string()),
                name,
                line: line(node),
            });
        }
        return;
    }
    for child in children(node) {
        collect_types(child, source, from, out);
    }
}

fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "int"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "float32"
            | "float64"
            | "string"
            | "bool"
            | "byte"
            | "rune"
            | "error"
            | "any"
    )
}

fn descendants<'a>(node: Node<'a>, kind: &str) -> Vec<Node<'a>> {
    let mut out = Vec::new();
    fn walk<'a>(node: Node<'a>, kind: &str, out: &mut Vec<Node<'a>>) {
        if node.kind() == kind {
            out.push(node);
            return;
        }
        for child in all_children(node) {
            walk(child, kind, out);
        }
    }
    walk(node, kind, &mut out);
    out
}

fn callee(node: Node<'_>, source: &str) -> Option<String> {
    let function = node.child_by_field_name("function")?;
    let name = match function.kind() {
        "identifier" => text(function, source).to_string(),
        "selector_expression" => function
            .child_by_field_name("field")
            .map(|n| text(n, source).to_string())
            .unwrap_or_default(),
        _ => text(function, source).to_string(),
    };
    let last = name.rsplit('.').next().unwrap_or(&name).trim();
    if last.is_empty() || !last.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some(last.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_parser::Parser;

    fn parse(source: &str) -> ParsedFile {
        GoParser
            .parse(Path::new("sample.go"), source)
            .expect("parse")
    }

    #[test]
    fn extracts_packages_types_methods_calls_and_types() {
        let parsed = parse(
            r#"
package shop

import "example.com/db"

type Store interface { Save(order Order) bool }

type Repo struct { db db.Client }

func (r Repo) Save(order Order) bool {
    r.db.Write(order)
    return true
}

func helper() { Repo.Save() }
"#,
        );

        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Module && e.name == "shop"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Interface && e.name == "Store"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Class && e.name == "Repo"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Function && e.name == "Save"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Function && e.name == "helper"));
        assert!(parsed.imports.iter().any(|i| i.module == "example.com/db"));
        assert!(parsed.calls.iter().any(|c| c.callee == "Write"));
        assert!(parsed.calls.iter().any(|c| c.callee == "Save"));
        assert!(parsed.type_refs.iter().any(|t| t.name == "Order"));
    }
}
