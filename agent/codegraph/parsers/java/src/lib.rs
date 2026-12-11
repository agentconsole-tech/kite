//! # codegraph-parsers-java
//!
//! Java extraction for Kite's code graph: packages, imports, classes,
//! interfaces, methods, calls, inheritance, annotations and routes.
//!
//! Behaviour reference: CodeGraph's Java parser (`codegraph-java`), rewritten for
//! Kite's parser contract.

use std::path::Path;

use codegraph_parser::{
    BaseKind, BaseRef, Call, Entity, EntityKind, Import, ParseError, ParsedFile, Route, TypeRef,
};
use tree_sitter::{Node, Parser as TreeSitterParser};

/// Java extractor.
pub struct JavaParser;

impl codegraph_parser::Parser for JavaParser {
    fn language(&self) -> &'static str {
        "java"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["java"]
    }

    fn parse(&self, _path: &Path, source: &str) -> Result<ParsedFile, ParseError> {
        let language: tree_sitter::Language = tree_sitter_java::LANGUAGE.into();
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
        "package_declaration" => {
            let name = find_text(node, source, &["scoped_identifier", "identifier"]);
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
            let module = find_text(node, source, &["scoped_identifier", "identifier"]);
            if !module.is_empty() {
                out.imports.push(Import {
                    module,
                    line: line(node),
                });
            }
        }
        "class_declaration" | "enum_declaration" | "record_declaration" => {
            walk_type(node, source, ctx, out, EntityKind::Class);
        }
        "interface_declaration" => {
            walk_type(node, source, ctx, out, EntityKind::Interface);
        }
        "method_declaration" | "constructor_declaration" => {
            walk_method(node, source, ctx, out);
        }
        "method_invocation" | "object_creation_expression" => {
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
    let annotations = annotations(node, source);
    out.entities.push(Entity {
        kind,
        name: name.clone(),
        qualified: qualified.clone(),
        parent: ctx.parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: None,
        visibility: visibility(node, source),
        attributes: annotations,
    });

    if let Some(superclass) = node.child_by_field_name("superclass") {
        let to = type_name(superclass, source);
        if !to.is_empty() {
            out.bases.push(BaseRef {
                from: qualified.clone(),
                to,
                kind: BaseKind::Extends,
                line: line(superclass),
            });
        }
    }
    if let Some(interfaces) = node.child_by_field_name("interfaces") {
        for to in type_names(interfaces, source) {
            out.bases.push(BaseRef {
                from: qualified.clone(),
                to,
                kind: BaseKind::Implements,
                line: line(interfaces),
            });
        }
    }
    for child in all_children(node) {
        if child.kind() == "extends_interfaces" {
            for to in type_names(child, source) {
                out.bases.push(BaseRef {
                    from: qualified.clone(),
                    to,
                    kind: BaseKind::Extends,
                    line: line(child),
                });
            }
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

fn walk_method(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    let Some(name_node) = node.child_by_field_name("name") else {
        walk_children(node, source, ctx, out);
        return;
    };
    let name = text(name_node, source).to_string();
    let qualified = qualify(&ctx.parent, &name);
    let annotations = annotations(node, source);
    out.entities.push(Entity {
        kind: EntityKind::Function,
        name: name.clone(),
        qualified: qualified.clone(),
        parent: ctx.parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: signature(node, source),
        visibility: visibility(node, source),
        attributes: annotations.clone(),
    });

    for annotation in &annotations {
        if let Some(route) = parse_route(annotation, &qualified, line(node)) {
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

fn find_text(node: Node<'_>, source: &str, kinds: &[&str]) -> String {
    for child in all_children(node) {
        if kinds.contains(&child.kind()) {
            return text(child, source).trim().to_string();
        }
    }
    String::new()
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

fn type_names(node: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    collect_type_names(node, source, &mut out);
    out
}

fn collect_type_names(node: Node<'_>, source: &str, out: &mut Vec<String>) {
    if node.kind() == "type_identifier" {
        let name = text(node, source).to_string();
        if !name.is_empty() {
            out.push(name);
        }
        return;
    }
    for child in all_children(node) {
        collect_type_names(child, source, out);
    }
}

fn signature(node: Node<'_>, source: &str) -> Option<String> {
    let ret = node
        .child_by_field_name("type")
        .map(|n| text(n, source).trim().to_string());
    let params = node
        .child_by_field_name("parameters")
        .map(|n| text(n, source).trim().to_string());
    match (ret, params) {
        (Some(ret), Some(params)) => Some(format!("{ret} {params}")),
        (None, Some(params)) => Some(params),
        (Some(ret), None) => Some(ret),
        (None, None) => None,
    }
}

fn visibility(node: Node<'_>, source: &str) -> Option<String> {
    let modifiers = all_children(node)
        .into_iter()
        .find(|c| c.kind() == "modifiers")
        .map(|c| text(c, source))
        .unwrap_or("");
    for value in ["private", "protected", "public"] {
        if modifiers.contains(value) {
            return Some(value.to_string());
        }
    }
    None
}

fn annotations(node: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for child in all_children(node) {
        if matches!(child.kind(), "annotation" | "marker_annotation") {
            out.push(text(child, source).trim().to_string());
        }
        if child.kind() == "modifiers" {
            for inner in all_children(child) {
                if matches!(inner.kind(), "annotation" | "marker_annotation") {
                    out.push(text(inner, source).trim().to_string());
                }
            }
        }
    }
    out
}

fn collect_type_refs(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if let Some(ret) = node.child_by_field_name("type") {
        for name in type_names(ret, source) {
            out.type_refs.push(TypeRef {
                from: Some(from.to_string()),
                name,
                line: line(ret),
            });
        }
    }
    if let Some(params) = node.child_by_field_name("parameters") {
        for parameter in children(params) {
            if let Some(ty) = parameter.child_by_field_name("type") {
                for name in type_names(ty, source) {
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

fn callee(node: Node<'_>, source: &str) -> Option<String> {
    match node.kind() {
        "method_invocation" => {
            let name = node
                .child_by_field_name("name")
                .map(|n| text(n, source).to_string())?;
            (!name.is_empty()).then_some(name)
        }
        "object_creation_expression" => {
            let ty = node.child_by_field_name("type")?;
            let name = type_name(ty, source);
            (!name.is_empty()).then_some(name)
        }
        _ => None,
    }
}

fn parse_route(annotation: &str, handler: &str, line: usize) -> Option<Route> {
    let text = annotation.trim().trim_start_matches('@');
    let (name, args) = text.split_once('(')?;
    let name = name.rsplit('.').next()?.trim();
    let method = match name {
        "GetMapping" => "GET",
        "PostMapping" => "POST",
        "PutMapping" => "PUT",
        "PatchMapping" => "PATCH",
        "DeleteMapping" => "DELETE",
        "RequestMapping" => "ANY",
        _ => return None,
    };
    let path = args.split(',').next()?.trim();
    let path = path.trim_matches(|c| matches!(c, '"' | '\'' | ')' | '(' | ' '));
    let path = path
        .strip_prefix("value")
        .unwrap_or(path)
        .trim_start_matches(['=', ' ']);
    let path = path.trim_matches(['"', '\'']);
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
        JavaParser
            .parse(Path::new("Sample.java"), source)
            .expect("parse")
    }

    #[test]
    fn extracts_packages_classes_interfaces_calls_bases_and_routes() {
        let parsed = parse(
            r#"
package demo;
import java.util.List;
import org.springframework.web.bind.annotation.GetMapping;

interface Repo { User find(int id); }

class Service extends BaseService implements Repo {
    @GetMapping("/users/{id}")
    public User find(int id) { return repo.find(id); }
}
"#,
        );

        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Module && e.name == "demo"));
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
        assert!(parsed.imports.iter().any(|i| i.module == "java.util.List"));
        assert!(parsed
            .bases
            .iter()
            .any(|b| b.kind == BaseKind::Extends && b.to == "BaseService"));
        assert!(parsed
            .bases
            .iter()
            .any(|b| b.kind == BaseKind::Implements && b.to == "Repo"));
        assert!(parsed.calls.iter().any(|c| c.callee == "find"));
        assert!(parsed
            .routes
            .iter()
            .any(|r| r.method == "GET" && r.path == "/users/{id}"));
        assert!(parsed.type_refs.iter().any(|t| t.name == "User"));
    }
}
