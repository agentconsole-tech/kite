//! # codegraph-parsers-kotlin
//!
//! Kotlin extraction for Kite's code graph: packages, imports, classes,
//! interfaces, objects, functions, calls, base types, annotations and routes.
//!
//! Behaviour reference: CodeGraph's Kotlin parser (`codegraph-kotlin`), rewritten
//! for Kite's parser contract. Kite uses the `tree-sitter-kotlin-ng` grammar
//! dependency rather than vendoring a parser.

use std::path::Path;

use codegraph_parser::{
    BaseKind, BaseRef, Call, Entity, EntityKind, Import, ParseError, ParsedFile, Route, TypeRef,
};
use tree_sitter::{Node, Parser as TreeSitterParser};

/// Kotlin extractor.
pub struct KotlinParser;

impl codegraph_parser::Parser for KotlinParser {
    fn language(&self) -> &'static str {
        "kotlin"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["kt", "kts"]
    }

    fn parse(&self, _path: &Path, source: &str) -> Result<ParsedFile, ParseError> {
        let language: tree_sitter::Language = tree_sitter_kotlin_ng::LANGUAGE.into();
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
        "package_header" => {
            let name = text(node, source)
                .trim()
                .trim_start_matches("package")
                .trim();
            if !name.is_empty() {
                out.entities.push(Entity {
                    kind: EntityKind::Module,
                    name: name.to_string(),
                    qualified: name.to_string(),
                    parent: None,
                    line_start: line(node),
                    line_end: end_line(node),
                    signature: None,
                    visibility: None,
                    attributes: Vec::new(),
                });
            }
        }
        "import" => {
            let module = text(node, source)
                .trim()
                .trim_start_matches("import")
                .trim()
                .trim_end_matches(".*")
                .trim()
                .to_string();
            if !module.is_empty() {
                out.imports.push(Import {
                    module,
                    line: line(node),
                });
            }
        }
        "class_declaration" | "object_declaration" => {
            walk_class(node, source, ctx, out);
        }
        "function_declaration" => {
            walk_function(node, source, ctx, out);
        }
        "call_expression" | "navigation_expression" => {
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

fn walk_class(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    let Some(name_node) = node.child_by_field_name("name") else {
        walk_children(node, source, ctx, out);
        return;
    };
    let name = text(name_node, source).to_string();
    let qualified = qualify(&ctx.parent, &name);
    let is_interface = all_children(node).iter().any(|c| c.kind() == "interface");
    let kind = if is_interface {
        EntityKind::Interface
    } else {
        EntityKind::Class
    };
    let modifiers = all_children(node)
        .into_iter()
        .find(|c| c.kind() == "modifiers")
        .map(|c| text(c, source).to_string())
        .unwrap_or_default();
    out.entities.push(Entity {
        kind,
        name: name.clone(),
        qualified: qualified.clone(),
        parent: ctx.parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: None,
        visibility: visibility(&modifiers),
        attributes: annotations(node, source),
    });

    collect_bases(node, source, &qualified, out);

    let child_ctx = Ctx {
        parent: Some(qualified),
        function: None,
    };
    if let Some(body) = all_children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "class_body" | "enum_class_body"))
    {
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
    let modifiers = all_children(node)
        .into_iter()
        .find(|c| c.kind() == "modifiers")
        .map(|c| text(c, source).to_string())
        .unwrap_or_default();
    let attributes = annotations(node, source);
    out.entities.push(Entity {
        kind: EntityKind::Function,
        name: name.clone(),
        qualified: qualified.clone(),
        parent: ctx.parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: signature(node, source),
        visibility: visibility(&modifiers),
        attributes: attributes.clone(),
    });

    for annotation in &attributes {
        if let Some(route) = parse_route(annotation, &qualified, line(node)) {
            out.routes.push(route);
        }
    }
    collect_type_refs(node, source, &qualified, out);

    let child_ctx = Ctx {
        parent: Some(qualified.clone()),
        function: Some(qualified),
    };
    if let Some(body) = all_children(node)
        .into_iter()
        .find(|c| c.kind() == "function_body")
    {
        walk_children(body, source, &child_ctx, out);
    } else {
        walk_children(node, source, &child_ctx, out);
    }
}

fn collect_bases(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    let Some(specs) = all_children(node)
        .into_iter()
        .find(|c| c.kind() == "delegation_specifiers")
    else {
        return;
    };
    for spec in children(specs) {
        if spec.kind() != "delegation_specifier" {
            continue;
        }
        let has_constructor = all_children(spec)
            .iter()
            .any(|c| c.kind() == "constructor_invocation");
        let to = type_name(spec, source);
        if to.is_empty() {
            continue;
        }
        out.bases.push(BaseRef {
            from: from.to_string(),
            to,
            kind: if has_constructor {
                BaseKind::Extends
            } else {
                BaseKind::Implements
            },
            line: line(spec),
        });
    }
}

fn type_name(node: Node<'_>, source: &str) -> String {
    for child in all_children(node) {
        if matches!(
            child.kind(),
            "type_identifier" | "simple_identifier" | "identifier"
        ) {
            return text(child, source).to_string();
        }
        if matches!(
            child.kind(),
            "user_type" | "constructor_invocation" | "nullable_type"
        ) {
            let nested = type_name(child, source);
            if !nested.is_empty() {
                return nested;
            }
        }
    }
    String::new()
}

fn signature(node: Node<'_>, source: &str) -> Option<String> {
    let params = all_children(node)
        .into_iter()
        .find(|c| c.kind() == "function_value_parameters")
        .map(|c| text(c, source).trim().to_string());
    let ret = all_children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "type" | "user_type"))
        .map(|c| text(c, source).trim().to_string());
    match (params, ret) {
        (Some(params), Some(ret)) => Some(format!("{params}: {ret}")),
        (Some(params), None) => Some(params),
        (None, Some(ret)) => Some(format!(": {ret}")),
        (None, None) => None,
    }
}

fn visibility(modifiers: &str) -> Option<String> {
    for value in ["private", "protected", "internal", "public"] {
        if modifiers.contains(value) {
            return Some(value.to_string());
        }
    }
    None
}

fn annotations(node: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for child in all_children(node) {
        if child.kind() == "modifiers" {
            for inner in children(child) {
                if inner.kind() == "annotation" {
                    out.push(text(inner, source).trim().to_string());
                }
            }
        }
    }
    out
}

fn collect_type_refs(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if let Some(params) = all_children(node)
        .into_iter()
        .find(|c| c.kind() == "function_value_parameters")
    {
        collect_types(params, source, from, out);
    }
    if let Some(ret) = all_children(node)
        .into_iter()
        .find(|c| matches!(c.kind(), "type" | "user_type"))
    {
        collect_types(ret, source, from, out);
    }
}

fn collect_types(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if matches!(
        node.kind(),
        "type_identifier" | "simple_identifier" | "identifier"
    ) {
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
        "Int"
            | "Long"
            | "Short"
            | "Byte"
            | "Float"
            | "Double"
            | "Boolean"
            | "Char"
            | "String"
            | "Unit"
            | "Any"
            | "Nothing"
            | "Array"
            | "List"
            | "Map"
            | "Set"
            | "MutableList"
            | "MutableMap"
            | "MutableSet"
    ) || name.starts_with("kotlin.")
}

fn callee(node: Node<'_>, source: &str) -> Option<String> {
    let target = if node.kind() == "call_expression" {
        all_children(node)
            .into_iter()
            .find(|c| matches!(c.kind(), "simple_identifier" | "navigation_expression"))
    } else {
        Some(node)
    }?;
    let name = navigation_name(target, source);
    (!name.is_empty()).then_some(name)
}

fn navigation_name(node: Node<'_>, source: &str) -> String {
    let mut result = String::new();
    for child in all_children(node) {
        if matches!(child.kind(), "simple_identifier" | "identifier") {
            result = text(child, source).to_string();
        } else if child.kind() == "navigation_expression" {
            let nested = navigation_name(child, source);
            if !nested.is_empty() {
                result = nested;
            }
        }
    }
    result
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
        KotlinParser
            .parse(Path::new("Sample.kt"), source)
            .expect("parse")
    }

    #[test]
    fn extracts_packages_classes_interfaces_calls_bases_and_routes() {
        let parsed = parse(
            r#"
package demo
import org.springframework.web.bind.annotation.GetMapping

interface Repo { fun find(id: Int): User }

class Service(private val repo: Repo) : BaseService(), Repo {
    @GetMapping("/users/{id}")
    fun get(id: Int): User { return repo.find(id) }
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
            .any(|e| e.kind == EntityKind::Function && e.name == "get"));
        assert!(parsed
            .imports
            .iter()
            .any(|i| i.module.contains("GetMapping")));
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
