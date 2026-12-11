//! # codegraph-parser
//!
//! The parser contract every language extractor implements. A parser reads one
//! file and returns entities, calls, imports and base types with source anchors.
//! It never touches the graph store, the filesystem walker or the UI.
//!
//! Behaviour reference: CodeGraph's `codegraph-parser-api` entity and
//! relationship model, rewritten for Kite. Kite keeps the shapes minimal until
//! CG3 freezes the full entity set.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// What a parsed entity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntityKind {
    /// A function, method or procedure.
    Function,
    /// A class, struct or type definition.
    Class,
    /// An interface, trait or protocol.
    Interface,
    /// A module, namespace or package.
    Module,
    /// A variable, constant or field.
    Variable,
    /// A type alias.
    Type,
}

/// One entity found in a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entity {
    /// What it is.
    pub kind: EntityKind,
    /// Display name.
    pub name: String,
    /// Qualified name inside the file (for example `User.save`).
    pub qualified: String,
    /// Parent qualified name, when nested.
    pub parent: Option<String>,
    /// First line (1-based).
    pub line_start: usize,
    /// Last line (1-based).
    pub line_end: usize,
    /// Signature, when the language gives one.
    pub signature: Option<String>,
    /// Visibility, when the language gives one.
    pub visibility: Option<String>,
    /// Decorators, attributes or annotations.
    pub attributes: Vec<String>,
}

/// One call site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Call {
    /// Qualified name of the enclosing function, when known.
    pub caller: Option<String>,
    /// Callee text as written, normalized to the last segment.
    pub callee: String,
    /// Line (1-based).
    pub line: usize,
}

/// One import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Import {
    /// Module or path as written.
    pub module: String,
    /// Line (1-based).
    pub line: usize,
}

/// Whether a base type is extended or implemented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BaseKind {
    /// A base class.
    Extends,
    /// An interface.
    Implements,
}

/// One base type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaseRef {
    /// The type that has the base.
    pub from: String,
    /// The base type name.
    pub to: String,
    /// Extends or implements.
    pub kind: BaseKind,
    /// Line (1-based).
    pub line: usize,
}

/// One HTTP route found on a function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    /// HTTP method, upper-case.
    pub method: String,
    /// Route path.
    pub path: String,
    /// Handler qualified name.
    pub handler: String,
    /// Line (1-based).
    pub line: usize,
}

/// One type reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeRef {
    /// Referrer qualified name, when known.
    pub from: Option<String>,
    /// Type name.
    pub name: String,
    /// Line (1-based).
    pub line: usize,
}

/// Everything one file contributed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedFile {
    /// Entities.
    pub entities: Vec<Entity>,
    /// Call sites.
    pub calls: Vec<Call>,
    /// Imports.
    pub imports: Vec<Import>,
    /// Base types.
    pub bases: Vec<BaseRef>,
    /// HTTP routes.
    pub routes: Vec<Route>,
    /// Type references.
    pub type_refs: Vec<TypeRef>,
}

/// A parse failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParseError {
    /// Human-readable reason.
    pub message: String,
}

impl ParseError {
    /// Build a parse error.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// A language extractor.
pub trait Parser: Send + Sync {
    /// Language label, for example `typescript`.
    fn language(&self) -> &'static str;

    /// File extensions without the dot.
    fn extensions(&self) -> &'static [&'static str];

    /// Parse one file. Anchors are 1-based lines.
    fn parse(&self, path: &Path, source: &str) -> Result<ParsedFile, ParseError>;
}
