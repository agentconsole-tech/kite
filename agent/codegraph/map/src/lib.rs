//! # codegraph-map
//!
//! Project Kite's code graph into the Map's [`agent_map::RepoMap`] shape:
//! one service node per repository, routes from function props, stores/vendors
//! from imports, and cross-repo edges where an import names another repo.
//!
//! The projection is deterministic and contains anchors only — no source bodies.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use agent_map::{
    Anchor, EdgeEvidence, MapEdge, MapNode, NodeKind, RepoMap as AgentRepoMap, Route, MAP_VERSION,
};
use codegraph_core::{EdgeKind, Node, NodeKind as CgNodeKind, NodeQuery};
use codegraph_store::{RepoInfo, SqliteStore};

#[derive(Debug, Clone, Copy)]
struct Integration {
    id: &'static str,
    label: &'static str,
    kind: NodeKind,
    modules: &'static [&'static str],
}

const INTEGRATIONS: &[Integration] = &[
    Integration {
        id: "store:postgres",
        label: "Postgres",
        kind: NodeKind::Store,
        modules: &[
            "pg",
            "postgres",
            "@neondatabase/serverless",
            "psycopg",
            "psycopg2",
            "asyncpg",
        ],
    },
    Integration {
        id: "store:supabase",
        label: "Supabase",
        kind: NodeKind::Store,
        modules: &["@supabase/supabase-js", "@supabase/ssr", "supabase"],
    },
    Integration {
        id: "store:mongodb",
        label: "MongoDB",
        kind: NodeKind::Store,
        modules: &["mongodb", "mongoose", "pymongo", "motor"],
    },
    Integration {
        id: "store:redis",
        label: "Redis",
        kind: NodeKind::Store,
        modules: &["redis", "ioredis"],
    },
    Integration {
        id: "vendor:stripe",
        label: "Stripe",
        kind: NodeKind::Vendor,
        modules: &["stripe", "@stripe/stripe-js"],
    },
];

/// Project one indexed repository into Kite's Map shape.
pub fn project_repo(
    store: &SqliteStore,
    org_id: &str,
    root: &Path,
) -> Result<AgentRepoMap, String> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let root_text = root.to_string_lossy().to_string();
    let label = store
        .repo_label(org_id, &root_text)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("{root_text} is not indexed"))?;
    let repos = store.repos(org_id).map_err(|e| e.to_string())?;
    let info = repos
        .iter()
        .find(|repo| repo.label == label)
        .cloned()
        .unwrap_or(RepoInfo {
            label: label.clone(),
            root: root_text,
            language: None,
            truncated: false,
            files_seen: 0,
            files_parsed: 0,
            files_skipped: 0,
            errors: 0,
        });
    let nodes = store
        .find_nodes(
            org_id,
            &NodeQuery {
                repo: Some(label.clone()),
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
    let ids: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let edges = store.edges(org_id).map_err(|e| e.to_string())?;

    let service_id = format!("service:{label}");
    let service_label = root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&label)
        .to_string();
    let tech = info
        .language
        .clone()
        .unwrap_or_else(|| dominant_language(&nodes));
    let mut map_nodes: BTreeMap<String, MapNode> = BTreeMap::new();
    map_nodes.insert(
        service_id.clone(),
        MapNode {
            id: service_id.clone(),
            kind: NodeKind::Service,
            label: service_label.clone(),
            tech: tech.clone(),
            path: ".".to_string(),
            anchors: first_file_anchor(&nodes),
            routes: routes(&nodes),
            x: 0,
            y: 0,
        },
    );

    let mut map_edges: Vec<MapEdge> = Vec::new();
    let mut cross: HashMap<String, Anchor> = HashMap::new();
    // Imports that don't name a repo but resolve to another repo's namespace/folder.
    let mut prefixes: HashMap<String, Option<String>> = HashMap::new();
    for edge in &edges {
        if !ids.contains(edge.from.as_str()) {
            continue;
        }
        let Some(source) = nodes.iter().find(|n| n.id == edge.from) else {
            continue;
        };
        let Some(target) = store.node(org_id, &edge.to).map_err(|e| e.to_string())? else {
            continue;
        };
        if edge.kind == EdgeKind::Imports {
            if let Some(integration) = module_integration(&target.name) {
                let anchor = Anchor {
                    file: source.path.clone(),
                    line: source.line_start,
                };
                map_nodes
                    .entry(integration.id.to_string())
                    .or_insert_with(|| MapNode {
                        id: integration.id.to_string(),
                        kind: integration.kind,
                        label: integration.label.to_string(),
                        tech: integration.label.to_string(),
                        path: String::new(),
                        anchors: vec![anchor.clone()],
                        routes: Vec::new(),
                        x: if integration.kind == NodeKind::Store {
                            320
                        } else {
                            640
                        },
                        y: 0,
                    });
                map_edges.push(MapEdge {
                    from: service_id.clone(),
                    to: integration.id.to_string(),
                    evidence: EdgeEvidence::Imported,
                    anchor,
                });
            }
            let other = other_repo(&repos, &target.name, &label)
                .map(|repo| repo.label.clone())
                .or_else(|| {
                    let top = top_segment(&target.name)?;
                    if let Some(cached) = prefixes.get(top) {
                        return cached.clone();
                    }
                    let found = store.repos_with_prefix(org_id, top).ok().and_then(|repos| {
                        repos
                            .into_iter()
                            .find(|repo| repo != &label && repo != "external")
                    });
                    prefixes.insert(top.to_string(), found.clone());
                    found
                });
            if let Some(other) = other {
                let anchor = Anchor {
                    file: source.path.clone(),
                    line: source.line_start,
                };
                cross.entry(format!("service:{other}")).or_insert(anchor);
            }
        }
        if target.repo != label && target.repo != "external" {
            let anchor = Anchor {
                file: source.path.clone(),
                line: source.line_start,
            };
            cross
                .entry(format!("service:{}", target.repo))
                .or_insert(anchor);
        }
    }

    for (to, anchor) in cross {
        if to != service_id {
            map_edges.push(MapEdge {
                from: service_id.clone(),
                to,
                evidence: EdgeEvidence::Imported,
                anchor,
            });
        }
    }

    // Deterministic layout: services in the first column, stores next, vendors last.
    let mut by_column: BTreeMap<i32, i32> = BTreeMap::new();
    for node in map_nodes.values_mut() {
        let y = by_column.entry(node.x).or_insert(0);
        node.y = *y;
        *y += 100;
    }
    let mut nodes: Vec<MapNode> = map_nodes.into_values().collect();
    nodes.sort_by(|a, b| a.id.cmp(&b.id));
    map_edges.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.to.cmp(&b.to)));
    map_edges.dedup_by(|a, b| a.from == b.from && a.to == b.to);

    Ok(AgentRepoMap {
        version: MAP_VERSION,
        repo_name: label,
        nodes,
        edges: map_edges,
        truncated: info.truncated,
    })
}

fn dominant_language(nodes: &[Node]) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for node in nodes {
        if let Some(language) = &node.language {
            *counts.entry(language.as_str()).or_insert(0) += 1;
        }
    }
    counts
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map(|(language, _)| language.to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

fn first_file_anchor(nodes: &[Node]) -> Vec<Anchor> {
    nodes
        .iter()
        .find(|node| node.kind == CgNodeKind::File)
        .map(|node| {
            vec![Anchor {
                file: node.path.clone(),
                line: 1,
            }]
        })
        .unwrap_or_default()
}

fn routes(nodes: &[Node]) -> Vec<Route> {
    let mut out: Vec<Route> = nodes
        .iter()
        .filter(|node| node.kind == CgNodeKind::Function)
        .filter_map(|node| {
            let path = node.props.get("route")?.as_str()?;
            let method = node
                .props
                .get("http_method")
                .and_then(|value| value.as_str())
                .unwrap_or("ANY");
            Some(Route {
                method: method.to_string(),
                path: path.to_string(),
                anchor: Anchor {
                    file: node.path.clone(),
                    line: node.line_start,
                },
            })
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

fn module_integration(module: &str) -> Option<Integration> {
    let normalized = module.trim_matches(['"', '\'']);
    INTEGRATIONS.iter().copied().find(|integration| {
        integration.modules.iter().any(|candidate| {
            normalized == *candidate
                || normalized.ends_with(&format!("/{candidate}"))
                || normalized.ends_with(&format!(".{candidate}"))
        })
    })
}

/// Folder names that are too generic to identify a repository on their own.
const GENERIC_PREFIXES: &[&str] = &[
    "app",
    "apps",
    "api",
    "apis",
    "assets",
    "bin",
    "build",
    "client",
    "clients",
    "common",
    "components",
    "config",
    "constants",
    "core",
    "data",
    "docs",
    "helpers",
    "hooks",
    "lib",
    "libs",
    "models",
    "pages",
    "public",
    "scripts",
    "server",
    "servers",
    "services",
    "src",
    "static",
    "store",
    "stores",
    "styles",
    "test",
    "tests",
    "types",
    "utils",
    "views",
    "web",
    "www",
];

/// The first namespace component of an import that names at least two parts.
///
/// `Snape2_x.Core.Models` → `Snape2_x`; `../../Shared/Helpers` → `Shared`;
/// `"api"` or `constants/Helper` → `None` (a bare or generic folder is not a
/// repository namespace).
fn top_segment(module: &str) -> Option<&str> {
    let trimmed = module.trim().trim_matches(['"', '\'']);
    // A relative import (`./`, `../`) is resolved inside its own repo; the graph
    // keeps it as an external module, so it can't identify a sibling repo here.
    if trimmed.starts_with('.') {
        return None;
    }
    let normalized = trimmed.trim_start_matches(['.', '/']);
    let mut parts = normalized.split(['.', '/']).filter(|part| !part.is_empty());
    let first = parts.next()?;
    if parts.next().is_none() || first.len() < 3 {
        return None;
    }
    let lower = first.to_ascii_lowercase();
    if GENERIC_PREFIXES.contains(&lower.as_str()) {
        return None;
    }
    Some(first)
}

fn other_repo<'a>(repos: &'a [RepoInfo], module: &str, current: &str) -> Option<&'a RepoInfo> {
    let normalized = module
        .trim_matches(['"', '\''])
        .trim_start_matches("./")
        .trim_start_matches("../")
        .trim_end_matches('/');
    let needle = normalized
        .rsplit('/')
        .next()
        .unwrap_or(normalized)
        .to_ascii_lowercase();
    if needle.is_empty() {
        return None;
    }
    repos.iter().find(|repo| {
        if repo.label == current {
            return false;
        }
        let label = repo.label.to_ascii_lowercase();
        let base = Path::new(&repo.root)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        label == needle || base == needle || label.ends_with(&format!("__{needle}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integration_matching_is_module_based() {
        assert!(module_integration("pg").is_some());
        assert!(module_integration("@supabase/supabase-js").is_some());
        assert!(module_integration("stripe").is_some());
        assert!(module_integration("react").is_none());
    }

    #[test]
    fn namespace_prefixes_need_two_parts() {
        assert_eq!(top_segment("Snape2_x.Core.Models"), Some("Snape2_x"));
        assert_eq!(top_segment("Shared/Helpers"), Some("Shared"));
        assert_eq!(top_segment("../../Shared/Helpers"), None, "relative import");
        assert_eq!(top_segment("api"), None);
        assert_eq!(top_segment("constants/Helper"), None, "generic folder");
        assert_eq!(top_segment("a/b"), None, "too short to be a namespace");
    }

    #[test]
    fn other_repo_matches_basename_or_label() {
        let repos = vec![
            RepoInfo {
                label: "a".into(),
                root: "/tmp/a".into(),
                language: None,
                truncated: false,
                files_seen: 0,
                files_parsed: 0,
                files_skipped: 0,
                errors: 0,
            },
            RepoInfo {
                label: "bitbucket__nimbus".into(),
                root: "/tmp/bitbucket/nimbus".into(),
                language: None,
                truncated: false,
                files_seen: 0,
                files_parsed: 0,
                files_skipped: 0,
                errors: 0,
            },
        ];
        assert_eq!(other_repo(&repos, "b", "a"), None);
        assert_eq!(
            other_repo(&repos, "nimbus", "a").map(|r| r.label.as_str()),
            Some("bitbucket__nimbus")
        );
    }
}
