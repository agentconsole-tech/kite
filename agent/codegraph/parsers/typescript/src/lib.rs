//! # codegraph-parsers-typescript
//!
//! TypeScript, TSX, JavaScript and JSX extraction for Kite's code graph.
//!
//! Behaviour reference: CodeGraph's TypeScript parser (`codegraph-typescript`),
//! rewritten for Kite's parser contract. The spike covers functions, classes,
//! interfaces, imports, calls and base types. CG3 expands it to the full entity
//! and relationship set.

use std::path::Path;

use codegraph_parser::{
    BaseKind, BaseRef, Call, Entity, EntityKind, Import, ParseError, ParsedFile, Parser, Route,
    TypeRef,
};
use tree_sitter::{Node, Parser as TreeSitterParser};

/// TypeScript/JavaScript extractor.
pub struct TypeScriptParser;

impl Parser for TypeScriptParser {
    fn language(&self) -> &'static str {
        "typescript"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["ts", "tsx", "js", "jsx", "mjs", "cjs"]
    }

    fn parse(&self, path: &Path, source: &str) -> Result<ParsedFile, ParseError> {
        let tsx = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e, "tsx" | "jsx" | "js"));
        let language: tree_sitter::Language = if tsx {
            tree_sitter_typescript::LANGUAGE_TSX.into()
        } else {
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
        };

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

fn visibility(node: Node<'_>) -> Option<String> {
    node.parent()
        .filter(|p| p.kind() == "export_statement")
        .map(|_| "public".to_string())
}

fn entity(
    kind: EntityKind,
    name: &str,
    qualified: &str,
    parent: &Option<String>,
    node: Node<'_>,
) -> Entity {
    Entity {
        kind,
        name: name.to_string(),
        qualified: qualified.to_string(),
        parent: parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: None,
        visibility: visibility(node),
        attributes: Vec::new(),
    }
}

fn decorators(node: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "decorator" {
            out.push(text(child, source).trim_start_matches('@').to_string());
        }
    }
    let mut current = node.prev_sibling();
    while let Some(previous) = current {
        if previous.kind() == "decorator" {
            out.push(text(previous, source).trim_start_matches('@').to_string());
            current = previous.prev_sibling();
        } else {
            break;
        }
    }
    out
}

fn collect_type_refs(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if let Some(ret) = node.child_by_field_name("return_type") {
        collect_types(ret, source, from, out);
    }
    if let Some(params) = node.child_by_field_name("parameters") {
        let mut cursor = params.walk();
        for parameter in params.named_children(&mut cursor) {
            if let Some(ty) = parameter.child_by_field_name("type") {
                collect_types(ty, source, from, out);
            }
        }
    }
}

fn collect_types(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if node.kind() == "type_identifier" {
        let name = text(node, source).to_string();
        out.type_refs.push(TypeRef {
            from: Some(from.to_string()),
            name,
            line: line(node),
        });
        return;
    }
    if node.kind() == "predefined_type" {
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_types(child, source, from, out);
    }
}

fn parse_route(decorator: &str, handler: &str, line: usize) -> Option<Route> {
    let text = decorator.trim();
    let (name, args) = text.split_once('(')?;
    let method = match name.trim() {
        "Get" => "GET",
        "Post" => "POST",
        "Put" => "PUT",
        "Patch" => "PATCH",
        "Delete" => "DELETE",
        _ => return None,
    };
    let path = args.split(',').next()?.trim();
    let path = path.trim_matches(|c| matches!(c, '"' | '\'' | ')' | '(' | ' ' | '`'));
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

fn walk_children(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk(child, source, ctx, out);
    }
}

fn walk(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    match node.kind() {
        "class_declaration" | "abstract_class_declaration" | "class" => {
            let Some(name_node) = node.child_by_field_name("name") else {
                walk_children(node, source, ctx, out);
                return;
            };
            let name = text(name_node, source).to_string();
            let qualified = qualify(&ctx.parent, &name);
            let mut class = entity(EntityKind::Class, &name, &qualified, &ctx.parent, node);
            class.attributes = decorators(node, source);
            out.entities.push(class);
            collect_heritage(node, source, &qualified, out);
            let child_ctx = Ctx {
                parent: Some(qualified),
                function: None,
            };
            walk_children(node, source, &child_ctx, out);
        }
        "interface_declaration" => {
            let Some(name_node) = node.child_by_field_name("name") else {
                walk_children(node, source, ctx, out);
                return;
            };
            let name = text(name_node, source).to_string();
            let qualified = qualify(&ctx.parent, &name);
            let mut interface = entity(EntityKind::Interface, &name, &qualified, &ctx.parent, node);
            interface.attributes = decorators(node, source);
            out.entities.push(interface);
            collect_heritage(node, source, &qualified, out);
            let child_ctx = Ctx {
                parent: Some(qualified),
                function: None,
            };
            walk_children(node, source, &child_ctx, out);
        }
        "function_declaration" => {
            let Some(name_node) = node.child_by_field_name("name") else {
                walk_children(node, source, ctx, out);
                return;
            };
            let name = text(name_node, source).to_string();
            let qualified = qualify(&ctx.parent, &name);
            let mut function = entity(EntityKind::Function, &name, &qualified, &ctx.parent, node);
            function.attributes = decorators(node, source);
            for attribute in &function.attributes {
                if let Some(route) = parse_route(attribute, &qualified, line(node)) {
                    out.routes.push(route);
                }
            }
            collect_type_refs(node, source, &qualified, out);
            out.entities.push(function);
            let child_ctx = Ctx {
                parent: ctx.parent.clone(),
                function: Some(qualified),
            };
            walk_children(node, source, &child_ctx, out);
        }
        "method_definition" => {
            let Some(name_node) = node.child_by_field_name("name") else {
                walk_children(node, source, ctx, out);
                return;
            };
            let name = text(name_node, source).to_string();
            let qualified = qualify(&ctx.parent, &name);
            let mut method = entity(EntityKind::Function, &name, &qualified, &ctx.parent, node);
            method.attributes = decorators(node, source);
            for attribute in &method.attributes {
                if let Some(route) = parse_route(attribute, &qualified, line(node)) {
                    out.routes.push(route);
                }
            }
            collect_type_refs(node, source, &qualified, out);
            out.entities.push(method);
            let child_ctx = Ctx {
                parent: ctx.parent.clone(),
                function: Some(qualified),
            };
            walk_children(node, source, &child_ctx, out);
        }
        "variable_declarator" => {
            let name = node
                .child_by_field_name("name")
                .map(|n| text(n, source).to_string());
            let value = node.child_by_field_name("value");
            if let (Some(name), Some(value)) = (name, value) {
                if matches!(
                    value.kind(),
                    "arrow_function" | "function_expression" | "function"
                ) {
                    let qualified = qualify(&ctx.parent, &name);
                    out.entities.push(entity(
                        EntityKind::Function,
                        &name,
                        &qualified,
                        &ctx.parent,
                        node,
                    ));
                    let child_ctx = Ctx {
                        parent: ctx.parent.clone(),
                        function: Some(qualified),
                    };
                    walk_children(node, source, &child_ctx, out);
                    return;
                }
            }
            walk_children(node, source, ctx, out);
        }
        "import_statement" => {
            if let Some(source_node) = node.child_by_field_name("source") {
                let module = text(source_node, source)
                    .trim_matches(['"', '\''])
                    .to_string();
                if !module.is_empty() {
                    out.imports.push(Import {
                        module,
                        line: line(node),
                    });
                }
            }
            walk_children(node, source, ctx, out);
        }
        "call_expression" => {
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

fn collect_heritage(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "class_heritage" {
            collect_heritage_clauses(child, source, from, out);
        }
    }
}

fn collect_heritage_clauses(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let kind = match child.kind() {
            "extends_clause" => Some(BaseKind::Extends),
            "implements_clause" => Some(BaseKind::Implements),
            _ => None,
        };
        if let Some(kind) = kind {
            let mut inner = child.walk();
            for target in child.named_children(&mut inner) {
                let to = text(target, source).trim();
                if to.is_empty() {
                    continue;
                }
                out.bases.push(BaseRef {
                    from: from.to_string(),
                    to: to.to_string(),
                    kind,
                    line: line(target),
                });
            }
        } else {
            collect_heritage_clauses(child, source, from, out);
        }
    }
}

fn normalize_callee(raw: &str) -> Option<String> {
    let mut text = raw.trim();
    for prefix in ["this.", "super.", "await "] {
        text = text.strip_prefix(prefix).unwrap_or(text);
    }
    let last = text.rsplit('.').next().unwrap_or(text);
    let last = last.split('<').next().unwrap_or(last).trim();
    let last = last.trim_end_matches('?');
    if last.is_empty() {
        return None;
    }
    if !last
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    {
        return None;
    }
    Some(last.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_parser::{BaseKind, EntityKind};

    fn parse(source: &str) -> ParsedFile {
        TypeScriptParser
            .parse(Path::new("sample.ts"), source)
            .expect("parse")
    }

    #[test]
    fn extracts_classes_functions_calls_imports_and_bases() {
        let parsed = parse(
            r#"
import { db } from "./db";
class User extends Base implements Serializable {
  @Get('/users/:id')
  save(id: string): User { db.write(this); return this; }
}
function helper() { const u = new User(); u.save(); }
const arrow = () => helper();
"#,
        );

        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Class && e.name == "User"));
        for name in ["save", "helper", "arrow"] {
            assert!(
                parsed
                    .entities
                    .iter()
                    .any(|e| e.kind == EntityKind::Function && e.name == name),
                "missing function {name}"
            );
        }
        assert!(parsed.imports.iter().any(|i| i.module == "./db"));
        assert!(parsed
            .bases
            .iter()
            .any(|b| b.kind == BaseKind::Extends && b.to == "Base"));
        assert!(parsed
            .bases
            .iter()
            .any(|b| b.kind == BaseKind::Implements && b.to == "Serializable"));
        for callee in ["write", "save", "helper"] {
            assert!(
                parsed.calls.iter().any(|c| c.callee == callee),
                "missing call {callee}"
            );
        }
        assert!(parsed
            .routes
            .iter()
            .any(|r| r.method == "GET" && r.path == "/users/:id"));
        assert!(parsed.type_refs.iter().any(|t| t.name == "User"));
    }
}
