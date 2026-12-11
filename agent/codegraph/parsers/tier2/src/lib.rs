//! # codegraph-parsers-tier2
//!
//! Tier 2 language extractors for Kite's code graph: Ruby, Swift, C, C++, Scala,
//! Groovy, Lua, Elixir, Haskell, OCaml, Julia, Bash, CSS, Dockerfile, HCL, TOML,
//! YAML, Solidity, Verilog, Tcl, Clojure, Elm, Erlang and Objective-C.
//!
//! CG4 is a broad-coverage pass: entities, calls and imports where the grammar
//! exposes them. Cross-file resolution, complexity, routes and type references are
//! completed in CG5/CG7. Every language has a parser and a smoke test.

use std::path::Path;

use codegraph_parser::{Call, Entity, EntityKind, Import, ParseError, ParsedFile, Parser};
use tree_sitter::{Node, Parser as TreeSitterParser};

/// One Tier 2 language definition.
pub struct Tier2Parser {
    language: &'static str,
    extensions: &'static [&'static str],
    grammar: fn() -> tree_sitter::Language,
}

impl Tier2Parser {
    /// Build a parser from a language definition.
    pub fn new(
        language: &'static str,
        extensions: &'static [&'static str],
        grammar: fn() -> tree_sitter::Language,
    ) -> Self {
        Self {
            language,
            extensions,
            grammar,
        }
    }
}

impl Parser for Tier2Parser {
    fn language(&self) -> &'static str {
        self.language
    }

    fn extensions(&self) -> &'static [&'static str] {
        self.extensions
    }

    fn parse(&self, path: &Path, source: &str) -> Result<ParsedFile, ParseError> {
        let mut parser = TreeSitterParser::new();
        parser
            .set_language(&(self.grammar)())
            .map_err(|e| ParseError::new(format!("set_language: {e}")))?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| ParseError::new("tree-sitter returned no tree"))?;
        let mut out = ParsedFile::default();

        // CSS has thousands of rules per stylesheet; one module per file is the
        // useful graph shape, not one class per selector.
        if self.language == "css" {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("stylesheet")
                .to_string();
            out.entities.push(entity(
                EntityKind::Module,
                name.clone(),
                name,
                None,
                tree.root_node(),
            ));
            return Ok(out);
        }

        walk(
            tree.root_node(),
            source,
            self.language,
            &Ctx::default(),
            &mut out,
        );
        Ok(out)
    }
}

/// All Tier 2 parsers.
pub fn parsers() -> Vec<Box<dyn Parser>> {
    vec![
        Box::new(Tier2Parser::new("ruby", &["rb"], ruby)),
        Box::new(Tier2Parser::new("swift", &["swift"], swift)),
        Box::new(Tier2Parser::new("c", &["c", "h"], c)),
        Box::new(Tier2Parser::new(
            "cpp",
            &["cpp", "cc", "cxx", "hpp", "hh", "hxx"],
            cpp,
        )),
        Box::new(Tier2Parser::new("scala", &["scala", "sc"], scala)),
        Box::new(Tier2Parser::new("groovy", &["groovy"], groovy)),
        Box::new(Tier2Parser::new("lua", &["lua"], lua)),
        Box::new(Tier2Parser::new("elixir", &["ex", "exs"], elixir)),
        Box::new(Tier2Parser::new("haskell", &["hs"], haskell)),
        Box::new(Tier2Parser::new("ocaml", &["ml", "mli"], ocaml)),
        Box::new(Tier2Parser::new("julia", &["jl"], julia)),
        Box::new(Tier2Parser::new("bash", &["sh", "bash"], bash)),
        Box::new(Tier2Parser::new("css", &["css"], css)),
        Box::new(Tier2Parser::new("dockerfile", &["dockerfile"], dockerfile)),
        Box::new(Tier2Parser::new("hcl", &["hcl", "tf"], hcl)),
        Box::new(Tier2Parser::new("toml", &["toml"], toml)),
        Box::new(Tier2Parser::new("yaml", &["yaml", "yml"], yaml)),
        Box::new(Tier2Parser::new("solidity", &["sol"], solidity)),
        Box::new(Tier2Parser::new("verilog", &["v", "sv"], verilog)),
        Box::new(Tier2Parser::new("tcl", &["tcl"], tcl)),
        Box::new(Tier2Parser::new(
            "clojure",
            &["clj", "cljs", "cljc"],
            clojure,
        )),
        Box::new(Tier2Parser::new("elm", &["elm"], elm)),
        Box::new(Tier2Parser::new("erlang", &["erl", "hrl"], erlang)),
        Box::new(Tier2Parser::new("objc", &["m", "mm"], objc)),
    ]
}

fn ruby() -> tree_sitter::Language {
    tree_sitter_ruby::LANGUAGE.into()
}
fn swift() -> tree_sitter::Language {
    tree_sitter_swift::LANGUAGE.into()
}
fn c() -> tree_sitter::Language {
    tree_sitter_c::LANGUAGE.into()
}
fn cpp() -> tree_sitter::Language {
    tree_sitter_cpp::LANGUAGE.into()
}
fn scala() -> tree_sitter::Language {
    tree_sitter_scala::LANGUAGE.into()
}
fn groovy() -> tree_sitter::Language {
    tree_sitter_groovy::LANGUAGE.into()
}
fn lua() -> tree_sitter::Language {
    tree_sitter_lua::LANGUAGE.into()
}
fn elixir() -> tree_sitter::Language {
    tree_sitter_elixir::LANGUAGE.into()
}
fn haskell() -> tree_sitter::Language {
    tree_sitter_haskell::LANGUAGE.into()
}
fn ocaml() -> tree_sitter::Language {
    tree_sitter_ocaml::LANGUAGE_OCAML.into()
}
fn julia() -> tree_sitter::Language {
    tree_sitter_julia::LANGUAGE.into()
}
fn bash() -> tree_sitter::Language {
    tree_sitter_bash::LANGUAGE.into()
}
fn css() -> tree_sitter::Language {
    tree_sitter_css::LANGUAGE.into()
}
fn dockerfile() -> tree_sitter::Language {
    tree_sitter_containerfile::LANGUAGE.into()
}
fn hcl() -> tree_sitter::Language {
    tree_sitter_hcl::LANGUAGE.into()
}
fn toml() -> tree_sitter::Language {
    tree_sitter_toml_ng::LANGUAGE.into()
}
fn yaml() -> tree_sitter::Language {
    tree_sitter_yaml::LANGUAGE.into()
}
fn solidity() -> tree_sitter::Language {
    tree_sitter_solidity::LANGUAGE.into()
}
fn verilog() -> tree_sitter::Language {
    tree_sitter_verilog::LANGUAGE.into()
}
fn tcl() -> tree_sitter::Language {
    tree_sitter_tcl::LANGUAGE.into()
}
fn clojure() -> tree_sitter::Language {
    tree_sitter_clojure::LANGUAGE.into()
}
fn elm() -> tree_sitter::Language {
    tree_sitter_elm::LANGUAGE.into()
}
fn erlang() -> tree_sitter::Language {
    tree_sitter_erlang::LANGUAGE.into()
}
fn objc() -> tree_sitter::Language {
    tree_sitter_objc::LANGUAGE.into()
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

fn walk_children(node: Node<'_>, source: &str, language: &str, ctx: &Ctx, out: &mut ParsedFile) {
    for child in children(node) {
        walk(child, source, language, ctx, out);
    }
}

fn walk(node: Node<'_>, source: &str, language: &str, ctx: &Ctx, out: &mut ParsedFile) {
    if let Some(import) = import_of(node, source) {
        out.imports.push(import);
        return;
    }

    if let Some((kind, name)) = special_entity(language, node, source) {
        let qualified = qualify(&ctx.parent, &name);
        out.entities.push(entity(
            kind,
            name,
            qualified.clone(),
            ctx.parent.clone(),
            node,
        ));
        let child_ctx = match kind {
            EntityKind::Class | EntityKind::Interface | EntityKind::Module => Ctx {
                parent: Some(qualified),
                function: None,
            },
            _ => Ctx {
                parent: Some(qualified.clone()),
                function: Some(qualified),
            },
        };
        walk_children(node, source, language, &child_ctx, out);
        return;
    }

    match category(node.kind()) {
        Some(Category::Call) => {
            if let Some(callee) = callee(node, source) {
                out.calls.push(Call {
                    caller: ctx.function.clone(),
                    callee,
                    line: line(node),
                });
            }
            walk_children(node, source, language, ctx, out);
        }
        Some(Category::Class) | Some(Category::Interface) | Some(Category::Module) => {
            if let Some(name) = name_of(node, source) {
                let kind = match category(node.kind()) {
                    Some(Category::Interface) => EntityKind::Interface,
                    Some(Category::Module) => EntityKind::Module,
                    _ => EntityKind::Class,
                };
                let qualified = qualify(&ctx.parent, &name);
                out.entities.push(entity(
                    kind,
                    name,
                    qualified.clone(),
                    ctx.parent.clone(),
                    node,
                ));
                let child_ctx = Ctx {
                    parent: Some(qualified),
                    function: None,
                };
                walk_children(node, source, language, &child_ctx, out);
            } else {
                walk_children(node, source, language, ctx, out);
            }
        }
        Some(Category::Function) => {
            if let Some(name) = name_of(node, source) {
                let qualified = qualify(&ctx.parent, &name);
                out.entities.push(entity(
                    EntityKind::Function,
                    name,
                    qualified.clone(),
                    ctx.parent.clone(),
                    node,
                ));
                let child_ctx = Ctx {
                    parent: Some(qualified.clone()),
                    function: Some(qualified),
                };
                walk_children(node, source, language, &child_ctx, out);
            } else {
                walk_children(node, source, language, ctx, out);
            }
        }
        None => walk_children(node, source, language, ctx, out),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Category {
    Class,
    Interface,
    Module,
    Function,
    Call,
}

fn category(kind: &str) -> Option<Category> {
    if kind.contains("import")
        || kind.contains("include")
        || kind.contains("require")
        || kind == "use_declaration"
        || kind == "using_declaration"
    {
        return None; // imports are handled before category
    }
    if kind.contains("call") || kind.contains("invocation") {
        return Some(Category::Call);
    }
    if kind.contains("interface") || kind.contains("trait") || kind.contains("protocol") {
        return Some(Category::Interface);
    }
    if kind.contains("class")
        || kind.contains("struct")
        || kind.contains("record")
        || kind.contains("object")
        || kind.contains("enum")
        || kind.contains("contract")
        || kind.contains("union")
        || kind.contains("data_type")
    {
        return Some(Category::Class);
    }
    if kind.contains("module")
        || kind.contains("namespace")
        || kind.contains("package")
        || kind.contains("library")
        || kind.contains("program")
    {
        return Some(Category::Module);
    }
    if kind.contains("function")
        || kind.contains("method")
        || kind.contains("subroutine")
        || kind.contains("proc")
        || kind == "def"
        || kind.contains("constructor")
        || kind.contains("value_definition")
        || kind.contains("fun_decl")
    {
        return Some(Category::Function);
    }
    None
}

fn entity(
    kind: EntityKind,
    name: String,
    qualified: String,
    parent: Option<String>,
    node: Node<'_>,
) -> Entity {
    Entity {
        kind,
        name,
        qualified,
        parent,
        line_start: line(node),
        line_end: end_line(node),
        signature: None,
        visibility: None,
        attributes: Vec::new(),
    }
}

fn name_of(node: Node<'_>, source: &str) -> Option<String> {
    if let Some(name) = node.child_by_field_name("name") {
        let value = text(name, source).trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    for child in all_children(node) {
        if name_like(child.kind()) {
            let value = text(child, source).trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    let value = text(node, source).trim();
    let first = value.split_whitespace().next().unwrap_or("");
    let first = first.trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
    (!first.is_empty()).then(|| first.to_string())
}

fn name_like(kind: &str) -> bool {
    kind.contains("identifier")
        || kind == "name"
        || kind.contains("constant")
        || kind.contains("symbol")
        || kind.contains("word")
        || kind.contains("atom")
        || kind.contains("selector")
        || kind.contains("field_identifier")
        || kind.contains("property_identifier")
        || kind.contains("namespace_name")
        || kind.contains("sym_lit")
        || kind.contains("kwd_lit")
}

fn import_of(node: Node<'_>, source: &str) -> Option<Import> {
    let kind = node.kind();
    let is_import = kind.contains("import")
        || kind.contains("include")
        || kind.contains("require")
        || kind == "use_declaration"
        || kind == "using_declaration"
        || kind == "namespace_use_declaration";
    if !is_import {
        return None;
    }
    let raw = text(node, source).trim();
    let mut module = raw
        .trim_start_matches("import")
        .trim_start_matches("include")
        .trim_start_matches("require")
        .trim_start_matches("using")
        .trim_start_matches("use")
        .trim()
        .trim_end_matches(';')
        .trim()
        .to_string();
    if module.is_empty() {
        return None;
    }
    if module.contains(' ') {
        module = module
            .split_whitespace()
            .next()
            .unwrap_or(&module)
            .to_string();
    }
    Some(Import {
        module,
        line: line(node),
    })
}

fn callee(node: Node<'_>, source: &str) -> Option<String> {
    let target = ["function", "name", "method", "callee", "selector", "target"]
        .iter()
        .find_map(|field| node.child_by_field_name(field))
        .or_else(|| all_children(node).into_iter().find(|c| name_like(c.kind())))?;
    let raw = text(target, source).trim();
    let last = raw
        .rsplit(['.', ':', '\\', '/'])
        .next()
        .unwrap_or(raw)
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
    if last.is_empty() {
        return None;
    }
    Some(last.to_string())
}

fn special_entity(language: &str, node: Node<'_>, source: &str) -> Option<(EntityKind, String)> {
    let kind = node.kind();
    match language {
        "css" if kind == "rule_set" => Some((EntityKind::Class, selector(node, source))),
        "dockerfile" if kind == "instruction" => {
            let name = text(node, source)
                .trim()
                .split_whitespace()
                .next()?
                .to_string();
            Some((EntityKind::Function, name))
        }
        "hcl" if kind == "block" => Some((EntityKind::Class, name_of(node, source)?)),
        "toml" if kind == "table" || kind == "table_array_element" => {
            Some((EntityKind::Module, name_of(node, source)?))
        }
        "toml" if kind == "pair" => Some((EntityKind::Variable, name_of(node, source)?)),
        "yaml" if kind == "block_mapping_pair" => {
            Some((EntityKind::Variable, name_of(node, source)?))
        }
        "ocaml" if kind == "value_definition" => {
            Some((EntityKind::Function, name_of(node, source)?))
        }
        "cobol" if kind == "program_definition" => {
            Some((EntityKind::Module, cobol_program_name(node, source)))
        }
        "cobol" if kind == "paragraph_header" || kind == "section_header" => {
            Some((EntityKind::Function, name_of(node, source)?))
        }
        "clojure" if kind == "list_lit" => {
            let mut items = children(node).into_iter();
            let head = items.next().map(|n| text(n, source).trim())?;
            let name = items.next().map(|n| text(n, source).trim().to_string())?;
            match head {
                "defn" | "defn-" | "defmacro" => Some((EntityKind::Function, name)),
                "ns" | "def" => Some((EntityKind::Module, name)),
                _ => None,
            }
        }
        "elixir" if kind == "call" => {
            let mut items = children(node).into_iter();
            let head = items.next().map(|n| text(n, source).trim())?;
            let name = items.next().map(|n| text(n, source).trim().to_string())?;
            match head {
                "defmodule" => Some((EntityKind::Module, name)),
                "def" | "defp" | "defmacro" => Some((EntityKind::Function, name)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn cobol_program_name(node: Node<'_>, source: &str) -> String {
    let mut stack = vec![node];
    while let Some(current) = stack.pop() {
        if current.kind() == "program_name" {
            let name = text(current, source).trim();
            if !name.is_empty() {
                return name.to_string();
            }
        }
        stack.extend(children(current));
    }
    let text = text(node, source);
    if let Some(index) = text.to_ascii_uppercase().find("PROGRAM-ID.") {
        let after = &text[index + "PROGRAM-ID.".len()..];
        if let Some(name) = after.split_whitespace().next() {
            let name = name.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    "program".to_string()
}

fn selector(node: Node<'_>, source: &str) -> String {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "selectors" || child.kind() == "selector" {
            return text(child, source).trim().to_string();
        }
    }
    text(node, source)
        .split('{')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Case {
        language: &'static str,
        extension: &'static str,
        source: &'static str,
    }

    fn cases() -> Vec<Case> {
        vec![
            Case {
                language: "ruby",
                extension: "rb",
                source: "class User\n  def save\n    db.write\n  end\nend\n",
            },
            Case {
                language: "swift",
                extension: "swift",
                source: "class User { func save() { db.write() } }\n",
            },
            Case {
                language: "c",
                extension: "c",
                source: "struct User { int id; };\nint save(int id) { return id; }\n",
            },
            Case {
                language: "cpp",
                extension: "cpp",
                source: "class User { public: void save() {} };\n",
            },
            Case {
                language: "scala",
                extension: "scala",
                source: "class User { def save(): Unit = { db.write() } }\n",
            },
            Case {
                language: "groovy",
                extension: "groovy",
                source: "class User { def save() { db.write() } }\n",
            },
            Case {
                language: "lua",
                extension: "lua",
                source: "function save(id)\n  return id\nend\n",
            },
            Case {
                language: "elixir",
                extension: "ex",
                source: "defmodule User do\n  def save(id), do: id\nend\n",
            },
            Case {
                language: "haskell",
                extension: "hs",
                source: "module User where\nsave :: Int -> Int\nsave x = x\n",
            },
            Case {
                language: "ocaml",
                extension: "ml",
                source: "let save x = x\n",
            },
            Case {
                language: "julia",
                extension: "jl",
                source: "function save(x)\n  x\nend\n",
            },
            Case {
                language: "bash",
                extension: "sh",
                source: "save() {\n  echo hi\n}\n",
            },
            Case {
                language: "css",
                extension: "css",
                source: ".user { color: red; }\n",
            },
            Case {
                language: "dockerfile",
                extension: "dockerfile",
                source: "FROM alpine\nRUN echo hi\n",
            },
            Case {
                language: "hcl",
                extension: "hcl",
                source: "resource \"user\" \"main\" {\n  name = \"x\"\n}\n",
            },
            Case {
                language: "toml",
                extension: "toml",
                source: "[user]\nname = \"x\"\n",
            },
            Case {
                language: "yaml",
                extension: "yaml",
                source: "user:\n  name: x\n",
            },
            Case {
                language: "solidity",
                extension: "sol",
                source: "contract User { function save() public {} }\n",
            },
            Case {
                language: "verilog",
                extension: "v",
                source: "module user;\nfunction save;\nendfunction\nendmodule\n",
            },
            Case {
                language: "tcl",
                extension: "tcl",
                source: "proc save {id} { return $id }\n",
            },
            Case {
                language: "clojure",
                extension: "clj",
                source: "(defn save [x] x)\n",
            },
            Case {
                language: "elm",
                extension: "elm",
                source: "module User exposing (save)\nsave x = x\n",
            },
            Case {
                language: "erlang",
                extension: "erl",
                source: "-module(user).\nsave(X) -> X.\n",
            },
            Case {
                language: "objc",
                extension: "m",
                source: "@interface User : NSObject\n- (void)save;\n@end\n",
            },
        ]
    }

    #[test]
    fn every_tier2_language_parses_and_finds_something() {
        let parsers = parsers();
        for case in cases() {
            let parser = parsers
                .iter()
                .find(|p| p.language() == case.language)
                .unwrap_or_else(|| panic!("missing parser {}", case.language));
            let path = std::path::Path::new(case.extension);
            let parsed = parser
                .parse(path, case.source)
                .unwrap_or_else(|e| panic!("{} parse: {}", case.language, e.message));
            assert!(
                !parsed.entities.is_empty()
                    || !parsed.imports.is_empty()
                    || !parsed.calls.is_empty(),
                "{} found nothing in its sample",
                case.language
            );
        }
    }

    #[test]
    fn extensions_are_unique() {
        let parsers = parsers();
        let mut seen = std::collections::HashSet::new();
        for parser in &parsers {
            for ext in parser.extensions() {
                assert!(seen.insert(*ext), "duplicate extension {ext}");
            }
        }
    }
}

#[cfg(test)]
mod robustness {
    use super::*;

    #[test]
    fn malformed_input_does_not_panic() {
        for parser in parsers() {
            let _ = parser.parse(Path::new("broken"), "!!! ??? {{{ ]]]");
        }
    }
}
