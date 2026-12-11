//! # agent-map
//!
//! The Map's engine (plan/v2 03-architecture §3.7): a **deterministic** repo scan
//! into nodes and edges with source anchors, written to the repository's state
//! folder (`<app data>/org/repos/<path>/map.json`, never the checkout). No model
//! is involved, so the same commit always gives byte-identical output.
//!
//! - **Files** come from `git ls-files` (tracked plus untracked, honouring ignore
//!   rules), or a walk that skips dependency and build folders outside git.
//! - **Services** come from manifests: Next.js and Express in `package.json`, FastAPI in
//!   `requirements.txt` or `pyproject.toml`. Routes are read from source, with anchors.
//! - **Stores and vendors** come from a table: Postgres, Supabase, MongoDB, Redis, Stripe
//!   so far. An edge is `Imported` when source imports it, `Declared` when only a manifest
//!   names it. A service also uses what its workspace packages use, however deep.
//! - **Test and example code doesn't count:** it doesn't run in production.
//!
//! File contents are read for matching only. Anchors hold a path and a line, never
//! the text, so a scan can't copy a secret into `map.json`.

/// Deterministic safety checks over a repo.
pub mod guard;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// Bumped when the file's meaning changes.
pub const MAP_VERSION: u32 = 1;
/// The map's file name inside a repository's state folder.
pub const MAP_FILE: &str = "map.json";
/// Files looked at in one scan. Past this the map says it's partial.
pub const MAX_FILES: usize = 20_000;
/// Larger files aren't read: they're almost never hand-written source.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
const NODE_W: i32 = 320;
const NODE_H: i32 = 110;
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    "dist",
    "build",
    ".next",
    "venv",
    ".venv",
    "__pycache__",
    "vendor",
    ".kite",
    ".turbo",
    "coverage",
];
/// Code here doesn't run in production, so it says nothing about the system.
const NOT_PRODUCT_DIRS: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "__fixtures__",
    "__mocks__",
    "fixtures",
    "e2e",
    "examples",
    "example",
    "stories",
    ".storybook",
];

/// What a node is, which also decides its column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    Service,
    Store,
    Vendor,
}

/// A place in the repo.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    pub file: String,
    pub line: usize,
}

/// One route a service serves.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    /// `GET`, `POST`… or `ANY` when the code decides at run time.
    pub method: String,
    pub path: String,
    pub anchor: Anchor,
}

/// A part of the system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapNode {
    /// Stable across scans: `service:apps/web`, `store:postgres`, `vendor:stripe`.
    pub id: String,
    pub kind: NodeKind,
    pub label: String,
    /// `Next.js`, `Express`, `FastAPI`, or the store or vendor's name.
    pub tech: String,
    /// The service's folder, `.` for the repo root. Empty for stores and vendors.
    pub path: String,
    /// Where this was found, for "show me".
    pub anchors: Vec<Anchor>,
    pub routes: Vec<Route>,
    pub x: i32,
    pub y: i32,
}

/// How sure an edge is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EdgeEvidence {
    /// Source code imports it.
    Imported,
    /// Only a manifest names it.
    Declared,
}

/// One part using another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapEdge {
    pub from: String,
    pub to: String,
    pub evidence: EdgeEvidence,
    pub anchor: Anchor,
}

/// A repo's map: what its `map.json` holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoMap {
    pub version: u32,
    pub repo_name: String,
    pub nodes: Vec<MapNode>,
    pub edges: Vec<MapEdge>,
    /// More than [`MAX_FILES`] files: the map may be missing parts.
    pub truncated: bool,
}

struct Integration {
    id: &'static str,
    label: &'static str,
    kind: NodeKind,
    npm: &'static [&'static str],
    py: &'static [&'static str],
}

const INTEGRATIONS: &[Integration] = &[
    Integration {
        id: "store:postgres",
        label: "Postgres",
        kind: NodeKind::Store,
        npm: &["pg", "postgres", "@neondatabase/serverless"],
        py: &["psycopg", "psycopg2", "psycopg2-binary", "asyncpg"],
    },
    Integration {
        id: "store:supabase",
        label: "Supabase",
        kind: NodeKind::Store,
        npm: &["@supabase/supabase-js", "@supabase/ssr"],
        py: &["supabase"],
    },
    Integration {
        id: "store:mongodb",
        label: "MongoDB",
        kind: NodeKind::Store,
        npm: &["mongodb", "mongoose"],
        py: &["pymongo", "motor"],
    },
    Integration {
        id: "store:redis",
        label: "Redis",
        kind: NodeKind::Store,
        npm: &["redis", "ioredis"],
        py: &["redis"],
    },
    Integration {
        id: "vendor:stripe",
        label: "Stripe",
        kind: NodeKind::Vendor,
        npm: &["stripe", "@stripe/stripe-js"],
        py: &["stripe"],
    },
];

/// The repo's files, relative, sorted. Tracked and untracked, without ignored
/// files or dependency and build folders. `bool` says the list was cut short.
pub fn repo_files(root: &Path) -> (Vec<String>, bool) {
    let listed = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "-co", "--exclude-standard"])
        .output()
        .ok()
        .filter(|o| o.status.success());
    let mut files: Vec<String> = match listed {
        Some(o) => String::from_utf8_lossy(&o.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        None => {
            let mut out = Vec::new();
            walk(root, root, &mut out);
            out
        }
    };
    files.retain(|f| {
        !f.split('/')
            .any(|seg| SKIP_DIRS.contains(&seg) || NOT_PRODUCT_DIRS.contains(&seg))
            && !is_test_file(f)
    });
    files.sort();
    files.dedup();
    let truncated = files.len() > MAX_FILES;
    files.truncate(MAX_FILES);
    (files, truncated)
}

fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        // Not following links: one could loop, or lead out of the repo.
        let Ok(t) = e.file_type() else { continue };
        if t.is_symlink() {
            continue;
        }
        let p = e.path();
        if t.is_dir() {
            if !SKIP_DIRS.contains(&e.file_name().to_string_lossy().as_ref()) {
                walk(&p, root, out);
            }
        } else if out.len() <= MAX_FILES {
            if let Ok(rel) = p.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

fn is_test_file(f: &str) -> bool {
    let base = base_of(f);
    [".test.", ".spec.", ".stories."]
        .iter()
        .any(|m| base.contains(m))
        || (base.starts_with("test_") && base.ends_with(".py"))
        || base.ends_with("_test.py")
        || base == "conftest.py"
}

pub(crate) fn read(root: &Path, rel: &str) -> Option<String> {
    let path = root.join(rel);
    // A link in a repo could point anywhere; the map only reads the repo's own files.
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn dir_of(rel: &str) -> &str {
    rel.rsplit_once('/').map_or(".", |(d, _)| d)
}

fn base_of(rel: &str) -> &str {
    rel.rsplit_once('/').map_or(rel, |(_, b)| b)
}

/// 1-based line of a byte offset.
pub(crate) fn line_at(text: &str, offset: usize) -> usize {
    text[..offset].bytes().filter(|b| *b == b'\n').count() + 1
}

fn first_line_with(text: &str, needle: &str) -> usize {
    text.find(needle).map_or(1, |i| line_at(text, i))
}

pub(crate) fn is_js(f: &str) -> bool {
    [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"]
        .iter()
        .any(|e| f.ends_with(e))
        && !f.ends_with(".d.ts")
}

/// Normalized Python requirement names in a manifest.
fn py_requirements(file: &str, text: &str) -> Vec<(String, usize)> {
    static NAME: OnceLock<Regex> = OnceLock::new();
    let name = NAME.get_or_init(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*").expect("valid"));
    let mut out = Vec::new();
    if file.ends_with(".txt") {
        for (i, l) in text.lines().enumerate() {
            if let Some(m) = name.find(l.trim()) {
                out.push((m.as_str().to_lowercase().replace('_', "-"), i + 1));
            }
        }
    } else {
        // pyproject: quoted PEP 508 strings, or `name = "1.0"` under poetry's tables.
        static DEP: OnceLock<Regex> = OnceLock::new();
        let dep = DEP.get_or_init(|| Regex::new(r#"(?m)(?:"([A-Za-z0-9][A-Za-z0-9._-]*)[^"\n]*"\s*,?\s*$|^([A-Za-z0-9][A-Za-z0-9._-]*)\s*=\s*["{])"#).expect("valid"));
        for c in dep.captures_iter(text) {
            if let Some(m) = c.get(1).or_else(|| c.get(2)) {
                out.push((
                    m.as_str().to_lowercase().replace('_', "-"),
                    line_at(text, m.start()),
                ));
            }
        }
    }
    out
}

struct Service {
    dir: String,
    label: String,
    tech: &'static str,
    manifest: Anchor,
}

/// Next's URL for a file under `app/` or `pages/api/`: route groups disappear, and `[id]` becomes `:id`.
fn next_url(segments: &[&str]) -> String {
    let parts: Vec<String> = segments
        .iter()
        .filter(|s| !(s.starts_with('(') && s.ends_with(')')))
        .map(
            |s| match s.strip_prefix("[...").or_else(|| s.strip_prefix("[[...")) {
                Some(r) => format!("*{}", r.trim_end_matches(']')),
                None => match s.strip_prefix('[') {
                    Some(r) => format!(":{}", r.trim_end_matches(']')),
                    None => s.to_string(),
                },
            },
        )
        .collect();
    format!("/{}", parts.join("/"))
}

const HTTP_METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

fn next_routes(rel: &str, text: &str) -> Vec<Route> {
    static EXPORT: OnceLock<Regex> = OnceLock::new();
    let export = EXPORT.get_or_init(|| Regex::new(r"(?m)^\s*export\s+(?:async\s+)?(?:function|const)\s+(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)\b").expect("valid"));
    let segs: Vec<&str> = rel.split('/').collect();
    let start = usize::from(segs.first() == Some(&"src"));
    // Only the extension goes: `[...nextauth].ts` keeps its dots.
    let stem = base_of(rel)
        .rsplit_once('.')
        .map_or(base_of(rel), |(b, _)| b);
    let mut out = Vec::new();
    if segs.get(start) == Some(&"app") && stem == "route" {
        let url = next_url(&segs[start + 1..segs.len() - 1]);
        for c in export.captures_iter(text) {
            let Some(m) = c.get(1) else { continue };
            out.push(Route {
                method: m.as_str().to_string(),
                path: url.clone(),
                anchor: Anchor {
                    file: rel.to_string(),
                    line: line_at(text, m.start()),
                },
            });
        }
        // `export { handler as GET, POST }`, the way NextAuth's guide writes it.
        static LIST: OnceLock<Regex> = OnceLock::new();
        let list = LIST.get_or_init(|| Regex::new(r"export\s*\{([^}]*)\}").expect("valid"));
        for c in list.captures_iter(text) {
            let Some(body) = c.get(1) else { continue };
            for item in body.as_str().split(',') {
                let method = item.rsplit(" as ").next().unwrap_or("").trim();
                if HTTP_METHODS.contains(&method) {
                    out.push(Route {
                        method: method.to_string(),
                        path: url.clone(),
                        anchor: Anchor {
                            file: rel.to_string(),
                            line: line_at(text, body.start()),
                        },
                    });
                }
            }
        }
    } else if segs.get(start) == Some(&"pages") && segs.get(start + 1) == Some(&"api") {
        let mut parts: Vec<&str> = segs[start + 1..segs.len() - 1].to_vec();
        if stem != "index" {
            parts.push(stem);
        }
        out.push(Route {
            method: "ANY".into(),
            path: next_url(&parts),
            anchor: Anchor {
                file: rel.to_string(),
                line: 1,
            },
        });
    }
    out
}

/// Names this file binds to an Express app or router, like `notes` in
/// `export const notes = Router()`. Other objects have `.get` and `.post` too (`axios`,
/// `client`), so a call only counts as a route on a name known to be one.
fn router_names(text: &str) -> Vec<&str> {
    static BIND: OnceLock<Regex> = OnceLock::new();
    let bind = BIND.get_or_init(|| Regex::new(r"\b(?:const|let|var)\s+(\w+)\s*(?::\s*[\w.<>]+\s*)?=\s*(?:express\.Router|Router|express|fastify|Fastify)\(").expect("valid"));
    bind.captures_iter(text)
        .filter_map(|c| c.get(1))
        .map(|m| m.as_str())
        .collect()
}

fn is_router_name(name: &str, bound: &[&str]) -> bool {
    matches!(name, "app" | "server" | "router") || name.ends_with("Router") || bound.contains(&name)
}

/// Routes in `route('/x').get(h).post(h)` chains, whichever object starts them.
fn chained_routes(rel: &str, text: &str) -> Vec<Route> {
    static ROUTE: OnceLock<Regex> = OnceLock::new();
    static LINK: OnceLock<Regex> = OnceLock::new();
    let route = ROUTE.get_or_init(|| {
        Regex::new(r#"(?m)^[^/\n]*?\.route\(\s*["'`]([^"'`]+)["'`]\s*\)"#).expect("valid")
    });
    let link =
        LINK.get_or_init(|| Regex::new(r"^\s*\.(get|post|put|patch|delete|all)\(").expect("valid"));
    let mut out = Vec::new();
    for c in route.captures_iter(text) {
        let (Some(whole), Some(path)) = (c.get(0), c.get(1)) else {
            continue;
        };
        let mut at = whole.end();
        while let Some(m) = link.captures(&text[at..]) {
            let (Some(open), Some(verb)) = (m.get(0), m.get(1)) else {
                break;
            };
            let method = if verb.as_str() == "all" {
                "ANY".to_string()
            } else {
                verb.as_str().to_uppercase()
            };
            out.push(Route {
                method,
                path: path.as_str().to_string(),
                anchor: Anchor {
                    file: rel.to_string(),
                    line: line_at(text, at + verb.start()),
                },
            });
            // Past this call's arguments, to the next link in the chain.
            let mut depth = 1;
            let mut end = at + open.end();
            for (i, b) in text[end..].bytes().enumerate() {
                match b {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    end += i + 1;
                    break;
                }
            }
            if depth != 0 {
                break;
            }
            at = end;
        }
    }
    out
}

fn code_routes(rel: &str, text: &str, python: bool) -> Vec<Route> {
    static JS: OnceLock<Regex> = OnceLock::new();
    static PY: OnceLock<Regex> = OnceLock::new();
    let re = if python {
        PY.get_or_init(|| {
            Regex::new(r#"(?m)^\s*@(\w+)\.(get|post|put|patch|delete)\(\s*f?["']([^"']+)"#)
                .expect("valid")
        })
    } else {
        JS.get_or_init(|| {
            Regex::new(
                r#"(?m)^[^/\n]*?\b(\w+)\.(get|post|put|patch|delete|all)\(\s*["'`]([^"'`]+)"#,
            )
            .expect("valid")
        })
    };
    let bound = if python {
        Vec::new()
    } else {
        router_names(text)
    };
    let mut out: Vec<Route> = re
        .captures_iter(text)
        .filter_map(|c| {
            let (name, m, p) = (c.get(1)?, c.get(2)?, c.get(3)?);
            if !python && !is_router_name(name.as_str(), &bound) {
                return None;
            }
            let method = if m.as_str() == "all" {
                "ANY".to_string()
            } else {
                m.as_str().to_uppercase()
            };
            Some(Route {
                method,
                path: p.as_str().to_string(),
                anchor: Anchor {
                    file: rel.to_string(),
                    line: line_at(text, m.start()),
                },
            })
        })
        .collect();
    if !python {
        out.extend(chained_routes(rel, text));
    }
    out
}

/// The line importing `pkg` (or a subpath of it), if `text` does.
fn import_line(text: &str, pkg: &str, python: bool) -> Option<usize> {
    // Compiling a pattern is slow and most files never mention the package.
    let module = if python {
        pkg.replace('-', "_")
    } else {
        pkg.to_string()
    };
    if !text.contains(&module) {
        return None;
    }
    let esc = regex::escape(pkg);
    let pattern = if python {
        format!(r"(?m)^\s*(?:import|from)\s+{}\b", esc.replace('-', "_"))
    } else {
        format!(r#"(?:from\s+|require\(\s*|import\(\s*|import\s+)["']{esc}(?:/[^"']*)?["']"#)
    };
    Regex::new(&pattern)
        .ok()?
        .find(text)
        .map(|m| line_at(text, m.start()))
}

/// Where a workspace package this service depends on, directly or not, imports
/// `id`. Walks in name order, and each package once, so cycles end and results repeat.
fn workspace_import(
    start: &str,
    id: &str,
    dirs: &BTreeMap<String, String>,
    deps: &BTreeMap<String, Vec<String>>,
    imports: &[(String, &'static str, Anchor)],
) -> Option<Anchor> {
    let mut seen = vec![start.to_string()];
    let mut queue = vec![start.to_string()];
    while let Some(dir) = queue.pop() {
        let mut names = deps.get(&dir).cloned().unwrap_or_default();
        names.sort();
        for name in names {
            let Some(d) = dirs.get(&name) else { continue };
            if seen.contains(d) {
                continue;
            }
            seen.push(d.clone());
            let inside = |f: &str| d == "." || f.starts_with(&format!("{d}/"));
            if let Some((_, _, a)) = imports.iter().find(|(f, i, _)| *i == id && inside(f)) {
                return Some(a.clone());
            }
            queue.push(d.clone());
        }
    }
    None
}

/// Scan a repo. Deterministic for the same files.
pub fn scan(root: &Path) -> Result<RepoMap, String> {
    if !root.is_dir() {
        return Err(format!("{} isn't a folder", root.display()));
    }
    let repo_name = root
        .canonicalize()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| "repo".into());
    let (files, truncated) = repo_files(root);

    // Manifests: which services exist, and who declares which integration where.
    let mut services: Vec<Service> = Vec::new();
    let mut declared: BTreeMap<(String, &'static str), Anchor> = BTreeMap::new();
    let mut declared_anywhere: BTreeMap<&'static str, Anchor> = BTreeMap::new();
    // Workspace packages: name → folder, and folder → the names it depends on.
    let mut package_dirs: BTreeMap<String, String> = BTreeMap::new();
    let mut package_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut declare = |dir: &str, id: &'static str, a: Anchor| {
        declared_anywhere.entry(id).or_insert_with(|| a.clone());
        declared.entry((dir.to_string(), id)).or_insert(a);
    };
    for f in &files {
        let dir = dir_of(f);
        let default_label = if dir == "." {
            repo_name.clone()
        } else {
            base_of(dir).to_string()
        };
        match base_of(f) {
            "package.json" => {
                let Some(text) = read(root, f) else { continue };
                let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&text) else {
                    continue;
                };
                let has = |name: &str| {
                    ["dependencies", "devDependencies"]
                        .iter()
                        .any(|k| pkg.get(k).and_then(|d| d.get(name)).is_some())
                };
                if let Some(n) = pkg.get("name").and_then(|n| n.as_str()) {
                    package_dirs.insert(n.to_string(), dir.to_string());
                }
                let deps = ["dependencies", "devDependencies"]
                    .iter()
                    .filter_map(|k| pkg.get(k)?.as_object())
                    .flat_map(|o| o.keys().cloned())
                    .collect();
                package_deps.insert(dir.to_string(), deps);
                let label = pkg
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or(&default_label)
                    .to_string();
                let manifest = |needle: &str| Anchor {
                    file: f.clone(),
                    line: first_line_with(&text, &format!("\"{needle}\"")),
                };
                for (dep, tech) in [("next", "Next.js"), ("express", "Express")] {
                    if has(dep) {
                        services.push(Service {
                            dir: dir.to_string(),
                            label: label.clone(),
                            tech,
                            manifest: manifest(dep),
                        });
                        break;
                    }
                }
                for i in INTEGRATIONS {
                    if let Some(n) = i.npm.iter().find(|n| has(n)) {
                        declare(dir, i.id, manifest(n));
                    }
                }
            }
            "requirements.txt" | "pyproject.toml" => {
                let Some(text) = read(root, f) else { continue };
                let reqs = py_requirements(f, &text);
                if let Some((_, line)) = reqs.iter().find(|(n, _)| n == "fastapi") {
                    if !services.iter().any(|s| s.dir == dir && s.tech == "FastAPI") {
                        services.push(Service {
                            dir: dir.to_string(),
                            label: default_label.clone(),
                            tech: "FastAPI",
                            manifest: Anchor {
                                file: f.clone(),
                                line: *line,
                            },
                        });
                    }
                }
                for i in INTEGRATIONS {
                    if let Some((_, line)) = reqs.iter().find(|(n, _)| i.py.contains(&n.as_str())) {
                        declare(
                            dir,
                            i.id,
                            Anchor {
                                file: f.clone(),
                                line: *line,
                            },
                        );
                    }
                }
            }
            "schema.prisma" => {
                let text = read(root, f).unwrap_or_default();
                if text.contains("\"postgresql\"") {
                    declare(
                        dir,
                        "store:postgres",
                        Anchor {
                            file: f.clone(),
                            line: first_line_with(&text, "\"postgresql\""),
                        },
                    );
                }
            }
            _ => {}
        }
    }
    // A `supabase/` project folder means Supabase even with no client code here.
    if let Some(f) = files
        .iter()
        .find(|f| f.starts_with("supabase/migrations/") || *f == "supabase/config.toml")
    {
        declared_anywhere
            .entry("store:supabase")
            .or_insert_with(|| Anchor {
                file: f.clone(),
                line: 1,
            });
    }
    services.sort_by(|a, b| a.dir.cmp(&b.dir).then(a.tech.cmp(b.tech)));
    services.dedup_by(|a, b| a.dir == b.dir);

    // Each source file belongs to the deepest service folder holding it.
    let owner_of = |f: &str| -> Option<usize> {
        services
            .iter()
            .enumerate()
            .filter(|(_, s)| s.dir == "." || f.starts_with(&format!("{}/", s.dir)))
            .max_by_key(|(_, s)| if s.dir == "." { 0 } else { s.dir.len() })
            .map(|(i, _)| i)
    };
    let mut routes: Vec<Vec<Route>> = vec![Vec::new(); services.len()];
    let mut imports: BTreeMap<(usize, &'static str), Anchor> = BTreeMap::new();
    let mut imported_in: Vec<(String, &'static str, Anchor)> = Vec::new();
    let mut imported_anywhere: BTreeMap<&'static str, Anchor> = BTreeMap::new();
    for f in &files {
        let python = f.ends_with(".py");
        if !(python || is_js(f)) {
            continue;
        }
        let Some(text) = read(root, f) else { continue };
        let owner = owner_of(f);
        if let Some(i) = owner {
            let s = &services[i];
            let inner = if s.dir == "." {
                f.as_str()
            } else {
                &f[s.dir.len() + 1..]
            };
            match s.tech {
                "Next.js" if !python => {
                    routes[i].extend(next_routes(inner, &text).into_iter().map(|mut r| {
                        r.anchor.file = f.clone();
                        r
                    }))
                }
                "Express" if !python => routes[i].extend(code_routes(f, &text, false)),
                "FastAPI" if python => routes[i].extend(code_routes(f, &text, true)),
                _ => {}
            }
        }
        for integ in INTEGRATIONS {
            let pkgs = if python { integ.py } else { integ.npm };
            if let Some(line) = pkgs.iter().find_map(|p| import_line(&text, p, python)) {
                let a = Anchor {
                    file: f.clone(),
                    line,
                };
                imported_anywhere
                    .entry(integ.id)
                    .or_insert_with(|| a.clone());
                imported_in.push((f.clone(), integ.id, a.clone()));
                if let Some(i) = owner {
                    imports.entry((i, integ.id)).or_insert(a);
                }
            }
        }
    }

    let service_id = |s: &Service| {
        if s.dir == "." {
            "service:root".to_string()
        } else {
            format!("service:{}", s.dir)
        }
    };
    let mut nodes: Vec<MapNode> = services
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut r = std::mem::take(&mut routes[i]);
            r.sort();
            r.dedup();
            MapNode {
                id: service_id(s),
                kind: NodeKind::Service,
                label: s.label.clone(),
                tech: s.tech.to_string(),
                path: s.dir.clone(),
                anchors: vec![s.manifest.clone()],
                routes: r,
                x: 0,
                y: 0,
            }
        })
        .collect();
    let mut edges = Vec::new();
    for integ in INTEGRATIONS {
        let anchor = imported_anywhere
            .get(integ.id)
            .or_else(|| declared_anywhere.get(integ.id));
        let Some(anchor) = anchor else { continue };
        nodes.push(MapNode {
            id: integ.id.to_string(),
            kind: integ.kind,
            label: integ.label.to_string(),
            tech: integ.label.to_string(),
            path: String::new(),
            anchors: vec![anchor.clone()],
            routes: Vec::new(),
            x: 0,
            y: 0,
        });
        for (i, s) in services.iter().enumerate() {
            if let Some(a) = imports.get(&(i, integ.id)) {
                edges.push(MapEdge {
                    from: service_id(s),
                    to: integ.id.to_string(),
                    evidence: EdgeEvidence::Imported,
                    anchor: a.clone(),
                });
            } else if let Some(a) =
                workspace_import(&s.dir, integ.id, &package_dirs, &package_deps, &imported_in)
            {
                edges.push(MapEdge {
                    from: service_id(s),
                    to: integ.id.to_string(),
                    evidence: EdgeEvidence::Imported,
                    anchor: a,
                });
            } else if let Some(a) = declared
                .iter()
                .find(|((dir, id), _)| *id == integ.id && owner_of(&format!("{dir}/x")) == Some(i))
                .map(|(_, a)| a)
            {
                edges.push(MapEdge {
                    from: service_id(s),
                    to: integ.id.to_string(),
                    evidence: EdgeEvidence::Declared,
                    anchor: a.clone(),
                });
            }
        }
    }
    lay_out(&mut nodes);
    edges.sort_by(|a, b| (&a.from, &a.to).cmp(&(&b.from, &b.to)));
    Ok(RepoMap {
        version: MAP_VERSION,
        repo_name,
        nodes,
        edges,
        truncated,
    })
}

/// Services in the first column; stores, then vendors, stacked in the second,
/// rows by id: the same nodes always land in the same places. Every
/// dependency sits in the column right next to the services, so a line from a
/// service never runs through another box on its way. Older `map.json` files
/// were laid out with vendors in a third column; the Map re-lays them with this.
pub fn lay_out(nodes: &mut [MapNode]) {
    nodes.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));
    let mut services = 0;
    let mut deps = 0;
    for n in nodes.iter_mut() {
        let row = match n.kind {
            NodeKind::Service => &mut services,
            NodeKind::Store | NodeKind::Vendor => &mut deps,
        };
        n.x = if n.kind == NodeKind::Service { 0 } else { NODE_W };
        n.y = *row * NODE_H;
        *row += 1;
    }
}

/// Stable JSON: the same map always serializes to the same bytes.
pub fn to_json(map: &RepoMap) -> String {
    let mut text = serde_json::to_string_pretty(map).unwrap_or_default();
    text.push('\n');
    text
}

/// Write `map.json` into `dir` (the repository's state folder, outside the
/// checkout), replacing it whole. Refuses a `dir` that's a symbolic link, which
/// could lead somewhere else. Returns the path, and whether its content changed.
pub fn write_map(dir: &Path, map: &RepoMap) -> Result<(PathBuf, bool), String> {
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!(
            "{} is a symbolic link; Kite won't write through it",
            dir.display()
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(MAP_FILE);
    let text = to_json(map);
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Ok((path, false));
    }
    let tmp = dir.join(".map.json.tmp");
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok((path, true))
}

/// The commit a repo is on, or `None` outside git or before its first commit.
pub fn head_commit(root: &Path) -> Option<String> {
    let o = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// What's different between two scans of a repo.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapDiff {
    /// Node ids that are new.
    pub added_nodes: Vec<String>,
    /// Labels of parts that are gone.
    pub removed_nodes: Vec<String>,
    /// `(from label, to label)` of new connections.
    pub added_edges: Vec<(String, String)>,
    /// `(from label, to label)` of connections that are gone.
    pub removed_edges: Vec<(String, String)>,
    /// `(node id, "POST /pay")` of new routes.
    pub added_routes: Vec<(String, String)>,
    /// `(label, "POST /pay")` of routes that are gone.
    pub removed_routes: Vec<(String, String)>,
}

impl MapDiff {
    /// Nothing changed.
    pub fn is_empty(&self) -> bool {
        self.added_nodes.is_empty()
            && self.removed_nodes.is_empty()
            && self.added_edges.is_empty()
            && self.removed_edges.is_empty()
            && self.added_routes.is_empty()
            && self.removed_routes.is_empty()
    }
}

/// What changed from `old` to `new`. Compares ids and routes by method and path, so
/// code that only moved isn't a change.
pub fn diff(old: &RepoMap, new: &RepoMap) -> MapDiff {
    use std::collections::BTreeSet;
    let label = |id: &str| {
        new.nodes
            .iter()
            .chain(&old.nodes)
            .find(|n| n.id == id)
            .map_or_else(|| id.to_string(), |n| n.label.clone())
    };
    let edges = |m: &RepoMap| -> BTreeSet<(String, String)> {
        m.edges
            .iter()
            .map(|e| (e.from.clone(), e.to.clone()))
            .collect()
    };
    let routes = |n: &MapNode| -> BTreeSet<String> {
        n.routes
            .iter()
            .map(|r| format!("{} {}", r.method, r.path))
            .collect()
    };
    let mut d = MapDiff::default();
    for n in &new.nodes {
        match old.nodes.iter().find(|o| o.id == n.id) {
            None => d.added_nodes.push(n.id.clone()),
            Some(o) => {
                let (before, now) = (routes(o), routes(n));
                d.added_routes
                    .extend(now.difference(&before).map(|r| (n.id.clone(), r.clone())));
                d.removed_routes.extend(
                    before
                        .difference(&now)
                        .map(|r| (n.label.clone(), r.clone())),
                );
            }
        }
    }
    d.removed_nodes = old
        .nodes
        .iter()
        .filter(|o| !new.nodes.iter().any(|n| n.id == o.id))
        .map(|o| o.label.clone())
        .collect();
    let (before, now) = (edges(old), edges(new));
    d.added_edges = now
        .difference(&before)
        .map(|(a, b)| (label(a), label(b)))
        .collect();
    d.removed_edges = before
        .difference(&now)
        .map(|(a, b)| (label(a), label(b)))
        .collect();
    d
}
