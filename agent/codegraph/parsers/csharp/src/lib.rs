//! # codegraph-parsers-csharp
//!
//! C# extraction for Kite's code graph.
//!
//! Behaviour reference: CodeGraph's C# parser (`codegraph-csharp`), rewritten for
//! Kite's parser contract. The spike covers namespaces, classes, interfaces,
//! methods, constructors, properties, usings, calls and base types. CG3 expands it
//! to the full entity and relationship set.

use std::path::Path;

use codegraph_parser::{
    BaseKind, BaseRef, Call, Entity, EntityKind, Import, ParseError, ParsedFile, Parser, Route,
    TypeRef,
};
use tree_sitter::{Node, Parser as TreeSitterParser};

/// C# extractor.
pub struct CSharpParser;

impl Parser for CSharpParser {
    fn language(&self) -> &'static str {
        "csharp"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["cs"]
    }

    fn parse(&self, _path: &Path, source: &str) -> Result<ParsedFile, ParseError> {
        let language: tree_sitter::Language = tree_sitter_c_sharp::LANGUAGE.into();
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

fn visibility(node: Node<'_>, source: &str) -> Option<String> {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "modifiers" {
            let text = text(child, source).trim();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }
    }
    None
}

fn entity(
    kind: EntityKind,
    name: &str,
    qualified: &str,
    parent: &Option<String>,
    node: Node<'_>,
    source: &str,
) -> Entity {
    Entity {
        kind,
        name: name.to_string(),
        qualified: qualified.to_string(),
        parent: parent.clone(),
        line_start: line(node),
        line_end: end_line(node),
        signature: None,
        visibility: visibility(node, source),
        attributes: Vec::new(),
    }
}

fn walk_children(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk(child, source, ctx, out);
    }
}

fn walk(node: Node<'_>, source: &str, ctx: &Ctx, out: &mut ParsedFile) {
    match node.kind() {
        "namespace_declaration" | "file_scoped_namespace_declaration" => {
            let Some(name_node) = node.child_by_field_name("name") else {
                walk_children(node, source, ctx, out);
                return;
            };
            let name = text(name_node, source).to_string();
            let qualified = qualify(&ctx.parent, &name);
            out.entities.push(entity(
                EntityKind::Module,
                &name,
                &qualified,
                &ctx.parent,
                node,
                source,
            ));
            let child_ctx = Ctx {
                parent: Some(qualified),
                function: None,
            };
            walk_children(node, source, &child_ctx, out);
        }
        "class_declaration" | "struct_declaration" | "record_declaration" => {
            let Some(name_node) = node.child_by_field_name("name") else {
                walk_children(node, source, ctx, out);
                return;
            };
            let name = text(name_node, source).to_string();
            let qualified = qualify(&ctx.parent, &name);
            let mut class = entity(
                EntityKind::Class,
                &name,
                &qualified,
                &ctx.parent,
                node,
                source,
            );
            class.attributes = attributes(node, source);
            out.entities.push(class);
            collect_bases(node, source, &qualified, out);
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
            let mut interface = entity(
                EntityKind::Interface,
                &name,
                &qualified,
                &ctx.parent,
                node,
                source,
            );
            interface.attributes = attributes(node, source);
            out.entities.push(interface);
            collect_bases(node, source, &qualified, out);
            let child_ctx = Ctx {
                parent: Some(qualified),
                function: None,
            };
            walk_children(node, source, &child_ctx, out);
        }
        "method_declaration" | "constructor_declaration" => {
            let Some(name_node) = node.child_by_field_name("name") else {
                walk_children(node, source, ctx, out);
                return;
            };
            let name = text(name_node, source).to_string();
            let qualified = qualify(&ctx.parent, &name);
            let mut entity = entity(
                EntityKind::Function,
                &name,
                &qualified,
                &ctx.parent,
                node,
                source,
            );
            entity.signature = signature(node, source);
            entity.attributes = attributes(node, source);
            for attribute in &entity.attributes {
                if let Some(route) = parse_route(attribute, &qualified, line(node)) {
                    out.routes.push(route);
                }
            }
            collect_type_refs(node, source, &qualified, out);
            out.entities.push(entity);
            let child_ctx = Ctx {
                parent: ctx.parent.clone(),
                function: Some(qualified),
            };
            walk_children(node, source, &child_ctx, out);
        }
        "property_declaration" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = text(name_node, source).to_string();
                let qualified = qualify(&ctx.parent, &name);
                out.entities.push(entity(
                    EntityKind::Variable,
                    &name,
                    &qualified,
                    &ctx.parent,
                    node,
                    source,
                ));
            }
            walk_children(node, source, ctx, out);
        }
        "using_directive" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if matches!(child.kind(), "qualified_name" | "identifier") {
                    let module = text(child, source).to_string();
                    if !module.is_empty() {
                        out.imports.push(Import {
                            module,
                            line: line(node),
                        });
                    }
                    break;
                }
            }
            walk_children(node, source, ctx, out);
        }
        "invocation_expression" | "object_creation_expression" => {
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

fn signature(node: Node<'_>, source: &str) -> Option<String> {
    let return_type = node
        .child_by_field_name("returns")
        .or_else(|| node.child_by_field_name("type"))
        .map(|n| text(n, source).trim().to_string());
    let parameters = node
        .child_by_field_name("parameters")
        .map(|n| text(n, source).trim().to_string());
    match (return_type, parameters) {
        (Some(ret), Some(params)) => Some(format!("{ret} {params}")),
        (None, Some(params)) => Some(params),
        (Some(ret), None) => Some(ret),
        (None, None) => None,
    }
}

fn attributes(node: Node<'_>, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() != "attribute_list" {
            continue;
        }
        let mut inner = child.walk();
        for attribute in child.named_children(&mut inner) {
            if attribute.kind() == "attribute" {
                out.push(text(attribute, source).trim().to_string());
            }
        }
    }
    out
}

fn collect_type_refs(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    if let Some(ret) = node
        .child_by_field_name("returns")
        .or_else(|| node.child_by_field_name("type"))
    {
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
    if node.kind() == "identifier" {
        let name = text(node, source).to_string();
        if !name.is_empty() {
            out.type_refs.push(TypeRef {
                from: Some(from.to_string()),
                name,
                line: line(node),
            });
        }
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

fn parse_route(attribute: &str, handler: &str, line: usize) -> Option<Route> {
    let text = attribute
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let (name, args) = text.split_once('(')?;
    let name = name.rsplit('.').next()?.trim();
    let method = match name {
        "HttpGet" => "GET",
        "HttpPost" => "POST",
        "HttpPut" => "PUT",
        "HttpPatch" => "PATCH",
        "HttpDelete" => "DELETE",
        "Route" => "ANY",
        _ => return None,
    };
    let path = args.split(',').next()?.trim();
    let path = path.trim_matches(|c| matches!(c, '"' | '\'' | ')' | '(' | ' '));
    if path.is_empty() {
        return None;
    }
    Some(Route {
        method: method.to_string(),
        path: path.to_string(),
        handler: handler.to_string(),
        line,
    })
}

fn collect_bases(node: Node<'_>, source: &str, from: &str, out: &mut ParsedFile) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() != "base_list" {
            continue;
        }
        let mut first_non_interface = true;
        let mut inner = child.walk();
        for base in child.named_children(&mut inner) {
            let to = text(base, source).trim().to_string();
            if to.is_empty() {
                continue;
            }
            let is_interface =
                to.starts_with('I') && to.chars().nth(1).is_some_and(|c| c.is_uppercase());
            let kind = if is_interface {
                BaseKind::Implements
            } else if first_non_interface {
                first_non_interface = false;
                BaseKind::Extends
            } else {
                BaseKind::Implements
            };
            out.bases.push(BaseRef {
                from: from.to_string(),
                to,
                kind,
                line: line(base),
            });
        }
        break;
    }
}

fn callee(node: Node<'_>, source: &str) -> Option<String> {
    let target = match node.kind() {
        "invocation_expression" => node.child_by_field_name("function"),
        "object_creation_expression" => node.child_by_field_name("type"),
        _ => None,
    }?;
    let mut text = text(target, source).trim();
    for prefix in ["this.", "base."] {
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
        .all(|c| c.is_alphanumeric() || c == '_' || c == '@')
    {
        return None;
    }
    Some(last.trim_start_matches('@').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_parser::{BaseKind, EntityKind};

    fn parse(source: &str) -> ParsedFile {
        CSharpParser
            .parse(Path::new("Sample.cs"), source)
            .expect("parse")
    }

    #[test]
    fn extracts_namespaces_classes_methods_usings_calls_and_bases() {
        let parsed = parse(
            r#"
using System;
namespace Shop {
  public class Order : Entity, IValid {
    [HttpGet("/orders/{id}")]
    public Order Save(int id) { repo.Write(this); return this; }
  }
}
"#,
        );

        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Module && e.name == "Shop"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Class && e.name == "Order"));
        assert!(parsed
            .entities
            .iter()
            .any(|e| e.kind == EntityKind::Function && e.name == "Save"));
        assert!(parsed.imports.iter().any(|i| i.module == "System"));
        assert!(parsed
            .bases
            .iter()
            .any(|b| b.kind == BaseKind::Extends && b.to == "Entity"));
        assert!(parsed
            .bases
            .iter()
            .any(|b| b.kind == BaseKind::Implements && b.to == "IValid"));
        assert!(parsed.calls.iter().any(|c| c.callee == "Write"));
        assert!(parsed
            .routes
            .iter()
            .any(|r| r.method == "GET" && r.path == "/orders/{id}"));
        assert!(parsed.type_refs.iter().any(|t| t.name == "Order"));
    }
}
