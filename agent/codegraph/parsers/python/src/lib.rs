//! # codegraph-parsers-python
//!
//! Python extraction for Kite's code graph: functions, classes, methods,
//! imports, calls, base classes, decorators, routes and type references.
//!
//! Behaviour reference: CodeGraph's Python parser (`codegraph-python`),
//! rewritten for Kite's parser contract.

use std::path::Path;

use codegraph_parser::{
    BaseKind, BaseRef, Call, Entity, EntityKind, Import, ParseError, ParsedFile, Route, TypeRef,
};
use tree_sitter::{Node, Parser as TreeSitterParser};

/// Python extractor.
pub struct PythonParser;

impl codegraph_parser::Parser for PythonParser {
    fn language(&self) -> &'static str {
        "python"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["py"]
    }

    fn parse(&self, _path: &Path, source: &str) -> Result<ParsedFile, ParseError> {
        let language: tree_sitter::Language = tree_sitter_python::LANGUAGE.into();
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

fn visibility(name: &str) -> Option<String> {
    Some(
        if name.starts_with('_') {
            "private"
        } else {
            "public"
        }
        .to_string(),
    )
}

fn walk_children(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk(child, source, ctx, out);
    }
}

fn walk(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    match node.kind() {
        "decorated_definition" => {
            let decorators: Vec<String> = named_children(node)
                .into_iter()
                .filter(|c| c.kind() == "decorator")
                .map(|c| text(c, source).trim().to_string())
                .collect();
            let definition = named_children(node)
                .into_iter()
                .find(|c| matches!(c.kind(), "function_definition" | "class_definition"));
            if let Some(definition) = definition {
                walk_definition(definition, source, ctx, out, &decorators);
            }
        }
        "function_definition" | "class_definition" => {
            walk_definition(node, source, ctx, out, &[]);
        }
        "import_statement" | "import_from_statement" => {
            let module = import_text(node, source);
            if !module.is_empty() {
                out.imports.push(Import {
                    module,
                    line: line(node),
                });
            }
        }
        "call" => {
            if let Some(function) = node.child_by_field_name("function") {
                if let Some(callee) = normalize_callee(text(function, source)) {
                    out.calls.push(Call {
                        caller: ctx.function.clone(),
                        callee,
                        line: line(node),
                    });
                }
            }
            walk_children(node, source, ctx, out);
        }
        _ => walk_children(node, source, ctx, out),
    }
}

fn walk_definition(
    node: Node<'_>,
    source: &str,
    ctx: &Ctx,
    out: &mut ParsedFile,
    decorators: &[String],
) {
    let Some(name_node) = node.child_by_field_name("name") else {
        walk_children(node, source, ctx, out);
        return;
    };
    let name = text(name_node, source).to_string();
    let qualified = qualify(&ctx.parent, &name);
    let kind = if node.kind() == "class_definition" {
        EntityKind::Class
    } else {
        EntityKind::Function
    };
    out.entities.push(Entity {
        kind,
        name: name.clone(),
        qualified: qualified.clone(),
        parent: ctx.parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: signature(node, source),
        visibility: visibility(&name),
        attributes: decorators.to_vec(),
    });

    if kind == EntityKind::Class {
        if let Some(bases) = node.child_by_field_name("superclasses") {
            for base in named_children(bases) {
                let to = text(base, source).trim().to_string();
                if !to.is_empty() {
                    out.bases.push(BaseRef {
                        from: qualified.clone(),
                        to,
                        kind: BaseKind::Extends,
                        line: line(base),
                    });
                }
            }
        }
    }

    for decorator in decorators {
        if let Some(route) = parse_route(decorator, &qualified, line(node)) {
            out.routes.push(route);
        }
    }

    collect_type_refs(node, source, &qualified, out);

    let child_ctx = if kind == EntityKind::Class {
        Ctx {
            parent: Some(qualified),
            function: None,
        }
    } else {
        Ctx {
            parent: Some(qualified.clone()),
            function: Some(qualified),
        }
    };
    if let Some(body) = node.child_by_field_name("body") {
        walk_children(body, source, &child_ctx, out);
    } else {
        walk_children(node, source, &child_ctx, out);
    }
}

fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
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

fn import_text(node: Node<'_>, source: &str) -> String {
    let raw = text(node, source).trim();
    let raw = raw
        .strip_prefix("from ")
        .or_else(|| raw.strip_prefix("import "))
        .unwrap_or(raw);
    raw.split_whitespace()
        .next()
        .unwrap_or(raw)
        .trim_end_matches(',')
        .to_string()
}

fn collect_type_refs(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if let Some(parameters) = node.child_by_field_name("parameters") {
        for parameter in named_children(parameters) {
            if let Some(type_node) = parameter.child_by_field_name("type") {
                collect_type_names(type_node, source, from, out);
            }
        }
    }
    if let Some(return_type) = node.child_by_field_name("return_type") {
        collect_type_names(return_type, source, from, out);
    }
}

fn collect_type_names(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if node.kind() == "identifier" {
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
    for child in named_children(node) {
        collect_type_names(child, source, from, out);
    }
}

fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "str"
            | "int"
            | "float"
            | "bool"
            | "bytes"
            | "None"
            | "Any"
            | "object"
            | "list"
            | "dict"
            | "set"
            | "tuple"
            | "type"
    )
}

fn normalize_callee(raw: &str) -> Option<String> {
    let text = raw.trim();
    let last = text.rsplit('.').next().unwrap_or(text).trim();
    let last = last.split('(').next().unwrap_or(last).trim();
    if last.is_empty() || !last.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some(last.to_string())
}

fn parse_route(decorator: &str, handler: &str, line: usize) -> Option<Route> {
    let text = decorator.trim().trim_start_matches('@');
    let (call, args) = text.split_once('(')?;
    let method = call.rsplit('.').next()?.trim().to_ascii_lowercase();
    let method = match method.as_str() {
        "get" => "GET",
        "post" => "POST",
        "put" => "PUT",
        "patch" => "PATCH",
        "delete" => "DELETE",
        "route" => "ANY",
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
        PythonParser
            .parse(Path::new("sample.py"), source)
            .expect("parse")
    }

    #[test]
    fn extracts_classes_functions_calls_imports_bases_routes_and_types() {
        let parsed = parse(
            r#"
from fastapi import FastAPI
from .models import User

class Service(BaseService):
    def save(self, user: User) -> bool:
        db.write(user)
        return True

@app.get("/users/{user_id}")
def get_user(user_id: int) -> User:
    return Service().save(user_id)
"#,
        );

        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Class && e.name == "Service"));
        for name in ["save", "get_user"] {
            assert!(parsed
                .entities
                .iter()
                .any(|e| e.kind == EntityKind::Function && e.name == name));
        }
        assert!(parsed.imports.iter().any(|i| i.module == "fastapi"));
        assert!(parsed.bases.iter().any(|b| b.to == "BaseService"));
        assert!(parsed.calls.iter().any(|c| c.callee == "write"));
        assert!(parsed.calls.iter().any(|c| c.callee == "save"));
        assert!(parsed
            .routes
            .iter()
            .any(|r| r.method == "GET" && r.path == "/users/{user_id}"));
        assert!(parsed.type_refs.iter().any(|t| t.name == "User"));
    }
}
