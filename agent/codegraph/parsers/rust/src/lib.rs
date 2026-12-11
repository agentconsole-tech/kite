//! # codegraph-parsers-rust
//!
//! Rust extraction for Kite's code graph: modules, use declarations, functions,
//! structs, enums, traits, impls, calls, implementations, attributes and types.
//!
//! Behaviour reference: CodeGraph's Rust parser (`codegraph-rust`), rewritten
//! for Kite's parser contract.

use std::path::Path;

use codegraph_parser::{
    BaseKind, BaseRef, Call, Entity, EntityKind, Import, ParseError, ParsedFile, Route, TypeRef,
};
use tree_sitter::{Node, Parser as TreeSitterParser};

/// Rust extractor.
pub struct RustParser;

impl codegraph_parser::Parser for RustParser {
    fn language(&self) -> &'static str {
        "rust"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["rs"]
    }

    fn parse(&self, _path: &Path, source: &str) -> Result<ParsedFile, ParseError> {
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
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
        Some(parent) if !parent.is_empty() => format!("{parent}::{name}"),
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
        "mod_item" => {
            let Some(name_node) = node.child_by_field_name("name") else {
                walk_children(node, source, ctx, out);
                return;
            };
            let name = text(name_node, source).to_string();
            let qualified = qualify(&ctx.parent, &name);
            out.entities.push(Entity {
                kind: EntityKind::Module,
                name,
                qualified: qualified.clone(),
                parent: ctx.parent.clone(),
                line_start: line(node),
                line_end: end_line(node),
                signature: None,
                visibility: visibility(node, source),
                attributes: attributes(node, source),
            });
            let child_ctx = Ctx {
                parent: Some(qualified),
                function: None,
            };
            if let Some(body) = node.child_by_field_name("body") {
                walk_children(body, source, &child_ctx, out);
            }
        }
        "use_declaration" => {
            let module = text(node, source)
                .trim()
                .trim_start_matches("use")
                .trim()
                .trim_end_matches(';')
                .trim()
                .to_string();
            if !module.is_empty() {
                out.imports.push(Import {
                    module,
                    line: line(node),
                });
            }
        }
        "struct_item" | "enum_item" | "union_item" => {
            walk_type(node, source, ctx, out, EntityKind::Class);
        }
        "trait_item" => {
            walk_type(node, source, ctx, out, EntityKind::Interface);
        }
        "impl_item" => {
            walk_impl(node, source, ctx, out);
        }
        "function_item" | "function_signature_item" => {
            walk_function(node, source, ctx, out);
        }
        "call_expression" | "macro_invocation" => {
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

fn walk_type(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile, kind: EntityKind) {
    let Some(name_node) = node.child_by_field_name("name") else {
        walk_children(node, source, ctx, out);
        return;
    };
    let name = text(name_node, source).to_string();
    let qualified = qualify(&ctx.parent, &name);
    out.entities.push(Entity {
        kind,
        name,
        qualified: qualified.clone(),
        parent: ctx.parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: None,
        visibility: visibility(node, source),
        attributes: attributes(node, source),
    });
    let child_ctx = Ctx {
        parent: Some(qualified),
        function: None,
    };
    if let Some(body) = node.child_by_field_name("body") {
        walk_children(body, source, &child_ctx, out);
    } else {
        walk_children(node, source, &child_ctx, out);
    }
}

fn walk_impl(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    let Some(ty) = node.child_by_field_name("type") else {
        walk_children(node, source, ctx, out);
        return;
    };
    let name = type_name(ty, source);
    let qualified = qualify(&ctx.parent, &name);
    if let Some(tr) = node.child_by_field_name("trait") {
        let to = type_name(tr, source);
        if !to.is_empty() {
            out.bases.push(BaseRef {
                from: qualified.clone(),
                to,
                kind: BaseKind::Implements,
                line: line(tr),
            });
        }
    }
    let child_ctx = Ctx {
        parent: Some(qualified),
        function: None,
    };
    if let Some(body) = node.child_by_field_name("body") {
        walk_children(body, source, &child_ctx, out);
    } else {
        walk_children(node, source, &child_ctx, out);
    }
}

fn walk_function(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    let Some(name_node) = node.child_by_field_name("name") else {
        walk_children(node, source, ctx, out);
        return;
    };
    let name = text(name_node, source).to_string();
    let qualified = qualify(&ctx.parent, &name);
    let attributes = attributes(node, source);
    out.entities.push(Entity {
        kind: EntityKind::Function,
        name,
        qualified: qualified.clone(),
        parent: ctx.parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: signature(node, source),
        visibility: visibility(node, source),
        attributes: attributes.clone(),
    });

    for attribute in &attributes {
        if let Some(route) = parse_route(attribute, &qualified, line(node)) {
            out.routes.push(route);
        }
    }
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
    if node.kind() == "type_identifier" {
        return text(node, source).to_string();
    }
    for child in all_children(node) {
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
    let ret = node
        .child_by_field_name("return_type")
        .map(|n| text(n, source).trim().to_string());
    match (params, ret) {
        (Some(params), Some(ret)) => Some(format!("{params} -> {ret}")),
        (Some(params), None) => Some(params),
        (None, Some(ret)) => Some(format!("-> {ret}")),
        (None, None) => None,
    }
}

fn visibility(node: Node<'_>, source: &str) -> Option<String> {
    for child in all_children(node) {
        if child.kind() == "visibility_modifier" {
            return Some(text(child, source).trim().to_string());
        }
    }
    None
}

fn attributes(node: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = node.prev_sibling();
    while let Some(previous) = current {
        if previous.kind() == "attribute_item" {
            out.push(text(previous, source).trim().to_string());
            current = previous.prev_sibling();
        } else {
            break;
        }
    }
    out.reverse();
    for child in all_children(node) {
        if child.kind() == "attribute_item" {
            out.push(text(child, source).trim().to_string());
        }
    }
    out
}

fn collect_type_refs(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if let Some(params) = node.child_by_field_name("parameters") {
        for parameter in children(params) {
            if let Some(ty) = parameter.child_by_field_name("type") {
                collect_types(ty, source, from, out);
            }
        }
    }
    if let Some(ret) = node.child_by_field_name("return_type") {
        collect_types(ret, source, from, out);
    }
}

fn collect_types(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if node.kind() == "type_identifier" {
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
    for child in all_children(node) {
        collect_types(child, source, from, out);
    }
}

fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "i8" | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
            | "bool"
            | "char"
            | "str"
            | "String"
            | "Vec"
            | "Option"
            | "Result"
            | "Box"
            | "Self"
    )
}

fn callee(node: Node<'_>, source: &str) -> Option<String> {
    let target = match node.kind() {
        "call_expression" => node.child_by_field_name("function"),
        "macro_invocation" => node.child_by_field_name("macro"),
        _ => None,
    }?;
    let raw = text(target, source).trim();
    let last = raw.rsplit("::").next().unwrap_or(raw).trim();
    let last = last.rsplit('.').next().unwrap_or(last).trim();
    if last.is_empty() || !last.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some(last.to_string())
}

fn parse_route(attribute: &str, handler: &str, line: usize) -> Option<Route> {
    let text = attribute
        .trim()
        .trim_start_matches("#[")
        .trim_end_matches(']');
    let (name, args) = text.split_once('(')?;
    let method = match name.trim() {
        "get" => "GET",
        "post" => "POST",
        "put" => "PUT",
        "patch" => "PATCH",
        "delete" => "DELETE",
        _ => return None,
    };
    let path = args.split(',').next()?.trim();
    let path = path.trim_matches(|c| matches!(c, '"' | '\'' | ')' | '(' | ' '));
    if !path.starts_with('/') {
        return None;
    }
    Some(Route {
        method: method.to_string(),
        path: path.to_string(),
        handler: handler.to_string(),
        line,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_parser::Parser;

    fn parse(source: &str) -> ParsedFile {
        RustParser
            .parse(Path::new("sample.rs"), source)
            .expect("parse")
    }

    #[test]
    fn extracts_modules_use_functions_structs_traits_impls_and_calls() {
        let parsed = parse(
            r#"
mod shop {
    use crate::db::Repo;
    pub struct Order { id: i64 }
    pub trait Store { fn save(&self, order: Order) -> bool; }
    impl Store for Repo {
        #[get("/orders")]
        fn save(&self, order: Order) -> bool { self.write(order); true }
    }
    fn helper() { Repo::save(); }
}
"#,
        );

        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Module && e.name == "shop"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Class && e.name == "Order"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Interface && e.name == "Store"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Function && e.name == "save"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Function && e.name == "helper"));
        assert!(parsed.imports.iter().any(|i| i.module.contains("Repo")));
        assert!(parsed
            .bases
            .iter()
            .any(|b| b.kind == BaseKind::Implements && b.to == "Store"));
        assert!(parsed.calls.iter().any(|c| c.callee == "write"));
        assert!(parsed.calls.iter().any(|c| c.callee == "save"));
        assert!(parsed
            .routes
            .iter()
            .any(|r| r.method == "GET" && r.path == "/orders"));
        assert!(parsed.type_refs.iter().any(|t| t.name == "Order"));
    }
}
