//! # codegraph-parsers-php
//!
//! PHP extraction for Kite's code graph: namespaces, imports, classes,
//! interfaces, traits, methods, calls, inheritance, attributes and routes.
//!
//! Behaviour reference: CodeGraph's PHP parser (`codegraph-php`), rewritten for
//! Kite's parser contract.

use std::path::Path;

use codegraph_parser::{
    BaseKind, BaseRef, Call, Entity, EntityKind, Import, ParseError, ParsedFile, Route, TypeRef,
};
use tree_sitter::{Node, Parser as TreeSitterParser};

/// PHP extractor.
pub struct PhpParser;

impl codegraph_parser::Parser for PhpParser {
    fn language(&self) -> &'static str {
        "php"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["php"]
    }

    fn parse(&self, _path: &Path, source: &str) -> Result<ParsedFile, ParseError> {
        let language: tree_sitter::Language = tree_sitter_php::LANGUAGE_PHP.into();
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
        Some(parent) if !parent.is_empty() => format!("{parent}\\{name}"),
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
        "namespace_definition" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = text(name_node, source).trim().to_string();
                out.entities.push(Entity {
                    kind: EntityKind::Module,
                    name: name.clone(),
                    qualified: name.clone(),
                    parent: None,
                    line_start: line(node),
                    line_end: end_line(node),
                    signature: None,
                    visibility: None,
                    attributes: Vec::new(),
                });
                let child_ctx = Ctx {
                    parent: Some(name),
                    function: None,
                };
                if let Some(body) = node.child_by_field_name("body") {
                    walk_children(body, source, &child_ctx, out);
                } else {
                    walk_children(node, source, &child_ctx, out);
                }
                return;
            }
            walk_children(node, source, ctx, out);
        }
        "namespace_use_declaration" => {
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
        "class_declaration" | "enum_declaration" => {
            walk_type(node, source, ctx, out, EntityKind::Class);
        }
        "interface_declaration" | "trait_declaration" => {
            walk_type(node, source, ctx, out, EntityKind::Interface);
        }
        "method_declaration" | "function_definition" => {
            walk_function(node, source, ctx, out);
        }
        "function_call_expression" | "member_call_expression" | "object_creation_expression" => {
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
    let attributes = attributes(node, source);
    out.entities.push(Entity {
        kind,
        name: name.clone(),
        qualified: qualified.clone(),
        parent: ctx.parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: None,
        visibility: visibility(node, source),
        attributes,
    });

    for child in all_children(node) {
        match child.kind() {
            "base_clause" => {
                for to in names(child, source) {
                    out.bases.push(BaseRef {
                        from: qualified.clone(),
                        to,
                        kind: BaseKind::Extends,
                        line: line(child),
                    });
                }
            }
            "class_interface_clause" => {
                for to in names(child, source) {
                    out.bases.push(BaseRef {
                        from: qualified.clone(),
                        to,
                        kind: BaseKind::Implements,
                        line: line(child),
                    });
                }
            }
            _ => {}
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
        name: name.clone(),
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
    } else {
        walk_children(node, source, &child_ctx, out);
    }
}

fn names(node: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    collect_names(node, source, &mut out);
    out
}

fn collect_names(node: Node<'_>, source: &str, out: &mut Vec<String>) {
    if matches!(node.kind(), "name" | "qualified_name") {
        let name = text(node, source).to_string();
        if !name.is_empty() {
            out.push(name);
        }
        return;
    }
    for child in all_children(node) {
        collect_names(child, source, out);
    }
}

fn signature(node: Node<'_>, source: &str) -> Option<String> {
    let params = node
        .child_by_field_name("parameters")
        .map(|n| text(n, source).trim().to_string());
    let ret = node
        .child_by_field_name("return_type")
        .map(|n| text(n, source).trim().to_string());
    match (params, ret) {
        (Some(params), Some(ret)) => Some(format!("{params}: {ret}")),
        (Some(params), None) => Some(params),
        (None, Some(ret)) => Some(format!(": {ret}")),
        (None, None) => None,
    }
}

fn visibility(node: Node<'_>, source: &str) -> Option<String> {
    for child in all_children(node) {
        if child.kind() == "visibility_modifier" {
            let value = text(child, source).trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn attributes(node: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for child in all_children(node) {
        if child.kind() == "attribute_list" {
            out.push(text(child, source).trim().to_string());
        }
    }
    out
}

fn collect_type_refs(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if let Some(ret) = node.child_by_field_name("return_type") {
        for name in names(ret, source) {
            if !is_builtin(&name) {
                out.type_refs.push(TypeRef {
                    from: Some(from.to_string()),
                    name,
                    line: line(ret),
                });
            }
        }
    }
    if let Some(params) = node.child_by_field_name("parameters") {
        for parameter in children(params) {
            if let Some(ty) = parameter.child_by_field_name("type") {
                for name in names(ty, source) {
                    if !is_builtin(&name) {
                        out.type_refs.push(TypeRef {
                            from: Some(from.to_string()),
                            name,
                            line: line(parameter),
                        });
                    }
                }
            }
        }
    }
}

fn is_builtin(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "int"
            | "float"
            | "string"
            | "bool"
            | "array"
            | "void"
            | "mixed"
            | "object"
            | "callable"
            | "iterable"
            | "null"
            | "never"
            | "self"
            | "static"
    )
}

fn callee(node: Node<'_>, source: &str) -> Option<String> {
    let target = match node.kind() {
        "function_call_expression" => node.child_by_field_name("function"),
        "member_call_expression" => node.child_by_field_name("name"),
        "object_creation_expression" => all_children(node)
            .into_iter()
            .find(|c| matches!(c.kind(), "name" | "qualified_name")),
        _ => None,
    }?;
    let raw = text(target, source).trim();
    let last = raw.rsplit(['\\', '.', ':']).next().unwrap_or(raw).trim();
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
    let name = name.rsplit(['\\', ':']).next()?.trim();
    let method = match name {
        "Route" => "ANY",
        "Get" | "GetMapping" => "GET",
        "Post" | "PostMapping" => "POST",
        "Put" | "PutMapping" => "PUT",
        "Patch" | "PatchMapping" => "PATCH",
        "Delete" | "DeleteMapping" => "DELETE",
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
        PhpParser
            .parse(Path::new("sample.php"), source)
            .expect("parse")
    }

    #[test]
    fn extracts_namespaces_classes_interfaces_calls_bases_and_attributes() {
        let parsed = parse(
            r#"
<?php
namespace App\Http;
use App\Models\User;

interface Repo { public function find(int $id): User; }

class Service extends BaseService implements Repo {
    #[Route("/users/{id}")]
    public function find(int $id): User {
        return repo()->find($id);
    }
}
"#,
        );

        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Module && e.name == "App\\Http"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Interface && e.name == "Repo"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Class && e.name == "Service"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Function && e.name == "find"));
        assert!(parsed
            .imports
            .iter()
            .any(|i| i.module == "App\\Models\\User"));
        assert!(parsed
            .bases
            .iter()
            .any(|b| b.kind == BaseKind::Extends && b.to == "BaseService"));
        assert!(parsed
            .bases
            .iter()
            .any(|b| b.kind == BaseKind::Implements && b.to == "Repo"));
        assert!(parsed.calls.iter().any(|c| c.callee == "repo"));
        assert!(parsed.calls.iter().any(|c| c.callee == "find"));
        assert!(parsed
            .routes
            .iter()
            .any(|r| r.method == "ANY" && r.path == "/users/{id}"));
        assert!(parsed.type_refs.iter().any(|t| t.name == "User"));
    }
}
