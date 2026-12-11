//! The Map as the Board and agents see it (plan/v2 02-ux "Map", 03-architecture §3.7):
//! scans the org's repos with `agent-map`, keeps the results, and lays out one picture
//! of the Org and System layers with ownership. Rust places everything; the screen draws.
//!
//! A scan writes `map.json` into the repository's state folder
//! (`<app data>/org/repos/<path>/`), never the checkout, so the founder's working
//! tree stays clean. It only happens when the Board asks for a scan; if the file
//! can't be written, the scan still counts and the Board is told.
//!
//! **Drift:** once a repo has been scanned, a new commit rescans it by itself (no
//! file is written then: only a scan the Board asks for touches the state folder). The
//! Map shows what differs from the scan they last reviewed, until they mark it reviewed.
//! **⌘↵** turns selected parts into a task for their owner. **Build this** turns proposed
//! parts into a goal and a plan, with ghost nodes on the Map until it's built or rejected.
//!
//! Each scan also runs Guard (`agent_map::guard`) and records what changed. Tasks start
//! by themselves only where the owner's autonomy allows and up to a limit per scan
//! (`org_core::guard`), because each one spends money.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use agent_map::{MapEdge, MapNode, RepoMap};
use codegraph_index::IndexReport;
use codegraph_store::RepoInfo;
use org_core::flows::with_flows;
use org_core::guard::{
    auto_task, health, FindingSeverity, FindingStatus, Health, AUTO_TASKS_PER_SCAN,
};
use org_core::org_tree::{build_tree, OrgNode, TreeNode};
use org_core::plans::{lead_agent, MapChange};
use org_core::GoalLevel;
use org_core::{Actor, Agent, AgentStatus, Id, OrgError, Result, Task, Timestamp};
use org_store::findings::SeenFinding;
use org_store::tasks::{title_from_prompt, NewTask};
use org_store::work::NewGoal;
use serde::Serialize;
use serde_json::{json, Value};

use crate::{Engine, OrgEvent};

/// How wide and tall a node is drawn.
pub const CARD_W: i32 = 240;
/// See [`CARD_W`].
pub const CARD_H: i32 = 72;
const AGENT_COLUMN_X: i32 = -380;
const AGENT_ROW_H: i32 = 90;
const DEPTH_INDENT: i32 = 24;
const REPO_GAP: i32 = 70;
const GHOST_ROW: i32 = 110;

/// A system node with its owner and place in the picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewNode {
    /// Unique across repos.
    pub key: String,
    pub repo_path: String,
    #[serde(flatten)]
    pub node: MapNode,
    /// The kit icon it's drawn with (`org_core::icons`), from its label and tech.
    pub icon: Option<String>,
    /// That icon as SVG elements (`org_core::svg::fragment`), already placed
    /// on the card's left ([`ICON_SIZE`] px, vertically centred) in Map
    /// coordinates; empty when there is no icon.
    pub icon_svg: String,
    /// The card's second line, ready to show: tech when it differs from the
    /// name, "New", and open problems, joined with " · " (may be empty).
    pub caption: String,
    pub owner_agent_id: Option<Id>,
    /// Its ring.
    pub health: Health,
    pub open_findings: usize,
    /// Appeared since the Board's last review.
    pub is_new: bool,
    /// Routes added since the Board's last review.
    pub new_routes: usize,
}

/// A proposed part, drawn dashed until it's built or rejected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GhostView {
    pub key: String,
    pub repo_path: String,
    pub goal_id: Id,
    pub label: String,
    pub kind: String,
    pub x: i32,
    pub y: i32,
}

/// A proposed connection, by label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GhostEdgeView {
    pub repo_path: String,
    pub from: String,
    pub to: String,
}

/// What changed in a repo since the Board last reviewed it, in words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoDrift {
    pub repo_path: String,
    pub repo_name: String,
    pub lines: Vec<String>,
}

/// An edge between two [`ViewNode`] keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewEdge {
    pub from_key: String,
    pub to_key: String,
    #[serde(flatten)]
    pub edge: MapEdge,
}

/// A repo in the org and how its scan stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoStatus {
    pub path: String,
    pub name: String,
    pub scanned_at: Option<Timestamp>,
    /// The repo is big enough that the map may be missing parts.
    pub truncated: bool,
    /// Where its band starts vertically.
    pub y: i32,
}

/// An agent in the Org layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewAgent {
    pub id: Id,
    pub name: String,
    pub status: AgentStatus,
    pub manager_id: Option<Id>,
    pub x: i32,
    pub y: i32,
    /// The kit's agent icon as SVG elements, placed on the card's left like a system node's.
    pub icon_svg: String,
}

/// A flow placed on the Map. `from_key` is empty for one that only checks a part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewFlow {
    pub id: Id,
    pub name: String,
    pub kind: org_core::flows::FlowKind,
    pub status: org_core::flows::FlowStatus,
    pub from_key: String,
    pub to_key: String,
}

/// One picture of the company.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapView {
    pub repos: Vec<RepoStatus>,
    pub nodes: Vec<ViewNode>,
    pub edges: Vec<ViewEdge>,
    pub agents: Vec<ViewAgent>,
    pub ghosts: Vec<GhostView>,
    pub ghost_edges: Vec<GhostEdgeView>,
    pub drift: Vec<RepoDrift>,
    /// Flows placed on the picture, for the Flows layer.
    pub flows: Vec<ViewFlow>,
    pub card_w: i32,
    pub card_h: i32,
    /// The picture's size: the right and bottom edges of everything placed
    /// (cards, proposals, repo labels) plus a margin. The picture starts at 0, 0.
    pub width: i32,
    pub height: i32,
}

/// Room kept past the farthest card, so arrows and outlines aren't clipped.
const VIEW_MARGIN: i32 = 40;

impl MapView {
    /// Set [`MapView::width`] and [`MapView::height`] from what's placed.
    fn measure(&mut self) {
        let cards = self
            .nodes
            .iter()
            .map(|n| (n.node.x, n.node.y))
            .chain(self.agents.iter().map(|a| (a.x, a.y)))
            .chain(self.ghosts.iter().map(|g| (g.x, g.y)));
        let (mut w, mut h) = (0, 0);
        for (x, y) in cards {
            w = w.max(x + self.card_w);
            h = h.max(y + self.card_h);
        }
        for r in &self.repos {
            h = h.max(r.y + 24);
        }
        self.width = w + VIEW_MARGIN;
        self.height = h + VIEW_MARGIN;
    }
}

/// One repository inside a project's coverage row.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoIntel {
    pub label: String,
    pub root: String,
    pub language: Option<String>,
    pub files_seen: usize,
    pub files_parsed: usize,
    pub files_skipped: usize,
    pub errors: usize,
    pub nodes: usize,
    pub edges: usize,
    pub embedded: usize,
    pub embeddable: usize,
    pub truncated: bool,
    pub scanned_at: Option<Timestamp>,
    /// Nodes in the last Map snapshot.
    pub map_nodes: usize,
    /// Edges in the last Map snapshot.
    pub map_edges: usize,
    /// Routes in the last Map snapshot.
    pub map_routes: usize,
}

/// How far one project's code intelligence has got: mapped, parsed, embedded.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectIntel {
    /// Project id.
    pub project_id: Id,
    /// Project name.
    pub name: String,
    /// The folder it points at, if any.
    pub repo_path: Option<String>,
    /// The code graph is configured for this company.
    pub enabled: bool,
    /// Repositories in scope; at least one when a folder is set.
    pub repos_total: usize,
    /// Repositories the indexer has written.
    pub repos_indexed: usize,
    /// Repositories with a Map snapshot.
    pub repos_mapped: usize,
    pub files_seen: usize,
    pub files_parsed: usize,
    pub files_skipped: usize,
    pub errors: usize,
    pub nodes: usize,
    pub edges: usize,
    /// Symbols with a vector.
    pub embedded: usize,
    /// Functions/classes/interfaces that could be embedded.
    pub embeddable: usize,
    /// Repos with a Map scan.
    pub mapped_pct: u8,
    /// Parser-supported files that were parsed.
    pub parsed_pct: u8,
    /// Embeddable symbols with a vector.
    pub semantic_pct: u8,
    /// The average of the three tracks.
    pub overall_pct: u8,
    pub truncated: bool,
    /// Latest Map scan.
    pub scanned_at: Option<Timestamp>,
    /// Per-repository breakdown, sorted by label.
    pub repos: Vec<RepoIntel>,
}

/// Icon size on a Map card, in scene pixels.
pub const ICON_SIZE: i32 = 40;
/// The icon's inset from a card's left edge; the card's text starts after it.
pub const ICON_INSET: i32 = 14;

/// A card's icon elements at the card's left, vertically centred; none without an icon.
fn card_icon(slug: Option<&str>, x: i32, y: i32, id_prefix: &str) -> String {
    slug.map(|slug| {
        org_core::svg::fragment(&org_core::icons::elements(
            slug,
            f64::from(x + ICON_INSET),
            f64::from(y + (CARD_H - ICON_SIZE) / 2),
            f64::from(ICON_SIZE),
            id_prefix,
        ))
    })
    .unwrap_or_default()
}

/// A node's kit icon: its label and tech words first, else one per kind.
fn node_icon(node: &MapNode) -> Option<String> {
    let fallback = match node.kind {
        agent_map::NodeKind::Service => "server",
        agent_map::NodeKind::Store => "sql-database",
        agent_map::NodeKind::Vendor => "third-party-api",
    };
    org_core::icons::pick(&format!("{} {}", node.label, node.tech), fallback).map(str::to_string)
}

/// The card's second line: "New", the tech unless it only repeats the name
/// (stores and vendors are named after it), and open problems.
fn node_caption(node: &MapNode, is_new: bool, open: usize) -> String {
    let mut parts = Vec::new();
    if is_new {
        parts.push("New".to_string());
    }
    if !node.tech.is_empty() && !node.tech.eq_ignore_ascii_case(&node.label) {
        parts.push(node.tech.clone());
    }
    match open {
        0 => {}
        1 => parts.push("1 problem".into()),
        n => parts.push(format!("{n} problems")),
    }
    parts.join(" · ")
}

/// Whole-number percentage, rounded.
fn pct(part: usize, whole: usize) -> u8 {
    if whole == 0 {
        return 0;
    }
    ((part.min(whole) as f64 / whole as f64) * 100.0).round() as u8
}

fn canonical_path(path: &str) -> PathBuf {
    Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(path))
}

fn path_contains(root: &Path, path: &Path) -> bool {
    path == root || path.starts_with(root)
}

/// A configured folder plus its nested repositories, keeping the folder's spelling.
fn paths_under(folder: &str) -> Vec<String> {
    let found = codegraph_workspace::discover_repos(Path::new(folder));
    if found.is_empty() {
        return vec![folder.to_string()];
    }
    found
        .into_iter()
        .map(|repo| {
            if repo.is_root {
                folder.to_string()
            } else {
                Path::new(folder)
                    .join(&repo.relative)
                    .to_string_lossy()
                    .to_string()
            }
        })
        .collect()
}

/// What a scan did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub scanned: usize,
    /// Problems the Board should know, one per repo.
    pub problems: Vec<String>,
    pub new_red: usize,
    pub new_amber: usize,
    pub resolved: usize,
    /// Tasks this scan started by itself.
    pub tasks_started: usize,
    /// Would have started, but the per-scan limit was reached.
    pub tasks_held_back: usize,
    /// Repositories the code graph indexed.
    pub repos: Vec<String>,
    /// Files parsed into the graph.
    pub files: usize,
    /// Symbols added or updated by this scan.
    pub symbols: usize,
    /// Edges added or updated by this scan.
    pub edges: usize,
    /// Files by language.
    pub languages: BTreeMap<String, usize>,
}

fn drift_lines(d: &agent_map::MapDiff) -> Vec<String> {
    let mut out = Vec::new();
    if !d.added_nodes.is_empty() {
        out.push(format!(
            "{} new {}",
            d.added_nodes.len(),
            if d.added_nodes.len() == 1 {
                "part"
            } else {
                "parts"
            }
        ));
    }
    out.extend(d.removed_nodes.iter().map(|n| format!("{n} is gone")));
    out.extend(
        d.added_edges
            .iter()
            .map(|(a, b)| format!("{a} now uses {b}")),
    );
    out.extend(
        d.removed_edges
            .iter()
            .map(|(a, b)| format!("{a} no longer uses {b}")),
    );
    if !d.added_routes.is_empty() {
        out.push(format!(
            "{} new {}",
            d.added_routes.len(),
            if d.added_routes.len() == 1 {
                "route"
            } else {
                "routes"
            }
        ));
    }
    if !d.removed_routes.is_empty() {
        out.push(format!(
            "{} {} removed",
            d.removed_routes.len(),
            if d.removed_routes.len() == 1 {
                "route"
            } else {
                "routes"
            }
        ));
    }
    out
}

fn seen_finding(f: agent_map::guard::Finding) -> SeenFinding {
    SeenFinding {
        fingerprint: f.fingerprint,
        check: f.check,
        severity: match f.severity {
            agent_map::guard::Severity::Red => FindingSeverity::Red,
            agent_map::guard::Severity::Amber => FindingSeverity::Amber,
        },
        title: f.title,
        detail: f.detail,
        file: f.anchor.file,
        line: f.anchor.line as i64,
        node_id: f.node_id,
    }
}

fn graph_finding(f: crate::codegraph::GraphFinding) -> agent_map::guard::Finding {
    agent_map::guard::Finding {
        fingerprint: format!(
            "{}:{}:{}",
            f.check,
            f.file,
            f.node_id.as_deref().unwrap_or("")
        ),
        check: f.check,
        severity: if f.red {
            agent_map::guard::Severity::Red
        } else {
            agent_map::guard::Severity::Amber
        },
        title: f.title,
        detail: f.detail,
        anchor: agent_map::Anchor {
            file: f.file,
            line: f.line,
        },
        node_id: f.node_id,
    }
}

fn flatten(tree: &[TreeNode], depth: i32, manager: Option<&Id>, out: &mut Vec<ViewAgent>) {
    for t in tree {
        let y = out.len() as i32 * AGENT_ROW_H;
        let x = AGENT_COLUMN_X + depth * DEPTH_INDENT;
        out.push(ViewAgent {
            id: t.id.clone(),
            name: t.name.clone(),
            status: t.status,
            manager_id: manager.cloned(),
            x,
            y,
            icon_svg: card_icon(Some("ai-agent"), x, y, &format!("icon-agent-{}", t.id)),
        });
        flatten(&t.children, depth + 1, Some(&t.id), out);
    }
}

/// The old scanner: `agent-map` reads a folder itself.
fn scan_with_agent_map(
    root: &Path,
) -> std::result::Result<(RepoMap, Vec<agent_map::guard::Finding>, Option<String>), String> {
    let map = agent_map::scan(root)?;
    let found = agent_map::guard::check(root, &map);
    let head = agent_map::head_commit(root);
    Ok((map, found, head))
}

impl Engine {
    /// A transient system-map snapshot: the Map's nodes and usage edges as a
    /// diagram. The Map itself stays the generated, live picture; this is a copy
    /// the Board can inspect or annotate in the Canvas.
    pub fn map_spec(&self, org_id: &Id) -> Result<org_core::diagram::DiagramSpec> {
        use org_core::diagram::{DiagramSpec, EdgeSpec, Layout, NodeKind, NodeRef, NodeSpec, Verb};
        let view = self.map_view(org_id)?;
        if view.nodes.is_empty() {
            return Err(OrgError::invalid("Scan the Map first; there is nothing to snapshot"));
        }
        let mut key_to_id: HashMap<&str, String> = HashMap::new();
        for (i, node) in view.nodes.iter().take(60).enumerate() {
            key_to_id.insert(node.key.as_str(), format!("m{i}"));
        }
        let nodes: Vec<NodeSpec> = view
            .nodes
            .iter()
            .filter_map(|node| {
                let id = key_to_id.get(node.key.as_str())?.clone();
                Some(NodeSpec {
                    id,
                    label: node.node.label.chars().take(80).collect(),
                    kind: match node.node.kind {
                        agent_map::NodeKind::Service => NodeKind::Component,
                        agent_map::NodeKind::Store => NodeKind::Database,
                        agent_map::NodeKind::Vendor => NodeKind::External,
                    },
                    tech: (!node.node.tech.is_empty()).then(|| node.node.tech.chars().take(80).collect()),
                    target: Some(NodeRef {
                        kind: "mapNode".into(),
                        id: node.key.clone(),
                        label: Some(node.node.label.clone()),
                    }),
                    group: None,
                })
            })
            .collect();
        let edges: Vec<EdgeSpec> = view
            .edges
            .iter()
            .take(120)
            .filter_map(|edge| {
                Some(EdgeSpec {
                    from: key_to_id.get(edge.from_key.as_str())?.clone(),
                    to: key_to_id.get(edge.to_key.as_str())?.clone(),
                    verb: Verb::Calls,
                    label: Some("uses".into()),
                })
            })
            .collect();
        Ok(DiagramSpec {
            title: "System map".into(),
            layout: Layout::Lr,
            nodes,
            edges,
        })
    }


    /// The folders the org registered: its own repo and its projects' folders.
    fn org_roots(&self, org_id: &str) -> Result<Vec<String>> {
        let mut roots: BTreeSet<String> = self
            .store
            .projects(org_id)?
            .into_iter()
            .filter_map(|p| p.repo_path)
            .collect();
        roots.extend(self.store.org(org_id)?.repo_path);
        Ok(roots.into_iter().collect())
    }

    /// The folders this org works in: its repo, and its projects' own. A folder that
    /// is a git repository with nested repositories under it becomes one repo each
    /// (CG8: the Map draws every nested project, not just the umbrella).
    pub(crate) fn org_repos(&self, org_id: &str) -> Result<Vec<String>> {
        if let Some(cached) = self.repos_cache.lock().unwrap().get(org_id) {
            return Ok(cached.clone());
        }
        let mut repos: BTreeSet<String> = BTreeSet::new();
        for folder in self.org_roots(org_id)? {
            let found = codegraph_workspace::discover_repos(Path::new(&folder));
            if found.is_empty() {
                repos.insert(folder);
            } else {
                for repo in found {
                    // Keep the path the project was registered with (no canonicalization),
                    // so snapshots and owners keep matching the Board's input.
                    let path = if repo.is_root {
                        PathBuf::from(&folder)
                    } else {
                        Path::new(&folder).join(&repo.relative)
                    };
                    repos.insert(path.to_string_lossy().to_string());
                }
            }
        }
        let repos: Vec<String> = repos.into_iter().collect();
        self.repos_cache
            .lock()
            .unwrap()
            .insert(org_id.to_string(), repos.clone());
        Ok(repos)
    }

    /// Forget the cached repo list (a project was added, changed or archived).
    pub fn invalidate_repos(&self, org_id: &str) {
        self.repos_cache.lock().unwrap().remove(org_id);
    }

    /// How far each project's code intelligence has got: mapped, parsed, embedded.
    pub fn project_intel(&self, org_id: &Id) -> Result<Vec<ProjectIntel>> {
        let org = self.store.org(org_id)?;
        let projects = self.store.projects(org_id)?;
        let snapshots = self.store.map_snapshots(org_id)?;
        let snap_paths: Vec<PathBuf> = snapshots
            .iter()
            .map(|snapshot| canonical_path(&snapshot.repo_path))
            .collect();
        let repos: Vec<RepoInfo> = match &self.codegraph {
            Some(intel) => intel.repos(org_id).unwrap_or_default(),
            None => Vec::new(),
        };
        let enabled = self.codegraph.is_some();
        let mut out = Vec::new();
        for project in projects {
            let target = project.repo_path.clone().or_else(|| org.repo_path.clone());
            let scope = target.as_deref().map(canonical_path);
            let matching: Vec<&RepoInfo> = repos
                .iter()
                .filter(|repo| {
                    scope
                        .as_ref()
                        .is_some_and(|scope| path_contains(scope, &canonical_path(&repo.root)))
                })
                .collect();
            let mut files_seen = 0;
            let mut files_parsed = 0;
            let mut files_skipped = 0;
            let mut errors = 0;
            let mut nodes = 0;
            let mut edges = 0;
            let mut embedded = 0;
            let mut embeddable = 0;
            let mut repo_rows: Vec<RepoIntel> = Vec::new();
            for repo in &matching {
                let (seen, parsed) = if repo.files_seen == 0 {
                    let files = self
                        .codegraph
                        .as_ref()
                        .map(|intel| intel.repo_file_count(org_id, &repo.label))
                        .unwrap_or(0);
                    (files, files)
                } else {
                    (repo.files_seen, repo.files_parsed)
                };
                files_seen += seen;
                files_parsed += parsed;
                files_skipped += repo.files_skipped;
                errors += repo.errors;
                let mut row = RepoIntel {
                    label: repo.label.clone(),
                    root: repo.root.clone(),
                    language: repo.language.clone(),
                    files_seen: seen,
                    files_parsed: parsed,
                    files_skipped: repo.files_skipped,
                    errors: repo.errors,
                    nodes: 0,
                    edges: 0,
                    embedded: 0,
                    embeddable: 0,
                    truncated: repo.truncated,
                    scanned_at: None,
                    map_nodes: 0,
                    map_edges: 0,
                    map_routes: 0,
                };
                if let Some(intel) = &self.codegraph {
                    let (n, e) = intel.repo_counts(org_id, &repo.label);
                    row.nodes = n;
                    row.edges = e;
                    nodes += n;
                    edges += e;
                    let (v, total) = intel.embedding_coverage(org_id, &repo.label);
                    row.embedded = v;
                    row.embeddable = total;
                    embedded += v;
                    embeddable += total;
                }
                let root = canonical_path(&repo.root);
                if let Some(snapshot) = snapshots
                    .iter()
                    .find(|snapshot| canonical_path(&snapshot.repo_path) == root)
                {
                    row.scanned_at = Some(snapshot.scanned_at);
                    if let Ok(map) = serde_json::from_str::<RepoMap>(&snapshot.map) {
                        row.map_nodes = map.nodes.len();
                        row.map_edges = map.edges.len();
                        row.map_routes = map.nodes.iter().map(|node| node.routes.len()).sum();
                    }
                }
                repo_rows.push(row);
            }
            repo_rows.sort_by(|a, b| a.label.cmp(&b.label));
            let mapped = matching
                .iter()
                .filter(|repo| {
                    let root = canonical_path(&repo.root);
                    snap_paths.iter().any(|path| path == &root)
                })
                .count();
            let repos_total = matching.len().max(target.is_some() as usize);
            let scanned_at = snapshots
                .iter()
                .filter(|snapshot| {
                    let path = canonical_path(&snapshot.repo_path);
                    matching
                        .iter()
                        .any(|repo| canonical_path(&repo.root) == path)
                })
                .map(|snapshot| snapshot.scanned_at)
                .max();
            let mapped_pct = pct(mapped, repos_total);
            let parsed_pct = pct(files_parsed, files_seen);
            let semantic_pct = pct(embedded, embeddable);
            out.push(ProjectIntel {
                project_id: project.id,
                name: project.name,
                repo_path: target,
                enabled,
                repos_total,
                repos_indexed: matching.len(),
                repos_mapped: mapped,
                files_seen,
                files_parsed,
                files_skipped,
                errors,
                nodes,
                edges,
                embedded,
                embeddable,
                mapped_pct,
                parsed_pct,
                semantic_pct,
                overall_pct: ((mapped_pct as u16 + parsed_pct as u16 + semantic_pct as u16) as f64
                    / 3.0)
                    .round() as u8,
                truncated: matching.iter().any(|repo| repo.truncated),
                scanned_at,
                repos: repo_rows,
            });
        }
        Ok(out)
    }

    /// Fill missing local vectors without blocking a screen read, then announce it.
    pub fn backfill_semantics(&self, org_id: &Id) -> Result<()> {
        if let Some(intel) = &self.codegraph {
            intel.ensure_embedded(org_id);
        }
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(())
    }

    /// The live scan progress for the Code page's loader.
    pub fn codegraph_progress(&self, org_id: &Id) -> crate::codegraph::ScanProgress {
        self.codegraph
            .as_ref()
            .map(|intel| intel.progress(org_id))
            .unwrap_or_default()
    }

    /// Live semantic search for the Code page: top symbols for a query.
    pub fn semantic_search(
        &self,
        org_id: &Id,
        query: &str,
        repo: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Value>> {
        let intel = self
            .codegraph
            .as_ref()
            .ok_or_else(|| OrgError::invalid("Code intelligence is off for this company."))?;
        let repo = match repo.map(str::trim).filter(|r| !r.is_empty()) {
            Some(input) => Some(
                intel
                    .resolve_repo(org_id, Some(input))
                    .map_err(OrgError::invalid)?,
            ),
            None => None,
        };
        intel.ensure_embedded(org_id);
        let nodes = intel
            .semantic_search(org_id, query, repo.as_deref(), limit.clamp(1, 50))
            .map_err(OrgError::invalid)?;
        Ok(nodes
            .into_iter()
            .map(|node| {
                json!({
                    "id": node.id,
                    "name": node.name,
                    "kind": node.kind,
                    "repo": node.repo,
                    "path": node.path,
                    "line": node.line_start,
                    "signature": node.signature,
                    "language": node.language,
                })
            })
            .collect())
    }

    /// A bounded, laid-out code graph for the Code page.
    pub fn codegraph_graph(
        &self,
        org_id: &Id,
        repo: Option<&str>,
        mode: &str,
        focus: Option<&str>,
        limit: usize,
    ) -> Result<crate::codegraph::GraphView> {
        let intel = self
            .codegraph
            .as_ref()
            .ok_or_else(|| OrgError::invalid("Code intelligence is off for this company."))?;
        let repo = intel
            .resolve_repo(org_id, repo)
            .map_err(OrgError::invalid)?;
        intel
            .graph(org_id, &repo, mode, focus, limit)
            .map_err(OrgError::invalid)
    }

    /// Delete a project and everything that exists only for it: its tasks, routines,
    /// Map rows and code graph for repos no other project or the company still uses.
    pub fn delete_project(&self, actor: &Actor, org_id: &Id, project_id: &Id) -> Result<usize> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board deletes a project"));
        }
        let org = self.store.org(org_id)?;
        let project = self.store.project(project_id)?;
        if project.org_id != *org_id {
            return Err(OrgError::invalid("That project belongs to another company"));
        }
        let target = project.repo_path.clone().or_else(|| org.repo_path.clone());
        let owned = target.as_deref().map(paths_under).unwrap_or_default();

        // Anything another project or the company still uses stays indexed.
        let mut keep: BTreeSet<PathBuf> = BTreeSet::new();
        if let Some(path) = &org.repo_path {
            keep.extend(paths_under(path).into_iter().map(|p| canonical_path(&p)));
        }
        for other in self.store.projects(org_id)? {
            if other.id == *project_id {
                continue;
            }
            if let Some(path) = other.repo_path.as_deref() {
                keep.extend(paths_under(path).into_iter().map(|p| canonical_path(&p)));
            }
        }
        let clean: Vec<String> = owned
            .into_iter()
            .filter(|path| !keep.contains(&canonical_path(path)))
            .collect();

        let tasks = self.store.delete_project(actor, project_id)?;
        self.store.delete_map_repos(actor, org_id, &clean)?;
        if let Some(intel) = &self.codegraph {
            for path in &clean {
                if let Err(error) = intel.delete_repo_root(org_id, Path::new(path)) {
                    tracing::warn!(target: "kite::org", "couldn't clean the graph for {path}: {error}");
                }
            }
        }
        self.invalidate_repos(org_id);
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(tasks)
    }

    /// Index the org's project folders into the code graph. One pass covers every
    /// nested repository. `Ok(None)` when code intelligence is off.
    async fn index_codegraph(
        &self,
        org_id: &Id,
        roots: &[String],
    ) -> std::result::Result<Option<IndexReport>, String> {
        let Some(intel) = self.codegraph.clone() else {
            return Ok(None);
        };
        if roots.is_empty() {
            return Ok(None);
        }
        let org_key = org_id.clone();
        let roots: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
        match tokio::task::spawn_blocking(move || intel.scan(&org_key, &roots)).await {
            Ok(Ok(report)) => Ok(Some(report)),
            Ok(Err(error)) => Err(format!("Couldn't index the code graph: {error}")),
            Err(error) => Err(format!("Couldn't index the code graph: {error}")),
        }
    }

    /// Scan every repo of the org. A repo that fails is reported and the others go on.
    pub async fn scan_map(&self, actor: &Actor, org_id: &Id) -> Result<ScanReport> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board starts a scan"));
        }
        self.invalidate_repos(org_id);
        let roots = self.org_roots(org_id)?;
        let repos = self.org_repos(org_id)?;
        if repos.is_empty() {
            return Err(OrgError::invalid(
                "This company has no repository yet. Add one to a project first.",
            ));
        }
        let _one_at_a_time = self.scan_lock.lock().await;
        let mut report = ScanReport {
            scanned: 0,
            problems: Vec::new(),
            new_red: 0,
            new_amber: 0,
            resolved: 0,
            tasks_started: 0,
            tasks_held_back: 0,
            repos: Vec::new(),
            files: 0,
            symbols: 0,
            edges: 0,
            languages: BTreeMap::new(),
        };
        match self.index_codegraph(org_id, &roots).await {
            Ok(Some(indexed)) => {
                report.repos = indexed.repos;
                report.files = indexed.files_parsed;
                report.symbols = indexed.nodes;
                report.edges = indexed.edges;
                report.languages = indexed.languages;
            }
            Ok(None) => {}
            Err(problem) => report.problems.push(problem),
        }
        let total = repos.len();
        for (index, repo) in repos.into_iter().enumerate() {
            self.scan_repo(actor, org_id, &repo, true, &mut report)
                .await?;
            if let Some(intel) = &self.codegraph {
                intel.map_progress(org_id, index + 1, total);
            }
        }
        // Semantic vectors come after the Map, so mapped/parsed values are visible
        // while a big ONNX embedding pass is still running.
        if let Some(intel) = self.codegraph.clone() {
            let org = org_id.clone();
            tokio::task::spawn_blocking(move || intel.embed_org(&org))
                .await
                .map_err(|e| OrgError::storage(e.to_string()))?;
        }
        if let Some(intel) = &self.codegraph {
            intel.finish_progress(org_id);
        }
        self.start_finding_tasks(actor, org_id, &mut report)?;
        self.poke();
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(report)
    }

    async fn scan_repo(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo: &str,
        write_file: bool,
        report: &mut ScanReport,
    ) -> Result<()> {
        let path = PathBuf::from(repo);
        // A big repo takes seconds of file reads: not on the async threads.
        let root = path.clone();
        let org_key = org_id.clone();
        let intel = self.codegraph.clone();
        let repo_name = repo.to_string();
        let scanned = tokio::task::spawn_blocking(move || -> (std::result::Result<(RepoMap, Vec<agent_map::guard::Finding>, Option<String>), String>, Option<String>) {
            if let Some(intel) = intel {
                match intel.project(&org_key, &root) {
                    Ok(map) => {
                        let mut found = agent_map::guard::check(&root, &map);
                        found.extend(
                            intel
                                .graph_findings(&org_key, &root, 50)
                                .into_iter()
                                .map(graph_finding),
                        );
                        let head = agent_map::head_commit(&root);
                        return (Ok((map, found, head)), None);
                    }
                    Err(error) => return (scan_with_agent_map(&root), Some(format!("Couldn't project {repo_name}: {error}"))),
                }
            }
            (scan_with_agent_map(&root), None)
        })
        .await
        .map_err(|e| OrgError::storage(e.to_string()))?;
        let (scanned, problem) = scanned;
        if let Some(problem) = problem {
            // The old scanner still produced a map; tell the Board why the graph didn't.
            report.problems.push(problem);
        }
        let (map, found, head) = match scanned {
            Ok(v) => v,
            Err(e) => {
                report.problems.push(format!("Couldn't scan {repo}: {e}"));
                return Ok(());
            }
        };
        if write_file {
            match self.workspaces.repo_state_dir(&path) {
                Some(dir) => {
                    if let Err(e) = agent_map::write_map(&dir, &map) {
                        report.problems.push(format!(
                            "Scanned {repo}, but couldn't write its Map file: {e}"
                        ));
                    }
                }
                None => report.problems.push(format!(
                    "Scanned {repo}, but this workspace keeps no state folder to write its Map file"
                )),
            }
        }
        self.store.save_map_snapshot(
            actor,
            org_id,
            repo,
            &agent_map::to_json(&map),
            head.as_deref(),
            map.nodes.len(),
            map.edges.len(),
        )?;
        report.scanned += 1;
        let seen: Vec<SeenFinding> = found.into_iter().map(seen_finding).collect();
        let delta = self.store.record_findings(actor, org_id, repo, &seen)?;
        report.new_red += delta.new_red + delta.reopened;
        report.new_amber += delta.new_amber;
        report.resolved += delta.resolved;
        Ok(())
    }

    /// Rescan any scanned repo whose commit moved, so a merged fix closes its finding
    /// without anyone pressing Scan. Repos never scanned stay untouched: the Board opts
    /// in with their first scan. Runs beside the orchestrator, not inside its tick.
    pub async fn check_drift(&self) -> Result<usize> {
        let _one_at_a_time = self.scan_lock.lock().await;
        let mut rescanned = 0;
        for org in self.store.orgs()? {
            if org.archived_at.is_some() {
                continue;
            }
            let mut report = ScanReport {
                scanned: 0,
                problems: Vec::new(),
                new_red: 0,
                new_amber: 0,
                resolved: 0,
                tasks_started: 0,
                tasks_held_back: 0,
                repos: Vec::new(),
                files: 0,
                symbols: 0,
                edges: 0,
                languages: BTreeMap::new(),
            };
            let roots = self.org_roots(&org.id)?;
            let mut indexed: BTreeSet<String> = BTreeSet::new();
            for snap in self.store.map_snapshots(&org.id)? {
                let root = PathBuf::from(&snap.repo_path);
                let head = tokio::task::spawn_blocking(move || agent_map::head_commit(&root))
                    .await
                    .map_err(|e| OrgError::storage(e.to_string()))?;
                if head.is_none() || head == snap.head {
                    continue;
                }
                // Index the configured folder once, then project each nested repo.
                if let Some(containing) = roots
                    .iter()
                    .filter(|root| {
                        snap.repo_path == **root || snap.repo_path.starts_with(&format!("{root}/"))
                    })
                    .max_by_key(|root| root.len())
                {
                    if indexed.insert(containing.clone()) {
                        match self
                            .index_codegraph(&org.id, std::slice::from_ref(containing))
                            .await
                        {
                            Ok(Some(index)) => {
                                report.repos = index.repos;
                                report.files = index.files_parsed;
                                report.symbols = index.nodes;
                                report.edges = index.edges;
                                report.languages = index.languages;
                            }
                            Ok(None) => {}
                            Err(problem) => report.problems.push(problem),
                        }
                    }
                }
                let before: Option<RepoMap> = snap
                    .baseline
                    .as_deref()
                    .and_then(|b| serde_json::from_str(b).ok());
                let previous: Option<RepoMap> = serde_json::from_str(&snap.map).ok();
                self.scan_repo(&Actor::System, &org.id, &snap.repo_path, false, &mut report)
                    .await?;
                rescanned += 1;
                // Logged when this commit changed the map, not on every commit after.
                let latest = self
                    .store
                    .map_snapshots(&org.id)?
                    .into_iter()
                    .find(|s| s.repo_path == snap.repo_path)
                    .and_then(|s| serde_json::from_str::<RepoMap>(&s.map).ok());
                if let (Some(_), Some(prev), Some(now)) = (before, previous, latest) {
                    let d = agent_map::diff(&prev, &now);
                    if !d.is_empty() {
                        self.store.record_map_drift(
                            &org.id,
                            &snap.repo_path,
                            serde_json::to_value(&d).unwrap_or_default(),
                        )?;
                    }
                }
            }
            if report.scanned > 0 {
                if let Some(intel) = self.codegraph.clone() {
                    let org_id = org.id.clone();
                    tokio::task::spawn_blocking(move || intel.embed_org(&org_id))
                        .await
                        .map_err(|e| OrgError::storage(e.to_string()))?;
                }
                if let Some(intel) = &self.codegraph {
                    intel.finish_progress(&org.id);
                }
                self.start_finding_tasks(&Actor::System, &org.id, &mut report)?;
                self.emit(OrgEvent::Org(org.id.clone()));
                self.poke();
            }
        }
        Ok(rescanned)
    }

    /// The Board has looked at what changed in a repo.
    pub fn review_map(&self, actor: &Actor, org_id: &Id, repo_path: &str) -> Result<()> {
        self.store.review_map(actor, org_id, repo_path)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(())
    }

    pub(crate) fn map_of(&self, org_id: &str, repo: &str) -> Result<RepoMap> {
        let snap = self
            .store
            .map_snapshots(org_id)?
            .into_iter()
            .find(|s| s.repo_path == repo)
            .ok_or_else(|| OrgError::invalid("Scan this repository first"))?;
        serde_json::from_str(&snap.map).map_err(|e| OrgError::storage(e.to_string()))
    }

    pub(crate) fn project_for_repo(&self, org_id: &str, repo: &str) -> Result<Option<Id>> {
        Ok(self
            .store
            .projects(org_id)?
            .into_iter()
            .filter(|p| p.archived_at.is_none())
            .filter_map(|p| {
                let root = p.repo_path?;
                let prefix = root.trim_end_matches('/');
                // A nested repository belongs to the project whose folder contains it.
                if repo == root
                    || repo == prefix
                    || repo
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('/'))
                {
                    Some((prefix.len(), p.id))
                } else {
                    None
                }
            })
            .max_by_key(|(len, _)| *len)
            .map(|(_, id)| id))
    }

    /// ⌘↵: a task about the selected parts, for the first one's owner or else the lead,
    /// with where those parts live as its context.
    pub fn map_task(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo: &str,
        node_ids: &[String],
        request: &str,
    ) -> Result<Task> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board starts this"));
        }
        let request = request.trim();
        if request.is_empty() {
            return Err(OrgError::invalid("Say what you want done"));
        }
        let map = self.map_of(org_id, repo)?;
        let nodes: Vec<&MapNode> = node_ids
            .iter()
            .filter_map(|id| map.nodes.iter().find(|n| n.id == *id))
            .collect();
        if nodes.is_empty() {
            return Err(OrgError::invalid("Select a part first"));
        }
        let owners = self.store.map_owners(org_id)?;
        let owner = nodes
            .iter()
            .find_map(|n| {
                owners
                    .iter()
                    .find(|o| o.repo_path == repo && o.node_id == n.id)
            })
            .map(|o| o.agent_id.clone());
        let assignee = match owner {
            Some(a) => a,
            None => lead_agent(&self.store.agents(org_id)?)
                .map(|a| a.id.clone())
                .ok_or_else(|| OrgError::invalid("Hire an agent first"))?,
        };
        let context: Vec<String> = nodes
            .iter()
            .map(|n| {
                let place = if n.path.is_empty() {
                    n.anchors
                        .first()
                        .map_or(String::new(), |a| format!(", found in {}", a.file))
                } else {
                    format!(", in {}", n.path)
                };
                format!("- {} ({}{place})", n.label, n.tech)
            })
            .collect();
        let description = format!(
            "{request}\n\nThis is about these parts of the system:\n{}",
            context.join("\n")
        );
        let created = self.store.create_task(
            actor,
            NewTask {
                org_id: org_id.clone(),
                title: title_from_prompt(request),
                description: Some(description),
                project_id: self.project_for_repo(org_id, repo)?,
                assignee_agent_id: Some(assignee),
                ..Default::default()
            },
        )?;
        self.emit(OrgEvent::Task(created.task.id.clone()));
        self.poke();
        Ok(created.task)
    }

    /// Build this: proposed parts become a goal and a planning task. The plan reaches
    /// the Inbox with a preview of the change, and ghosts sit on the Map meanwhile.
    pub fn build_this(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo: &str,
        change: MapChange,
        request: &str,
    ) -> Result<Task> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board proposes changes to the Map",
            ));
        }
        let map = self.map_of(org_id, repo)?;
        let labels: Vec<String> = map.nodes.iter().map(|n| n.label.clone()).collect();
        change.validate(&labels)?;
        let title = match (change.add_nodes.first(), change.add_edges.first()) {
            (Some(n), _) => format!("Build {}", n.label),
            (None, Some(e)) => format!("Connect {} to {}", e.from, e.to),
            _ => "Build".to_string(),
        };
        let note = request.trim();
        let description = format!(
            "{}{}In {}:\n{}",
            note,
            if note.is_empty() { "" } else { "\n\n" },
            map.repo_name,
            change.describe()
        );
        let goal = self.store.create_goal(
            actor,
            NewGoal {
                org_id: org_id.clone(),
                title,
                description: Some(description),
                level: GoalLevel::Team,
                parent_id: None,
                owner_agent_id: None,
                due_date: None,
            },
        )?;
        self.store
            .save_map_proposal(actor, &goal.id, org_id, repo, &change)?;
        self.plan_goal_in(actor, &goal.id, self.project_for_repo(org_id, repo)?)
    }

    /// The whole picture. Repos stack vertically; the Org layer sits to their left.
    pub fn map_view(&self, org_id: &Id) -> Result<MapView> {
        let snapshots = self.store.map_snapshots(org_id)?;
        let findings = self.store.findings(org_id)?;
        let proposals = self.store.map_proposals(org_id)?;
        let flows = self.store.flows(org_id)?;
        let owners: HashMap<(String, String), Id> = self
            .store
            .map_owners(org_id)?
            .into_iter()
            .map(|o| ((o.repo_path, o.node_id), o.agent_id))
            .collect();
        let mut view = MapView {
            repos: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            agents: Vec::new(),
            ghosts: Vec::new(),
            ghost_edges: Vec::new(),
            drift: Vec::new(),
            flows: Vec::new(),
            card_w: CARD_W,
            card_h: CARD_H,
            width: 0,
            height: 0,
        };
        let mut band = 0;
        for repo in self.org_repos(org_id)? {
            let snap = snapshots.iter().find(|s| s.repo_path == repo);
            let map: Option<RepoMap> = snap.and_then(|s| serde_json::from_str(&s.map).ok());
            let name = map
                .as_ref()
                .map(|m| m.repo_name.clone())
                .unwrap_or_else(|| repo.rsplit('/').next().unwrap_or(&repo).to_string());
            view.repos.push(RepoStatus {
                path: repo.clone(),
                name,
                scanned_at: snap.map(|s| s.scanned_at),
                truncated: map.as_ref().is_some_and(|m| m.truncated),
                y: band,
            });
            let Some(mut map) = map else { continue };
            // Older scans put vendors in a third column, behind the stores.
            agent_map::lay_out(&mut map.nodes);
            let baseline: Option<RepoMap> = snap
                .and_then(|s| s.baseline.as_deref())
                .and_then(|b| serde_json::from_str(b).ok());
            let drift = baseline
                .map(|b| agent_map::diff(&b, &map))
                .unwrap_or_default();
            let key = |id: &str| format!("{repo}#{id}");
            let bottom = map.nodes.iter().map(|n| n.y).max().unwrap_or(0);
            let checked = snap.is_some_and(|s| s.guard_checked_at.is_some());
            for mut node in map.nodes {
                node.y += band + 28;
                let open: Vec<FindingSeverity> = findings
                    .iter()
                    .filter(|f| {
                        f.status == FindingStatus::Open
                            && f.repo_path == repo
                            && f.node_id.as_deref() == Some(node.id.as_str())
                    })
                    .map(|f| f.severity)
                    .collect();
                let is_new = drift.added_nodes.contains(&node.id);
                let icon = node_icon(&node);
                view.nodes.push(ViewNode {
                    icon_svg: card_icon(icon.as_deref(), node.x, node.y, &format!("icon-{}", key(&node.id))),
                    icon,
                    caption: node_caption(&node, is_new, open.len()),
                    key: key(&node.id),
                    repo_path: repo.clone(),
                    owner_agent_id: owners.get(&(repo.clone(), node.id.clone())).cloned(),
                    health: with_flows(
                        health(checked, open.iter().copied()),
                        flows
                            .iter()
                            .filter(|f| {
                                f.repo_path.as_deref() == Some(repo.as_str())
                                    && f.to_node.as_deref() == Some(node.id.as_str())
                            })
                            .map(|f| (f.kind, f.status)),
                    ),
                    open_findings: open.len(),
                    is_new,
                    new_routes: drift
                        .added_routes
                        .iter()
                        .filter(|(id, _)| *id == node.id)
                        .count(),
                    node,
                });
            }
            // Ghosts sit under their kind's column until the real part appears.
            let mut next_y: HashMap<i32, i32> = HashMap::new();
            for n in view.nodes.iter().filter(|n| n.repo_path == repo) {
                let y = next_y.entry(n.node.x).or_insert(0);
                *y = (*y).max(n.node.y + GHOST_ROW);
            }
            for p in proposals.iter().filter(|p| p.repo_path == repo) {
                for g in &p.change.add_nodes {
                    if view
                        .nodes
                        .iter()
                        .any(|n| n.repo_path == repo && n.node.label.eq_ignore_ascii_case(&g.label))
                    {
                        continue;
                    }
                    // Same columns as `agent_map::lay_out`: services, then everything they use.
                    let x = if g.kind == "service" { 0 } else { 320 };
                    let y = next_y.entry(x).or_insert(band + 28);
                    view.ghosts.push(GhostView {
                        key: format!("{}#ghost:{}", repo, g.label),
                        repo_path: repo.clone(),
                        goal_id: p.goal_id.clone(),
                        label: g.label.clone(),
                        kind: g.kind.clone(),
                        x,
                        y: *y,
                    });
                    *y += GHOST_ROW;
                }
                for e in &p.change.add_edges {
                    view.ghost_edges.push(GhostEdgeView {
                        repo_path: repo.clone(),
                        from: e.from.clone(),
                        to: e.to.clone(),
                    });
                }
            }
            if !drift.is_empty() {
                view.drift.push(RepoDrift {
                    repo_path: repo.clone(),
                    repo_name: view
                        .repos
                        .last()
                        .map(|r| r.name.clone())
                        .unwrap_or_default(),
                    lines: drift_lines(&drift),
                });
            }
            for edge in map.edges {
                view.edges.push(ViewEdge {
                    from_key: key(&edge.from),
                    to_key: key(&edge.to),
                    edge,
                });
            }
            let lowest = view
                .ghosts
                .iter()
                .filter(|g| g.repo_path == repo)
                .map(|g| g.y - band - 28)
                .max()
                .unwrap_or(0)
                .max(bottom);
            band += lowest + CARD_H + 28 + REPO_GAP;
        }
        let agents: Vec<Agent> = self
            .store
            .agents(org_id)?
            .into_iter()
            .filter(|a| a.status != AgentStatus::Terminated)
            .collect();
        let nodes: Vec<OrgNode> = agents
            .iter()
            .map(|a| OrgNode {
                id: a.id.clone(),
                org_id: a.org_id.clone(),
                name: a.name.clone(),
                status: a.status,
                reports_to: a.reports_to.clone(),
            })
            .collect();
        flatten(&build_tree(&nodes), 0, None, &mut view.agents);
        view.flows = flows
            .iter()
            .filter_map(|f| {
                let repo = f.repo_path.as_ref()?;
                let to_key = format!("{repo}#{}", f.to_node.as_ref()?);
                let from_key = f
                    .from_node
                    .as_ref()
                    .map_or(String::new(), |n| format!("{repo}#{n}"));
                Some(ViewFlow {
                    id: f.id.clone(),
                    name: f.name.clone(),
                    kind: f.kind,
                    status: f.status,
                    from_key,
                    to_key,
                })
            })
            .collect();
        view.measure();
        Ok(view)
    }

    /// Start tasks for open findings whose owner's autonomy allows it, worst first,
    /// up to the limit. A finding whose task finished isn't retried by itself: if the
    /// problem is still there, a person should look at why.
    fn start_finding_tasks(
        &self,
        actor: &Actor,
        org_id: &Id,
        report: &mut ScanReport,
    ) -> Result<()> {
        let owners = self.store.map_owners(org_id)?;
        for f in self.store.findings(org_id)? {
            if f.status != FindingStatus::Open || f.task_id.is_some() || f.goal_id.is_some() {
                continue;
            }
            let owner = f.node_id.as_ref().and_then(|n| {
                owners
                    .iter()
                    .find(|o| o.repo_path == f.repo_path && o.node_id == *n)
            });
            let Some(owner) = owner else { continue };
            let agent = self.store.agent(&owner.agent_id)?;
            if matches!(
                agent.status,
                AgentStatus::Terminated | AgentStatus::PendingApproval
            ) || !auto_task(f.severity, agent.autonomy)
            {
                continue;
            }
            if report.tasks_started >= AUTO_TASKS_PER_SCAN {
                report.tasks_held_back += 1;
                continue;
            }
            let t = self.store.create_finding_task(actor, &f.id, &agent.id)?;
            report.tasks_started += 1;
            self.emit(OrgEvent::Task(t.id));
        }
        Ok(())
    }

    /// The Board starts the fix for a finding: its part's owner, else the lead.
    pub fn fix_finding(&self, actor: &Actor, finding_id: &Id) -> Result<Task> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board starts this"));
        }
        let f = self.store.finding(finding_id)?;
        let owner = f
            .node_id
            .as_ref()
            .and_then(|n| {
                self.store
                    .map_owners(&f.org_id)
                    .ok()?
                    .into_iter()
                    .find(|o| o.repo_path == f.repo_path && o.node_id == *n)
            })
            .map(|o| o.agent_id);
        let assignee = match owner {
            Some(a) => a,
            None => lead_agent(&self.store.agents(&f.org_id)?)
                .map(|a| a.id.clone())
                .ok_or_else(|| OrgError::invalid("Hire an agent first"))?,
        };
        let t = self
            .store
            .create_finding_task(actor, finding_id, &assignee)?;
        self.emit(OrgEvent::Task(t.id.clone()));
        self.poke();
        Ok(t)
    }

    /// Give a part of the map to an agent, or clear it. Its next run is told.
    pub fn set_map_owner(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo_path: &str,
        node_id: &str,
        agent_id: Option<&Id>,
    ) -> Result<()> {
        self.store
            .set_map_owner(actor, org_id, repo_path, node_id, agent_id)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(())
    }

    /// A line for an agent's first prompt naming the parts it owns, if any.
    pub(crate) fn owned_areas(&self, agent: &Agent) -> Result<Option<String>> {
        let owned: Vec<_> = self
            .store
            .map_owners(&agent.org_id)?
            .into_iter()
            .filter(|o| o.agent_id == agent.id)
            .collect();
        if owned.is_empty() {
            return Ok(None);
        }
        let snapshots = self.store.map_snapshots(&agent.org_id)?;
        let mut parts: Vec<String> = Vec::new();
        for o in owned {
            let map: Option<RepoMap> = snapshots
                .iter()
                .find(|s| s.repo_path == o.repo_path)
                .and_then(|s| serde_json::from_str(&s.map).ok());
            let Some(n) = map.and_then(|m| m.nodes.into_iter().find(|n| n.id == o.node_id)) else {
                continue;
            };
            parts.push(if n.path.is_empty() || n.path == "." {
                format!("{} ({})", n.label, n.tech)
            } else {
                format!("{} ({}, in {})", n.label, n.tech, n.path)
            });
        }
        parts.sort();
        Ok((!parts.is_empty())
            .then(|| format!("You own these parts of the system: {}.", parts.join("; "))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(kind: agent_map::NodeKind, label: &str, tech: &str) -> MapNode {
        MapNode {
            id: format!("x:{label}"),
            kind,
            label: label.into(),
            tech: tech.into(),
            path: String::new(),
            anchors: Vec::new(),
            routes: Vec::new(),
            x: 0,
            y: 0,
        }
    }

    #[test]
    fn captions_never_repeat_the_name() {
        let stripe = node(agent_map::NodeKind::Vendor, "Stripe", "Stripe");
        assert_eq!(node_caption(&stripe, false, 0), "");
        let api = node(agent_map::NodeKind::Service, "Zero260", "rust");
        assert_eq!(node_caption(&api, false, 3), "rust · 3 problems");
        assert_eq!(node_caption(&api, true, 1), "New · rust · 1 problem");
    }

    #[test]
    fn nodes_get_kit_icons() {
        assert_eq!(node_icon(&node(agent_map::NodeKind::Vendor, "Stripe", "Stripe")).as_deref(), Some("payments"));
        assert_eq!(node_icon(&node(agent_map::NodeKind::Store, "MongoDB", "MongoDB")).as_deref(), Some("mongodb"));
        assert_eq!(node_icon(&node(agent_map::NodeKind::Service, "Zero260", "rust")).as_deref(), Some("server"));
        assert_eq!(node_icon(&node(agent_map::NodeKind::Vendor, "Acme", "Acme")).as_deref(), Some("third-party-api"));
        let icon = card_icon(Some("payments"), 320, 28, "icon-x");
        // The tile is the first shape, at the card's inset and centred vertically.
        assert!(icon.starts_with(r#"<rect x="334" y="44""#), "{icon}");
        assert!(card_icon(None, 0, 0, "icon-y").is_empty());
    }
}

