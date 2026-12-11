//! Agent-drawn diagrams: a small graph an agent describes (nodes, edges,
//! verbs) turned into a stored scene in Excalidraw's element format, which
//! [`svg`](crate::svg) draws. (The Excalidraw editor itself is gone; the
//! format stays so stored documents keep working.)
//!
//! Agents are bad at Excalidraw coordinates and bindings, so they never
//! write elements. The `diagram_put` tool takes a [`DiagramSpec`](crate::diagram::DiagramSpec); this
//! module checks it ([`parse_spec`](crate::diagram::parse_spec)), lays it out in layers
//! ([`layout`](crate::diagram::layout): longest-path layering with back edges ignored, one
//! barycenter pass to reduce crossings), then emits two things:
//!
//! * [`skeleton`](crate::diagram::skeleton) — the documented input of
//!   `convertToExcalidrawElements`, kept as the v1 fallback;
//! * [`scene`](crate::diagram::scene) — a real Excalidraw element array
//!   (shapes, bound labels, bound arrows with labels) built in Rust, so the
//!   stored artifact is readable, previewable and searchable without a browser.
//!
//! Both keep Kite's canvas tags (`customData`): `service`/`endpoint` nodes are
//! `kiteApiNode` blocks and arrows between two of them are `kiteEdge`s with a
//! verb (the tags the removed Canvas page used for API nodes; kept so stored
//! diagrams keep their meaning).
//!
//! The stored form is a task document with format `excalidraw` whose body is
//! [`DiagramBody`](crate::diagram::DiagramBody) JSON: v2 (`kite-scene`) holds the spec,
//! the legacy skeletons and the scene; v1 (`kite-diagram`) still reads and is
//! rewritten as v2 on the next save. The spec is kept so an agent can read it
//! back and revise it with `diagram_get`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

use crate::error::{OrgError, Result};

/// Most nodes one diagram may have.
pub const MAX_NODES: usize = 60;
/// Most edges one diagram may have.
pub const MAX_EDGES: usize = 120;
/// Longest node label, edge label or title, in characters.
pub const MAX_LABEL: usize = 80;
/// Most distinct groups (frames) one diagram may have.
pub const MAX_GROUPS: usize = 12;
/// Longest group name, in characters.
pub const MAX_GROUP: usize = 40;
/// What a stored diagram body says it is.
pub const BODY_KIND: &str = "kite-diagram";

str_enum!(
    /// Which way layers run.
    Layout {
        /// Left to right (the default): good for request flows.
        Lr => "lr",
        /// Top to bottom: good for hierarchies.
        Tb => "tb",
    }
);

str_enum!(
    /// What a box stands for; sets its shape and colour.
    NodeKind {
        /// A running service (a Canvas service block).
        Service => "service",
        /// One API endpoint (a Canvas endpoint block).
        Endpoint => "endpoint",
        /// A database or other store.
        Database => "database",
        /// A queue, topic or stream.
        Queue => "queue",
        /// A browser, app or other caller.
        Client => "client",
        /// A third-party system.
        External => "external",
        /// A unit of work (the generated dependency map). Not an API block.
        Task => "task",
        /// A service or other system component that isn't a runnable API block.
        Component => "component",
        /// A free-text note.
        Note => "note",
        /// A function, handler or module inside one service (data-flow maps). No icon.
        Function => "function",
    }
);

str_enum!(
    /// What an edge does; the same nine verbs the Canvas offers.
    Verb {
        Watches => "watches",
        Creates => "creates",
        Calls => "calls",
        Records => "records",
        Reads => "reads",
        Writes => "writes",
        Publishes => "publishes",
        Subscribes => "subscribes",
        Forwards => "forwards",
    }
);

/// A link from a box to a real Kite record. It lives in the element's
/// `customData.kiteRef`, so it survives copy/paste and Canvas edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeRef {
    /// `task`, `project`, `goal`, `agent`, `run`, `case`, `flow`, `finding`, `document`, `mapNode`.
    #[serde(rename = "type")]
    pub kind: String,
    pub id: String,
    /// Cached display text; the id is the truth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// One box.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeSpec {
    /// Short id edges refer to: lowercase letters, digits, `-` and `_`, up to 40.
    pub id: String,
    pub label: String,
    #[serde(default = "default_kind")]
    pub kind: NodeKind,
    /// Technology shown under the label, e.g. "Postgres 16".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tech: Option<String>,
    /// A real record this box stands for, shown as a chip in the Canvas.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub target: Option<NodeRef>,
    /// A named boundary this box sits in ("Backend", "Third parties"). Boxes
    /// with the same group are laid out in one lane and drawn inside one frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

/// One arrow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeSpec {
    pub from: String,
    pub to: String,
    #[serde(default = "default_verb")]
    pub verb: Verb,
    /// Shown on the arrow instead of the verb.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// What an agent sends to draw a diagram.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramSpec {
    pub title: String,
    #[serde(default = "default_layout")]
    pub layout: Layout,
    pub nodes: Vec<NodeSpec>,
    #[serde(default)]
    pub edges: Vec<EdgeSpec>,
}

fn default_kind() -> NodeKind {
    NodeKind::Service
}
fn default_verb() -> Verb {
    Verb::Calls
}
fn default_layout() -> Layout {
    Layout::Lr
}

/// What a scene body says it is (v2).
pub const SCENE_KIND: &str = "kite-scene";
/// Most elements one scene may store.
pub const MAX_ELEMENTS: usize = 5_000;
/// Most images one diagram scene may reference.
pub const MAX_FILES: usize = 20;

/// A scene's `files` map is `{fileId: {mimeType, assetId}}`, not embedded
/// bytes. Anything else (a `dataURL`, a missing asset id) is refused so a
/// document body can't smuggle megabytes into its revision history.
pub fn check_scene_files(files: &Value) -> Result<()> {
    let Some(map) = files.as_object() else {
        return Err(OrgError::invalid("A diagram's files must be an object"));
    };
    if map.len() > MAX_FILES {
        return Err(OrgError::invalid(format!(
            "A diagram is limited to {MAX_FILES} images"
        )));
    }
    let id_ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 64
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    for (file_id, entry) in map {
        if !id_ok(file_id) {
            return Err(OrgError::invalid("A diagram's file id is invalid"));
        }
        let Some(entry) = entry.as_object() else {
            return Err(OrgError::invalid("A diagram file entry must be an object"));
        };
        let mime = entry.get("mimeType").and_then(Value::as_str).unwrap_or("");
        if !matches!(
            mime.to_ascii_lowercase().as_str(),
            "image/png" | "image/jpeg" | "image/jpg" | "image/webp" | "image/gif"
        ) {
            return Err(OrgError::invalid("A diagram image must be a PNG, JPEG, WebP or GIF"));
        }
        let asset = entry.get("assetId").and_then(Value::as_str).unwrap_or("");
        if !id_ok(asset) {
            return Err(OrgError::invalid("A diagram image is missing its stored asset"));
        }
        if entry.contains_key("dataURL") {
            return Err(OrgError::invalid("Diagram images are stored separately; don't embed a data URL"));
        }
    }
    Ok(())
}
/// A fixed timestamp for compiled elements. Deterministic output matters for
/// tests and for not making every recompile look like an edit.
const ELEMENT_TIME: i64 = 1_700_000_000_000;

/// A real Excalidraw scene: what the editor loads, renders and saves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualScene {
    pub elements: Vec<Value>,
    #[serde(default, rename = "appState")]
    pub app_state: Value,
    /// Image/file binaries are stored separately (`assets`); this is the
    /// Excalidraw `files` map of `{fileId: {mimeType, assetId}}`.
    #[serde(default)]
    pub files: Value,
}

/// Where a scene came from. `by` is `agent` for `diagram_put`, `board` once a
/// person edits it in the Canvas.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    #[serde(default)]
    pub by: String,
    /// The spec still describes the scene (set to false after a hand edit).
    #[serde(default, rename = "specCurrent")]
    pub spec_current: bool,
}

/// A stored diagram document's body.
///
/// v1 (`kite-diagram`) stored a spec + skeletons; v2 (`kite-scene`) stores a
/// real scene too. `spec` stays required for now: every write still comes from
/// a checked spec. A later human-edit path can keep the last spec but set
/// `origin.spec_current = false`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramBody {
    /// [`BODY_KIND`] (v1) or [`SCENE_KIND`] (v2).
    pub kind: String,
    pub version: u32,
    pub spec: DiagramSpec,
    /// Excalidraw skeletons, kept as the v1 fallback for older readers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skeleton: Vec<Value>,
    /// The canonical scene (v2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<VisualScene>,
    #[serde(default)]
    pub origin: Origin,
}

fn check_text(what: &str, text: &str, required: bool) -> Result<()> {
    if required && text.trim().is_empty() {
        return Err(OrgError::invalid(format!("{what} can't be empty")));
    }
    if text.chars().count() > MAX_LABEL {
        return Err(OrgError::invalid(format!(
            "{what} is limited to {MAX_LABEL} characters"
        )));
    }
    Ok(())
}

/// A `ref` names a real Kite record; the Canvas turns it into a chip.
fn check_ref(target: &mut NodeRef) -> Result<()> {
    const TYPES: [&str; 10] = [
        "task", "project", "goal", "agent", "run", "case", "flow", "finding", "document", "mapNode",
    ];
    target.kind = target.kind.trim().to_string();
    target.id = target.id.trim().to_string();
    target.label = target
        .label
        .take()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty());
    if !TYPES.contains(&target.kind.as_str()) {
        return Err(OrgError::invalid(format!(
            "A ref type must be one of {}",
            TYPES.join(", ")
        )));
    }
    if target.id.is_empty() || target.id.len() > 64 {
        return Err(OrgError::invalid("A ref id must be 1–64 characters"));
    }
    if !target
        .id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.' | '/'))
    {
        return Err(OrgError::invalid("A ref id has an unsupported character"));
    }
    if let Some(label) = &target.label {
        check_text("A ref label", label, false)?;
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Reads and checks a spec from tool input: a title, 1–[`MAX_NODES`] nodes
/// with unique valid ids, up to [`MAX_EDGES`] edges between existing,
/// different nodes, known kinds and verbs, labels within [`MAX_LABEL`], and at
/// most [`MAX_GROUPS`] group names of up to [`MAX_GROUP`] characters.
/// Text is trimmed. Errors say what to fix, since an agent reads them.
pub fn parse_spec(value: &Value) -> Result<DiagramSpec> {
    let mut spec: DiagramSpec = serde_json::from_value(value.clone()).map_err(|e| {
        OrgError::invalid(format!(
            "That isn't a diagram spec ({e}). Send {{\"title\", \"layout\": \"lr\"|\"tb\", \"nodes\": [{{\"id\", \"label\", \"kind\", \"tech\"}}], \"edges\": [{{\"from\", \"to\", \"verb\", \"label\"}}]}}"
        ))
    })?;
    spec.title = spec.title.trim().to_string();
    check_text("The title", &spec.title, true)?;
    if spec.nodes.is_empty() {
        return Err(OrgError::invalid("A diagram needs at least one node"));
    }
    if spec.nodes.len() > MAX_NODES {
        return Err(OrgError::invalid(format!(
            "A diagram is limited to {MAX_NODES} nodes; split it into several"
        )));
    }
    if spec.edges.len() > MAX_EDGES {
        return Err(OrgError::invalid(format!(
            "A diagram is limited to {MAX_EDGES} edges"
        )));
    }
    let mut ids = HashSet::new();
    for node in &mut spec.nodes {
        node.id = node.id.trim().to_string();
        node.label = node.label.trim().to_string();
        node.tech = node
            .tech
            .take()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        if let Some(target) = &mut node.target {
            check_ref(target)?;
        }
        if !valid_id(&node.id) {
            return Err(OrgError::invalid(format!(
                "Node id `{}` isn't valid (lowercase letters, digits, - and _, up to 40)",
                node.id
            )));
        }
        if !ids.insert(node.id.clone()) {
            return Err(OrgError::invalid(format!(
                "Node id `{}` is used twice",
                node.id
            )));
        }
        check_text(&format!("Node `{}`'s label", node.id), &node.label, true)?;
        if let Some(tech) = &node.tech {
            check_text(&format!("Node `{}`'s tech", node.id), tech, false)?;
        }
        node.group = node
            .group
            .take()
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty());
        if let Some(group) = &node.group {
            if group.chars().count() > MAX_GROUP {
                return Err(OrgError::invalid(format!(
                    "Node `{}`'s group is longer than {MAX_GROUP} characters",
                    node.id
                )));
            }
        }
    }
    if groups(&spec).len() > MAX_GROUPS {
        return Err(OrgError::invalid(format!(
            "A diagram is limited to {MAX_GROUPS} groups; merge some"
        )));
    }
    for edge in &mut spec.edges {
        edge.from = edge.from.trim().to_string();
        edge.to = edge.to.trim().to_string();
        edge.label = edge
            .label
            .take()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
        for end in [&edge.from, &edge.to] {
            if !ids.contains(end) {
                return Err(OrgError::invalid(format!(
                    "Edge {} → {} refers to node `{end}`, which isn't in nodes",
                    edge.from, edge.to
                )));
            }
        }
        if edge.from == edge.to {
            return Err(OrgError::invalid(format!(
                "Edge from `{}` to itself isn't supported",
                edge.from
            )));
        }
        if let Some(label) = &edge.label {
            check_text(
                &format!("Edge {} → {}'s label", edge.from, edge.to),
                label,
                false,
            )?;
        }
    }
    Ok(spec)
}

/// The spec's group names in first-use order (each once).
pub fn groups(spec: &DiagramSpec) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for node in &spec.nodes {
        if let Some(g) = node.group.as_deref() {
            if !out.contains(&g) {
                out.push(g);
            }
        }
    }
    out
}

/// Where one node goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

const NODE_W: f64 = 200.0;
/// Tall enough for an icon above three lines of text (label ×2, tech).
const NODE_H: f64 = 116.0;
/// Card text size.
const NODE_FONT: f64 = 14.0;
/// Icon size on a node, and its gap from the card's top.
const ICON: f64 = 40.0;
const ICON_TOP: f64 = 12.0;
/// Excalidraw's padding between a container and its bound text.
const TEXT_PAD: f64 = 5.0;
/// Labels use Excalidraw's Helvetica (a system font: crisp, measured the same everywhere).
const FONT: i64 = 2;
/// Node label colour (the border carries the kind's colour).
const INK: &str = "#1e1e1e";
/// Gap between layers (along the flow) and between nodes in a layer.
const LAYER_GAP: f64 = 180.0;
const ROW_GAP: f64 = 60.0;
/// Extra space between two lanes, so their frames (and the frame name above
/// each) don't touch.
const LANE_GAP: f64 = 60.0;
/// A group box's margin around its cards.
const FRAME_PAD: f64 = 24.0;
/// Extra room at the top of a group box for its name.
const GROUP_LABEL: f64 = 22.0;

/// Positions for every node, in `spec.nodes` order. Layer = longest path
/// from a source, ignoring edges that close a cycle (found by a DFS in
/// node order, so the result is deterministic). Within a layer, nodes are
/// ordered by the average position of their predecessors, then by
/// declaration order; each layer is centred on the widest one.
///
/// When any node has a `group`, each group becomes a **band** along the flow
/// (columns for `lr`, rows for `tb`: Clients | Services | Data …) in the order
/// the groups were first used, ungrouped nodes in a last band. A band is one
/// stacked column unless its own boxes connect, which gives it sub-columns;
/// members are ordered by their predecessors. Bands never share a column, so
/// each group fits in one box that no other card enters.
pub fn layout(spec: &DiagramSpec) -> Vec<Placed> {
    let n = spec.nodes.len();
    let index: HashMap<&str, usize> = spec
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.as_str(), i))
        .collect();
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in &spec.edges {
        out[index[e.from.as_str()]].push(index[e.to.as_str()]);
    }

    // Drop back edges (DFS, iterative): 0 = unseen, 1 = on stack, 2 = done.
    let mut state = vec![0u8; n];
    let mut forward: Vec<Vec<usize>> = vec![Vec::new(); n];
    for root in 0..n {
        if state[root] != 0 {
            continue;
        }
        let mut stack = vec![(root, 0usize)];
        state[root] = 1;
        while let Some(&mut (v, ref mut next)) = stack.last_mut() {
            if *next < out[v].len() {
                let w = out[v][*next];
                *next += 1;
                match state[w] {
                    0 => {
                        forward[v].push(w);
                        state[w] = 1;
                        stack.push((w, 0));
                    }
                    2 => forward[v].push(w),
                    _ => {} // on the stack: closes a cycle
                }
            } else {
                state[v] = 2;
                stack.pop();
            }
        }
    }

    // Longest-path layers over the acyclic edges (Kahn order).
    let mut indegree = vec![0usize; n];
    for targets in &forward {
        for &w in targets {
            indegree[w] += 1;
        }
    }
    let mut layer = vec![0usize; n];
    let mut ready: std::collections::VecDeque<usize> =
        (0..n).filter(|&v| indegree[v] == 0).collect();
    while let Some(v) = ready.pop_front() {
        for &w in &forward[v] {
            layer[w] = layer[w].max(layer[v] + 1);
            indegree[w] -= 1;
            if indegree[w] == 0 {
                ready.push_back(w);
            }
        }
    }

    let layers = layer.iter().copied().max().unwrap_or(0) + 1;
    let mut rows: Vec<Vec<usize>> = vec![Vec::new(); layers];
    for v in 0..n {
        rows[layer[v]].push(v);
    }
    let mut position = vec![0f64; n];
    for row in &mut rows {
        let bary = |v: usize| -> f64 {
            let preds: Vec<f64> = (0..n)
                .filter(|&u| forward[u].contains(&v))
                .map(|u| position[u])
                .collect();
            if preds.is_empty() {
                v as f64
            } else {
                preds.iter().sum::<f64>() / preds.len() as f64
            }
        };
        let mut keyed: Vec<(f64, usize)> = row.iter().map(|&v| (bary(v), v)).collect();
        keyed.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.1.cmp(&b.1))
        });
        *row = keyed.into_iter().map(|(_, v)| v).collect();
        for (i, &v) in row.iter().enumerate() {
            position[v] = i as f64;
        }
    }

    let across = match spec.layout {
        Layout::Lr => NODE_H + ROW_GAP,
        Layout::Tb => NODE_W + ROW_GAP,
    };
    let along = match spec.layout {
        Layout::Lr => NODE_W + LAYER_GAP,
        Layout::Tb => NODE_H + LAYER_GAP,
    };
    let at = |along_px: f64, across_px: f64| match spec.layout {
        Layout::Lr => Placed { x: along_px, y: across_px, width: NODE_W, height: NODE_H },
        Layout::Tb => Placed { x: across_px, y: along_px, width: NODE_W, height: NODE_H },
    };
    let mut placed = vec![at(0.0, 0.0); n];

    let names = groups(spec);
    if names.is_empty() {
        // Ungrouped: one column per layer, each centred on the widest.
        let widest = rows.iter().map(Vec::len).max().unwrap_or(1) as f64;
        for (l, row) in rows.iter().enumerate() {
            let shift = ((widest - row.len() as f64) / 2.0).floor();
            for (i, &v) in row.iter().enumerate() {
                placed[v] = at(l as f64 * along, (i as f64 + shift) * across);
            }
        }
        return placed;
    }

    // Grouped: each group is a band of columns along the flow (Clients |
    // Services | Data …), ordered by its members' average layer; an ungrouped
    // node is a band of its own. Inside a band, members keep their relative
    // layer as sub-columns. Bands never share a column, so frames can't overlap.
    // Bands in the order the groups were first used (the author's reading
    // order: Clients, Services, Data …); ungrouped boxes last.
    let mut bands: Vec<Vec<usize>> = names
        .iter()
        .map(|g| (0..n).filter(|&v| spec.nodes[v].group.as_deref() == Some(*g)).collect())
        .collect();
    let loose: Vec<usize> = (0..n).filter(|&v| spec.nodes[v].group.is_none()).collect();
    if !loose.is_empty() {
        bands.push(loose);
    }
    // Inside a band, a box's sub-column is its longest path over arrows
    // between the band's own boxes; with none, the band is one stacked column.
    let mut sub = vec![0usize; n];
    for band in &bands {
        for _ in 0..band.len() {
            for &u in band {
                for &w in &forward[u] {
                    if band.contains(&w) {
                        sub[w] = sub[w].max(sub[u] + 1);
                    }
                }
            }
        }
    }
    let layer = &sub;

    let mut columns: Vec<Vec<usize>> = Vec::new();
    let mut column_along: Vec<f64> = Vec::new();
    let mut cursor = 0.0;
    for band in &bands {
        let mut layers_here: Vec<usize> = band.iter().map(|&v| layer[v]).collect();
        layers_here.sort_unstable();
        layers_here.dedup();
        for l in &layers_here {
            columns.push(band.iter().copied().filter(|&v| layer[v] == *l).collect());
            column_along.push(cursor);
            cursor += along;
        }
        cursor += LANE_GAP;
    }
    // Order each column by where its predecessors sit (fewer crossings), then
    // declaration order; centre every column on the tallest.
    let tallest = columns.iter().map(Vec::len).max().unwrap_or(1) as f64;
    let mut slot = vec![0f64; n];
    let mut done = vec![false; n];
    for (c, column) in columns.iter_mut().enumerate() {
        let key = |v: usize| -> f64 {
            let preds: Vec<f64> = (0..n).filter(|&u| done[u] && forward[u].contains(&v)).map(|u| slot[u]).collect();
            if preds.is_empty() { tallest + v as f64 } else { preds.iter().sum::<f64>() / preds.len() as f64 }
        };
        let mut keyed: Vec<(f64, usize)> = column.iter().map(|&v| (key(v), v)).collect();
        keyed.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        *column = keyed.into_iter().map(|(_, v)| v).collect();
        // Whole slots, so card rows line up across columns and the gaps between
        // them are clear channels for arrows that cross columns.
        let shift = ((tallest - column.len() as f64) / 2.0).floor();
        for (i, &v) in column.iter().enumerate() {
            slot[v] = i as f64 + shift;
            done[v] = true;
            placed[v] = at(column_along[c], slot[v] * across);
        }
    }
    placed
}

/// Element id of a node's box inside the skeleton, which arrows bind to.
/// `convertToExcalidrawElements` gives the drawn elements fresh ids; Kite's
/// node identity is `customData.nodeId`, which survives that.
fn node_element_id(id: &str) -> String {
    format!("n-{id}")
}

fn is_api(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Service | NodeKind::Endpoint)
}

/// The element `customData` for a node: Canvas block tags, agent tags, and an
/// optional `kiteRef` to a real record.
fn node_custom(node: &NodeSpec) -> Value {
    let mut custom = if is_api(node.kind) {
        json!({
            "kiteApiNode": true, "nodeId": node.id,
            "blockType": node.kind.as_str(),
            "collectionId": null, "requestId": null
        })
    } else {
        json!({ "kiteAgentNode": true, "nodeId": node.id, "kind": node.kind.as_str() })
    };
    if let Some(target) = &node.target {
        custom["kiteRef"] = json!({ "type": target.kind, "id": target.id, "label": target.label });
    }
    custom
}

/// The kit icon a kind falls back to when its words name nothing better;
/// tasks and notes get none.
fn icon_fallback(kind: NodeKind) -> Option<&'static str> {
    match kind {
        NodeKind::Service | NodeKind::Component => Some("server"),
        NodeKind::Endpoint => Some("rest-api"),
        NodeKind::Database => Some("sql-database"),
        NodeKind::Queue => Some("message-queue"),
        NodeKind::Client => Some("web-browser"),
        NodeKind::External => Some("third-party-api"),
        NodeKind::Task | NodeKind::Note | NodeKind::Function => None,
    }
}

/// The icon a node is drawn with (`crate::icons::pick` over its label and tech).
fn node_icon(node: &NodeSpec) -> Option<&'static str> {
    let fallback = icon_fallback(node.kind)?;
    let words = format!("{} {}", node.label, node.tech.as_deref().unwrap_or(""));
    crate::icons::pick(&words, fallback)
}

/// Characters per line that fit a card at [`NODE_FONT`].
const LINE_CHARS: usize = 24;

/// Words into lines of at most `width` characters (a longer word is cut).
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let word: String = word.chars().take(width).collect();
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// At most `max` lines; the last kept line ends in "…" when text was dropped.
fn clip(mut lines: Vec<String>, max: usize, width: usize) -> Vec<String> {
    if lines.len() > max {
        lines.truncate(max);
        let last = lines.last_mut().expect("max > 0");
        let mut cut: String = last.chars().take(width.saturating_sub(1)).collect();
        cut.push('…');
        *last = cut;
    }
    lines
}

/// A card's text, fitted to the card: the label on up to two lines, the tech
/// on one, cut with "…" when longer (the spec keeps the full text).
fn node_text(node: &NodeSpec) -> String {
    let mut lines = clip(wrap(&node.label, LINE_CHARS), 2, LINE_CHARS);
    if let Some(tech) = &node.tech {
        lines.extend(clip(wrap(tech, LINE_CHARS), 1, LINE_CHARS));
    }
    lines.join("\n")
}

/// Advice for the agent about a spec that will draw poorly: text that had to
/// be shortened, boxes with too many arrows, and pairs joined twice. Shown in
/// `diagram_put`'s answer; never a refusal.
pub fn hints(spec: &DiagramSpec) -> Vec<String> {
    let mut out = Vec::new();
    let long: Vec<&str> = spec
        .nodes
        .iter()
        .filter(|n| node_text(n).contains('…'))
        .map(|n| n.id.as_str())
        .collect();
    if !long.is_empty() {
        out.push(format!(
            "Shortened to fit their boxes: {}. Keep labels to a few words and `tech` to one short phrase.",
            long.join(", ")
        ));
    }
    let mut degree: HashMap<&str, usize> = HashMap::new();
    let mut pairs: HashSet<(&str, &str)> = HashSet::new();
    let mut doubled = Vec::new();
    for e in &spec.edges {
        *degree.entry(e.from.as_str()).or_default() += 1;
        *degree.entry(e.to.as_str()).or_default() += 1;
        let key = if e.from < e.to { (e.from.as_str(), e.to.as_str()) } else { (e.to.as_str(), e.from.as_str()) };
        if !pairs.insert(key) {
            doubled.push(format!("{} ↔ {}", key.0, key.1));
        }
    }
    let mut busy: Vec<(&str, usize)> = degree.into_iter().filter(|(_, d)| *d > 8).collect();
    busy.sort();
    if !busy.is_empty() {
        out.push(format!(
            "Busy boxes ({}): over 8 arrows makes a tangle. Merge similar targets into one box, or draw the detail as its own diagram.",
            busy.iter().map(|(id, d)| format!("{id} has {d}")).collect::<Vec<_>>().join(", ")
        ));
    }
    if !doubled.is_empty() {
        out.push(format!("Joined more than once: {}. Use one arrow with a combined label (\"reads + writes\").", doubled.join(", ")));
    }
    if spec.nodes.len() > 30 {
        out.push(format!("{} boxes is a lot for one picture; 15–30 reads best.", spec.nodes.len()));
    }
    out
}

/// Shape, stroke, fill and stroke style for a kind.
fn style(kind: NodeKind) -> (&'static str, &'static str, &'static str, &'static str) {
    match kind {
        NodeKind::Service => ("rectangle", "#1971c2", "#ffffff", "solid"),
        NodeKind::Endpoint => ("rectangle", "#2f9e44", "#ffffff", "solid"),
        NodeKind::Database => ("ellipse", "#9c36b5", "#ffffff", "solid"),
        NodeKind::Queue => ("rectangle", "#e8590c", "#ffffff", "dashed"),
        NodeKind::Client => ("rectangle", "#495057", "#ffffff", "solid"),
        NodeKind::External => ("rectangle", "#868e96", "#ffffff", "dashed"),
        NodeKind::Task => ("rectangle", "#6741d9", "#ffffff", "solid"),
        NodeKind::Component => ("rectangle", "#1971c2", "#ffffff", "solid"),
        NodeKind::Note => ("rectangle", "#f08c00", "#fff3bf", "solid"),
        NodeKind::Function => ("rectangle", "#0c8599", "#ffffff", "solid"),
    }
}

/// Excalidraw skeletons for a checked spec: one labelled shape per node,
/// then one bound, labelled arrow per edge. Service and endpoint nodes carry
/// the Canvas block tags (`kiteApiNode`, unlinked); other kinds carry
/// `kiteAgentNode`. An arrow between two API blocks is a `kiteEdge` with
/// its verb; any other arrow is `kiteAgentEdge`.
pub fn skeleton(spec: &DiagramSpec) -> Vec<Value> {
    let placed = layout(spec);
    let mut elements = Vec::with_capacity(spec.nodes.len() + spec.edges.len());
    let mut kinds = HashMap::new();
    let mut at = HashMap::new();
    for (node, p) in spec.nodes.iter().zip(&placed) {
        kinds.insert(node.id.as_str(), node.kind);
        at.insert(node.id.as_str(), *p);
        let (shape, stroke, fill, stroke_style) = style(node.kind);
        let text = node_text(node);
        let custom = node_custom(node);
        let mut el = json!({
            "type": shape, "id": node_element_id(&node.id),
            "x": p.x, "y": p.y, "width": p.width, "height": p.height,
            "strokeColor": stroke, "backgroundColor": fill, "fillStyle": "solid", "strokeStyle": stroke_style,
            "roughness": 0,
            "label": { "text": text, "fontSize": 16, "fontFamily": FONT },
            "customData": custom,
        });
        if shape == "rectangle" {
            el["roundness"] = json!({ "type": 3 });
        }
        elements.push(el);
    }
    for (i, edge) in spec.edges.iter().enumerate() {
        let (a, b) = (at[edge.from.as_str()], at[edge.to.as_str()]);
        // Start at the source's centre; Excalidraw moves both ends onto the bound shapes.
        let (sx, sy) = (a.x + a.width / 2.0, a.y + a.height / 2.0);
        let (tx, ty) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
        let edge_id = format!("e{}", i + 1);
        let custom = if is_api(kinds[edge.from.as_str()]) && is_api(kinds[edge.to.as_str()]) {
            json!({ "kiteEdge": true, "edgeId": edge_id, "verb": edge.verb.as_str() })
        } else {
            json!({ "kiteAgentEdge": true, "edgeId": edge_id, "verb": edge.verb.as_str() })
        };
        elements.push(json!({
            "type": "arrow", "id": format!("a-{edge_id}"),
            "x": sx, "y": sy, "width": tx - sx, "height": ty - sy,
            "strokeColor": "#495057", "roughness": 0,
            "start": { "id": node_element_id(&edge.from) },
            "end": { "id": node_element_id(&edge.to) },
            "label": { "text": edge.label.clone().unwrap_or_else(|| edge.verb.as_str().to_string()), "fontSize": 14, "fontFamily": FONT },
            "customData": custom,
        }));
    }
    elements
}

/// A stable number for roughjs / version nonces, derived from an id so a
/// recompile of the same spec produces byte-identical elements.
fn stable_seed(id: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash & 0x7fff_ffff
}

/// Fractional-index strings in array order. Excalidraw accepts `a0…az`, then
/// `b00…bzz` (3,906 in all); a full diagram with icons is about 700 elements.
fn element_index(i: usize) -> String {
    const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    if i < DIGITS.len() {
        format!("a{}", DIGITS[i] as char)
    } else {
        let n = i - DIGITS.len();
        format!("b{}{}", DIGITS[n / DIGITS.len()] as char, DIGITS[n % DIGITS.len()] as char)
    }
}

/// Base fields every Excalidraw element carries. Type-specific fields are added
/// by the caller; `boundElements` is overridden for text.
fn element_base(
    id: &str,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    stroke: &str,
    fill: &str,
    stroke_style: &str,
    index: &str,
    custom: &Value,
) -> serde_json::Map<String, Value> {
    let seed = stable_seed(id);
    let mut el = serde_json::Map::new();
    el.insert("id".into(), json!(id));
    el.insert("x".into(), json!(x));
    el.insert("y".into(), json!(y));
    el.insert("width".into(), json!(width));
    el.insert("height".into(), json!(height));
    el.insert("angle".into(), json!(0));
    el.insert("strokeColor".into(), json!(stroke));
    el.insert("backgroundColor".into(), json!(fill));
    el.insert("fillStyle".into(), json!("solid"));
    el.insert("strokeWidth".into(), json!(2));
    el.insert("strokeStyle".into(), json!(stroke_style));
    el.insert("roughness".into(), json!(0));
    el.insert("opacity".into(), json!(100));
    el.insert("groupIds".into(), json!([]));
    el.insert("frameId".into(), Value::Null);
    el.insert("roundness".into(), Value::Null);
    el.insert("seed".into(), json!(seed));
    el.insert("version".into(), json!(1));
    el.insert("versionNonce".into(), json!(seed));
    el.insert("isDeleted".into(), json!(false));
    el.insert("boundElements".into(), json!([]));
    el.insert("updated".into(), json!(ELEMENT_TIME));
    el.insert("created".into(), json!(ELEMENT_TIME));
    el.insert("link".into(), Value::Null);
    el.insert("locked".into(), json!(false));
    el.insert("index".into(), json!(index));
    el.insert("customData".into(), custom.clone());
    el
}

/// Approximate bound-text size. Height is exact for the chosen font/line
/// height; width is an estimate because the real metric needs a canvas. With
/// `textAlign: center`, a width that is off by a little stays visually centered.
fn text_size(text: &str, font: f64) -> (f64, f64) {
    let lines = text.lines().count().max(1) as f64;
    let widest = text
        .lines()
        .map(|line| (line.chars().count() as f64 * font * 0.6).max(font))
        .fold(font, f64::max);
    (widest.ceil(), (font * 1.25 * lines).ceil())
}

/// A centered label bound to a shape or an arrow; with `bottom`, it sits at
/// the bottom of its container instead of the middle.
fn text_element(
    id: &str,
    container: &str,
    text: &str,
    font: f64,
    x: f64,
    y: f64,
    stroke: &str,
    index: &str,
    label_position: Option<f64>,
    bottom: Option<f64>,
) -> Value {
    let (width, height) = text_size(text, font);
    // `bottom` is the container's lower edge: the label then sits on it
    // (Excalidraw's `verticalAlign: bottom`), leaving room for an icon above.
    let top = match bottom {
        Some(edge) => edge - TEXT_PAD - height,
        None => y - height / 2.0,
    };
    let mut el = element_base(
        id,
        x - width / 2.0,
        top,
        width,
        height,
        stroke,
        "transparent",
        "solid",
        index,
        &json!({ "kiteLabel": true }),
    );
    el.insert("type".into(), json!("text"));
    el.insert("roundness".into(), Value::Null);
    el.insert("boundElements".into(), Value::Null);
    el.insert("fontSize".into(), json!(font));
    el.insert("fontFamily".into(), json!(FONT));
    el.insert("text".into(), json!(text));
    el.insert("originalText".into(), json!(text));
    el.insert("textAlign".into(), json!("center"));
    el.insert("verticalAlign".into(), json!(if bottom.is_some() { "bottom" } else { "middle" }));
    el.insert("containerId".into(), json!(container));
    el.insert("lineHeight".into(), json!(1.25));
    el.insert("autoResize".into(), json!(true));
    el.insert("baseFontSize".into(), Value::Null);
    el.insert("labelPosition".into(), label_position.map_or(Value::Null, |p| json!(p)));
    Value::Object(el)
}

/// Compile a checked spec into a real Excalidraw scene.
///
/// This is deliberately a small emitter for the subset Kite produces: a
/// rectangle/ellipse per node with a centered bound label, then a straight
/// bound arrow per edge with a label. It does not try to be
/// `convertToExcalidrawElements`; it emits the same element model from Rust so
/// the stored artifact is readable without a browser.
pub fn scene(spec: &DiagramSpec) -> Vec<Value> {
    let placed = layout(spec);
    let mut at: HashMap<&str, &Placed> = HashMap::new();
    let mut kinds: HashMap<&str, NodeKind> = HashMap::new();
    for (node, position) in spec.nodes.iter().zip(&placed) {
        at.insert(node.id.as_str(), position);
        kinds.insert(node.id.as_str(), node.kind);
    }

    // Every arrow id that starts or ends at a node, so the node's
    // `boundElements` can list them (Excalidraw's binding is bidirectional).
    let mut node_arrows: HashMap<&str, Vec<String>> = HashMap::new();
    for (i, edge) in spec.edges.iter().enumerate() {
        let arrow = format!("a-e{}", i + 1);
        node_arrows.entry(edge.from.as_str()).or_default().push(arrow.clone());
        node_arrows.entry(edge.to.as_str()).or_default().push(arrow);
    }

    // Three layers, bottom to top: group boxes, cards, arrows. An arrow that
    // passes a card is drawn over it, so it never looks like it starts there.
    // Indices are given in that final order at the end.
    let mut boxes: Vec<Value> = Vec::new();
    let mut arrows: Vec<Value> = Vec::new();
    let mut cards: Vec<Value> = Vec::with_capacity(spec.nodes.len() * 6);
    const LATER: &str = "";

    for (g, name) in groups(spec).into_iter().enumerate() {
        let members: Vec<&Placed> = (0..spec.nodes.len())
            .filter(|&j| spec.nodes[j].group.as_deref() == Some(name))
            .map(|j| &placed[j])
            .collect();
        let x0 = members.iter().map(|p| p.x).fold(f64::MAX, f64::min) - FRAME_PAD;
        let y0 = members.iter().map(|p| p.y).fold(f64::MAX, f64::min) - FRAME_PAD - GROUP_LABEL;
        let x1 = members.iter().map(|p| p.x + p.width).fold(f64::MIN, f64::max) + FRAME_PAD;
        let y1 = members.iter().map(|p| p.y + p.height).fold(f64::MIN, f64::max) + FRAME_PAD;
        let id = format!("g-{}", g + 1);
        let mut el = element_base(&id, x0, y0, x1 - x0, y1 - y0, "#dee2e6", "#f8f9fa", "solid", LATER, &json!({ "kiteGroup": name }));
        el.insert("type".into(), json!("rectangle"));
        el.insert("roundness".into(), json!({ "type": 3 }));
        el.insert("strokeWidth".into(), json!(1));
        el.insert("groupIds".into(), json!([format!("{id}-all")]));
        boxes.push(Value::Object(el));
        // The group's name, inside its top-left corner (free text, grouped with the box).
        let (w, h) = text_size(name, 14.0);
        let mut label = element_base(&format!("{id}-name"), x0 + 14.0, y0 + 12.0, w, h, "#868e96", "transparent", "solid", LATER, &json!({ "kiteGroup": name, "kiteGroupLabel": true }));
        label.insert("type".into(), json!("text"));
        label.insert("boundElements".into(), Value::Null);
        label.insert("fontSize".into(), json!(14.0));
        label.insert("fontFamily".into(), json!(FONT));
        label.insert("text".into(), json!(name));
        label.insert("originalText".into(), json!(name));
        label.insert("textAlign".into(), json!("left"));
        label.insert("verticalAlign".into(), json!("top"));
        label.insert("containerId".into(), Value::Null);
        label.insert("lineHeight".into(), json!(1.25));
        label.insert("autoResize".into(), json!(true));
        label.insert("groupIds".into(), json!([format!("{id}-all")]));
        boxes.push(Value::Object(label));
    }

    for (node, position) in spec.nodes.iter().zip(&placed) {
        let (shape, stroke, fill, stroke_style) = style(node.kind);
        let icon = node_icon(node);
        // With an icon every box is a rounded card: the icon says what it is.
        let shape = if icon.is_some() { "rectangle" } else { shape };
        let node_id = node_element_id(&node.id);
        let group = format!("g-{node_id}");
        let text_id = format!("t-{node_id}");
        let text = node_text(node);
        let cx = position.x + position.width / 2.0;
        let cy = position.y + position.height / 2.0;

        let custom = node_custom(node);
        let mut bound = vec![json!({ "id": text_id, "type": "text" })];
        for arrow in node_arrows.get(node.id.as_str()).into_iter().flatten() {
            bound.push(json!({ "id": arrow, "type": "arrow" }));
        }
        let mut el = element_base(&node_id, position.x, position.y, position.width, position.height, stroke, fill, stroke_style, LATER, &custom);
        el.insert("type".into(), json!(shape));
        if shape == "rectangle" {
            el.insert("roundness".into(), json!({ "type": 3 }));
        }
        el.insert("boundElements".into(), json!(bound));
        if icon.is_some() {
            el.insert("groupIds".into(), json!([group]));
        }
        cards.push(Value::Object(el));
        cards.push(text_element(&text_id, &node_id, &text, NODE_FONT, cx, cy, INK, LATER, None, icon.map(|_| position.y + position.height)));

        // The kit icon, above the label and grouped with the card so they move together.
        if let Some(slug) = icon {
            let prefix = format!("i-{node_id}");
            for mut part in crate::icons::elements(slug, cx - ICON / 2.0, position.y + ICON_TOP, ICON, &prefix) {
                part["groupIds"] = json!([prefix, group]);
                cards.push(part);
            }
        }
    }

    // Arrows are routed in flow coordinates (`f` along the layers, `c` across
    // them) and turned back into x/y at the end, so `lr` and `tb` share one router.
    let lr = spec.layout == Layout::Lr;
    let f0 = |p: &Placed| if lr { p.x } else { p.y };
    let f1 = |p: &Placed| if lr { p.x + p.width } else { p.y + p.height };
    let c0 = |p: &Placed| if lr { p.y } else { p.x };
    let c1 = |p: &Placed| if lr { p.y + p.height } else { p.x + p.width };
    let cmid = |p: &Placed| (c0(p) + c1(p)) / 2.0;
    let xy = |f: f64, c: f64| if lr { [f, c] } else { [c, f] };
    let across = if lr { NODE_H + ROW_GAP } else { NODE_W + ROW_GAP };
    let mut column_starts: Vec<f64> = placed.iter().map(f0).collect();
    column_starts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    column_starts.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    let slots = placed.iter().map(|p| ((c0(p) / across).round() as i64) + 1).max().unwrap_or(1);

    // Ports: a box's forward arrows all leave from the middle of its far side
    // and share one trunk (a spine in the gap, one channel across columns),
    // branching to each target like an org chart. They enter a target at
    // points spread along its near side, ordered by where the source sits, so
    // arrows from different boxes never land on one point.
    let forward = |a: &Placed, b: &Placed| f0(b) > f1(a) + 1.0;
    let mut out_of: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut into: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, e) in spec.edges.iter().enumerate() {
        if let (Some(a), Some(b)) = (at.get(e.from.as_str()), at.get(e.to.as_str())) {
            if forward(a, b) {
                out_of.entry(e.from.as_str()).or_default().push(i);
                into.entry(e.to.as_str()).or_default().push(i);
            }
        }
    }
    let mut port_out = vec![0.5f64; spec.edges.len()];
    let mut port_in = vec![0.5f64; spec.edges.len()];
    out_of.clear();
    let node_ix: HashMap<&str, usize> = spec.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let mut labelled: HashSet<(&str, String)> = HashSet::new();
    for (list, ports, other_end) in [(&mut out_of, &mut port_out, true), (&mut into, &mut port_in, false)] {
        for edges in list.values_mut() {
            edges.sort_by(|&x, &y| {
                let key = |i: usize| {
                    let e = &spec.edges[i];
                    let other = if other_end { &e.to } else { &e.from };
                    (cmid(at[other.as_str()]), i)
                };
                let (kx, ky) = (key(x), key(y));
                kx.0.partial_cmp(&ky.0).unwrap_or(std::cmp::Ordering::Equal).then(kx.1.cmp(&ky.1))
            });
            let k = edges.len() as f64;
            for (n, &i) in edges.iter().enumerate() {
                ports[i] = (n as f64 + 1.0) / (k + 1.0);
            }
        }
    }

    for (i, edge) in spec.edges.iter().enumerate() {
        let (Some(a), Some(b)) = (at.get(edge.from.as_str()), at.get(edge.to.as_str())) else {
            continue;
        };
        const GAP: f64 = 6.0;
        // Each source box gets its own lane (of nine) in gaps and channels: its
        // arrows share one trunk, and trunks of different boxes sit side by side.
        let lane = (node_ix[edge.from.as_str()] % 9) as f64 - 4.0;
        let jitter = lane * 7.0;
        let channel_lane = lane * 5.0;
        let (points, start_fixed, end_fixed): (Vec<[f64; 2]>, [f64; 2], [f64; 2]) = if forward(a, b) {
            let (po, pi) = (port_out[i], port_in[i]);
            let cs = c0(a) + po * (c1(a) - c0(a));
            let ct = c0(b) + pi * (c1(b) - c0(b));
            let (fs, ft) = (f1(a) + GAP, f0(b) - GAP);
            let skips = column_starts.iter().any(|&col| col > f0(a) + 0.5 && col < f0(b) - 0.5);
            let mut pts: Vec<[f64; 2]> = if !skips {
                // Next column: turn once, in the empty gap between the two.
                let gm = ((f1(a) + f0(b)) / 2.0 + jitter).round();
                if (cs - ct).abs() < 1.0 {
                    vec![xy(fs, cs), xy(ft, ct)]
                } else {
                    vec![xy(fs, cs), xy(gm, cs), xy(gm, ct), xy(ft, ct)]
                }
            } else {
                // Across columns: out into the gap, along the channel between
                // card rows nearest the source (one trunk for all its long
                // arrows; no card sits in a channel), into the gap before the
                // target, then in.
                let g1 = (f1(a) + LAYER_GAP / 2.0 + jitter).round();
                let g2 = (f0(b) - LAYER_GAP / 2.0 + jitter).round();
                let want = cs;
                let channel = (1..slots.max(2))
                    .map(|k| k as f64 * across - ROW_GAP / 2.0)
                    .min_by(|x, y| (x - want).abs().partial_cmp(&(y - want).abs()).unwrap_or(std::cmp::Ordering::Equal))
                    .unwrap_or(-ROW_GAP / 2.0)
                    + channel_lane;
                vec![xy(fs, cs), xy(g1, cs), xy(g1, channel), xy(g2, channel), xy(g2, ct), xy(ft, ct)]
            };
            pts.dedup_by(|p, q| (p[0] - q[0]).abs() < 0.5 && (p[1] - q[1]).abs() < 0.5);
            let fixed = |side: f64, along: f64| if lr { [side, along] } else { [along, side] };
            (pts, fixed(1.0, po), fixed(0.0, pi))
        } else {
            // Backwards, or within one column: leave by the side facing the
            // way back, run in the gap beside the column and along the channel
            // nearest the middle, and come in by the target's far side, so this
            // arrow never cuts through cards either.
            let same_column = (f0(a) - f0(b)).abs() < 0.5;
            let cs = cmid(a);
            let ct = cmid(b);
            let want = (cs + ct) / 2.0;
            let channel = (1..slots.max(2))
                .map(|k| k as f64 * across - ROW_GAP / 2.0)
                .min_by(|x, y| (x - want).abs().partial_cmp(&(y - want).abs()).unwrap_or(std::cmp::Ordering::Equal))
                .unwrap_or(-ROW_GAP / 2.0)
                + channel_lane;
            let fixed = |side: f64, along: f64| if lr { [side, along] } else { [along, side] };
            if same_column {
                let g = (f1(a) + LAYER_GAP / 2.0 + jitter).round();
                let pts = vec![xy(f1(a) + GAP, cs), xy(g, cs), xy(g, ct), xy(f1(b) + GAP, ct)];
                (pts, fixed(1.0, 0.5), fixed(1.0, 0.5))
            } else {
                let ga = (f0(a) - LAYER_GAP / 2.0 + jitter).round();
                let gb = (f1(b) + LAYER_GAP / 2.0 + jitter).round();
                let mut pts = vec![xy(f0(a) - GAP, cs), xy(ga, cs), xy(ga, channel), xy(gb, channel), xy(gb, ct), xy(f1(b) + GAP, ct)];
                pts.dedup_by(|p, q| (p[0] - q[0]).abs() < 0.5 && (p[1] - q[1]).abs() < 0.5);
                (pts, fixed(0.0, 0.5), fixed(1.0, 0.5))
            }
        };

        let edge_id = format!("e{}", i + 1);
        let arrow_id = format!("a-{edge_id}");
        let label_id = format!("t-{arrow_id}");
        let from_api = kinds.get(edge.from.as_str()).copied().is_some_and(is_api);
        let to_api = kinds.get(edge.to.as_str()).copied().is_some_and(is_api);
        let custom = if from_api && to_api {
            json!({ "kiteEdge": true, "edgeId": edge_id, "verb": edge.verb.as_str() })
        } else {
            json!({ "kiteAgentEdge": true, "edgeId": edge_id, "verb": edge.verb.as_str() })
        };
        let [sx, sy] = points[0];
        let rel: Vec<[f64; 2]> = points.iter().map(|p| [p[0] - sx, p[1] - sy]).collect();
        let span = |k: usize| {
            let lo = rel.iter().map(|p| p[k]).fold(f64::MAX, f64::min);
            let hi = rel.iter().map(|p| p[k]).fold(f64::MIN, f64::max);
            hi - lo
        };
        let mut el = element_base(&arrow_id, sx, sy, span(0), span(1), "#495057", "transparent", "solid", LATER, &custom);
        el.insert("type".into(), json!("arrow"));
        el.insert("points".into(), json!(rel));
        el.insert("startBinding".into(), json!({
            "elementId": node_element_id(&edge.from), "fixedPoint": start_fixed, "mode": "orbit"
        }));
        el.insert("endBinding".into(), json!({
            "elementId": node_element_id(&edge.to), "fixedPoint": end_fixed, "mode": "orbit"
        }));
        el.insert("startArrowhead".into(), Value::Null);
        el.insert("endArrowhead".into(), json!("arrow"));
        el.insert("elbowed".into(), json!(false));
        // Sibling arrows (same source) with the same label show it once.
        let label = edge.label.clone().unwrap_or_else(|| edge.verb.as_str().to_string());
        let show_label = labelled.insert((edge.from.as_str(), label.clone()));
        el.insert("boundElements".into(), if show_label { json!([{ "id": label_id, "type": "text" }]) } else { json!([]) });
        arrows.push(Value::Object(el));
        if !show_label {
            continue;
        }

        // The label sits on the last run, into the target: each target port is
        // its own height, so labels of arrows sharing a source don't stack, and
        // that run is always in an empty gap. `labelPosition` is Excalidraw's
        // fraction of the whole path, so the Canvas keeps it there.
        let seg_len = |w: &[[f64; 2]]| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
        let lengths: Vec<f64> = points.windows(2).map(seg_len).collect();
        let total: f64 = lengths.iter().sum::<f64>().max(1.0);
        let last = lengths.len() - 1;
        let before: f64 = lengths[..last].iter().sum();
        let at_t = ((before + lengths[last] / 2.0) / total).clamp(0.0, 1.0);
        let (p, q) = (points[last], points[last + 1]);
        arrows.push(text_element(&label_id, &arrow_id, &label, 12.0, (p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0, "#495057", LATER, Some(at_t), None));
    }

    let mut elements: Vec<Value> = boxes.into_iter().chain(cards).chain(arrows).collect();
    for (i, el) in elements.iter_mut().enumerate() {
        el["index"] = json!(element_index(i));
    }
    elements
}

/// A v2 body from a Board-edited scene. `spec_current` is false when the
/// person changed the drawing, so an agent is told to replace the spec rather
/// than trust the old one.
pub fn scene_body(
    spec: &DiagramSpec,
    elements: Vec<Value>,
    app_state: Value,
    files: Value,
    by: &str,
    spec_current: bool,
) -> Result<String> {
    if elements.len() > MAX_ELEMENTS {
        return Err(OrgError::invalid(format!(
            "A diagram is limited to {MAX_ELEMENTS} elements; split it"
        )));
    }
    check_scene_files(&files)?;
    let body = DiagramBody {
        kind: SCENE_KIND.to_string(),
        version: 2,
        spec: spec.clone(),
        skeleton: skeleton(spec),
        scene: Some(VisualScene { elements, app_state, files }),
        origin: Origin { by: by.into(), spec_current },
    };
    serde_json::to_string(&body).map_err(|e| OrgError::invalid(format!("Can't store the diagram: {e}")))
}

/// The stored body for a checked spec: [`DiagramBody`] as JSON (v2: spec,
/// skeletons and a real scene).
pub fn body(spec: &DiagramSpec) -> String {
    scene_body(
        spec,
        scene(spec),
        json!({ "viewBackgroundColor": "#ffffff", "gridSize": null }),
        json!({}),
        "agent",
        true,
    )
    .expect("a checked spec compiles into a storable body")
}

/// A transient plan graph: one task box per plan item, an edge for every
/// `dependsOn`. Used by the Inbox's "View as diagram" preview; it is never
/// stored as a document.
pub fn plan_spec(title: &str, items: &[(String, Vec<usize>)]) -> DiagramSpec {
    let nodes = items
        .iter()
        .enumerate()
        .map(|(i, (text, _))| NodeSpec {
            id: format!("p{i}"),
            label: format!("{}. {}", i + 1, text)
                .chars()
                .take(MAX_LABEL)
                .collect(),
            kind: NodeKind::Task,
            tech: None,
            target: None,
            group: None,
        })
        .collect();
    let mut edges = Vec::new();
    for (i, (_, deps)) in items.iter().enumerate() {
        for dep in deps {
            if *dep < items.len() && *dep != i {
                edges.push(EdgeSpec {
                    from: format!("p{dep}"),
                    to: format!("p{i}"),
                    verb: Verb::Watches,
                    label: Some("waits".into()),
                });
            }
        }
    }
    DiagramSpec {
        title: title.chars().take(MAX_LABEL).collect(),
        layout: Layout::Tb,
        nodes,
        edges,
    }
}

/// One bounded, human/agent-readable line for a diagram: `A → B (verb); …`.
/// Uses labels rather than ids, so it can sit in a prompt or a list row without
/// the agent having to call `diagram_get`. Falls back to node labels when the
/// diagram has no edges. Never includes coordinates.
pub fn outline(spec: &DiagramSpec) -> String {
    /// Longest outline kept, in characters.
    const MAX_OUTLINE: usize = 600;
    const MAX_EDGES: usize = 12;
    let labels: HashMap<&str, &str> = spec
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.label.as_str()))
        .collect();
    let mut parts: Vec<String> = spec
        .edges
        .iter()
        .take(MAX_EDGES)
        .map(|e| {
            let from = labels.get(e.from.as_str()).copied().unwrap_or(&e.from);
            let to = labels.get(e.to.as_str()).copied().unwrap_or(&e.to);
            let what = e.label.as_deref().unwrap_or_else(|| e.verb.as_str());
            format!("{from} → {to} ({what})")
        })
        .collect();
    if parts.is_empty() {
        parts = spec
            .nodes
            .iter()
            .take(MAX_EDGES)
            .map(|n| n.label.clone())
            .collect();
    }
    let mut out = parts.join("; ");
    if spec.edges.len() > MAX_EDGES {
        out.push_str("; …");
    }
    if out.chars().count() > MAX_OUTLINE {
        out = out.chars().take(MAX_OUTLINE - 1).collect::<String>();
        out.push('…');
    }
    out
}

/// Text a diagram contributes to search: its title and the labels a person
/// reads on the canvas. Raw element JSON, coordinates and seeds are deliberately
/// absent. `None` when the body isn't a diagram.
pub fn search_text(body: &str) -> Option<String> {
    /// Longest search text kept for one diagram, in characters.
    pub const MAX_SEARCH_TEXT: usize = 4_000;
    let parsed = read_body(body).ok()?;
    let mut parts = vec![parsed.spec.title.clone()];
    match &parsed.scene {
        // A Canvas-edited scene is the truth; the stored spec may be stale.
        Some(scene) => parts.push(scene_text(&scene.elements)),
        None => {
            for node in &parsed.spec.nodes {
                parts.push(node.label.clone());
                if let Some(tech) = &node.tech {
                    parts.push(tech.clone());
                }
            }
            for edge in &parsed.spec.edges {
                parts.push(
                    edge.label
                        .clone()
                        .unwrap_or_else(|| edge.verb.as_str().to_string()),
                );
            }
        }
    }
    let mut out = String::new();
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str(" · ");
        }
        out.push_str(part);
        if out.chars().count() >= MAX_SEARCH_TEXT {
            break;
        }
    }
    Some(out.chars().take(MAX_SEARCH_TEXT).collect())
}

/// Bound text by container element id, so a scene can be read without the spec.
fn bound_texts(elements: &[Value]) -> HashMap<&str, &str> {
    let mut out = HashMap::new();
    for el in elements {
        if el.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        if let (Some(container), Some(text)) = (
            el.get("containerId").and_then(Value::as_str),
            el.get("text").and_then(Value::as_str),
        ) {
            out.insert(container, text);
        }
    }
    out
}

fn node_id(el: &Value) -> Option<&str> {
    let custom = el.get("customData")?;
    if custom.get("kiteApiNode").and_then(Value::as_bool) == Some(true)
        || custom.get("kiteAgentNode").and_then(Value::as_bool) == Some(true)
    {
        el.get("id").and_then(Value::as_str)
    } else {
        None
    }
}

fn is_edge(el: &Value) -> bool {
    let custom = el.get("customData");
    custom.is_some_and(|c| {
        c.get("kiteEdge").and_then(Value::as_bool) == Some(true)
            || c.get("kiteAgentEdge").and_then(Value::as_bool) == Some(true)
    })
}

/// One bounded line from a scene: `A → B (verb); …`.
pub fn scene_outline(elements: &[Value]) -> String {
    const MAX_OUTLINE: usize = 600;
    const MAX_EDGES: usize = 12;
    let texts = bound_texts(elements);
    let mut labels: HashMap<&str, String> = HashMap::new();
    for el in elements {
        if let Some(id) = node_id(el) {
            let label = texts
                .get(id)
                .and_then(|t| t.lines().next())
                .map(str::to_string)
                .or_else(|| el.pointer("/customData/kind").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| id.to_string());
            labels.insert(id, label);
        }
    }
    let mut parts = Vec::new();
    for el in elements.iter().filter(|e| is_edge(e)) {
        let (Some(from), Some(to)) = (
            el.pointer("/startBinding/elementId").and_then(Value::as_str),
            el.pointer("/endBinding/elementId").and_then(Value::as_str),
        ) else {
            continue;
        };
        let from = labels.get(from).cloned().unwrap_or_else(|| from.to_string());
        let to = labels.get(to).cloned().unwrap_or_else(|| to.to_string());
        let what = el
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| texts.get(id))
            .map(|t| t.replace('\n', " "))
            .or_else(|| el.pointer("/customData/verb").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "calls".into());
        parts.push(format!("{from} → {to} ({what})"));
        if parts.len() == MAX_EDGES {
            break;
        }
    }
    if parts.is_empty() {
        parts = labels.values().take(MAX_EDGES).cloned().collect();
    }
    let mut out = parts.join("; ");
    if out.chars().count() > MAX_OUTLINE {
        out = out.chars().take(MAX_OUTLINE - 1).collect::<String>();
        out.push('…');
    }
    out
}

/// Every readable label in a scene (search/index text).
pub fn scene_text(elements: &[Value]) -> String {
    const MAX: usize = 4_000;
    let mut parts = Vec::new();
    for el in elements {
        // An icon's glyphs (λ, ƒ…) are drawing, not words.
        if el.pointer("/customData/kiteIcon").is_some() {
            continue;
        }
        if let Some(text) = el.get("text").and_then(Value::as_str) {
            parts.push(text.replace('\n', " "));
        }
        // A frame is a named view in Excalidraw; its name is searchable.
        if el.get("type").and_then(Value::as_str) == Some("frame") {
            if let Some(name) = el.get("name").and_then(Value::as_str) {
                parts.push(name.to_string());
            }
        }
        if let Some(label) = el.pointer("/customData/kiteRef/label").and_then(Value::as_str) {
            parts.push(label.to_string());
        }
    }
    let mut out = String::new();
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str(" · ");
        }
        out.push_str(part);
        if out.chars().count() >= MAX {
            break;
        }
    }
    out.chars().take(MAX).collect()
}

/// Nodes and edges as the scene actually contains them (not the possibly stale spec).
pub fn counts(body: &DiagramBody) -> (usize, usize) {
    match &body.scene {
        Some(scene) => (
            scene.elements.iter().filter(|e| node_id(e).is_some()).count(),
            scene.elements.iter().filter(|e| is_edge(e)).count(),
        ),
        None => (body.spec.nodes.len(), body.spec.edges.len()),
    }
}

/// One `customData.kiteRef` found in a stored body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneRef {
    pub element_id: String,
    pub kind: String,
    pub id: String,
}

/// Every link in a stored diagram (scene when present, v1 skeletons otherwise).
/// Deduplicated by element/type/id; the store mirrors these into `diagram_links`.
pub fn refs(body: &str) -> Vec<SceneRef> {
    let Ok(parsed) = read_body(body) else {
        return Vec::new();
    };
    let elements: Vec<&Value> = match &parsed.scene {
        Some(scene) => scene.elements.iter().collect(),
        None => parsed.skeleton.iter().collect(),
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for el in elements {
        let Some(reference) = el.pointer("/customData/kiteRef") else {
            continue;
        };
        let (Some(kind), Some(id), Some(element_id)) = (
            reference.get("type").and_then(Value::as_str),
            reference.get("id").and_then(Value::as_str),
            el.get("id").and_then(Value::as_str),
        ) else {
            continue;
        };
        if seen.insert((element_id.to_string(), kind.to_string(), id.to_string())) {
            out.push(SceneRef {
                element_id: element_id.to_string(),
                kind: kind.to_string(),
                id: id.to_string(),
            });
        }
    }
    out
}

/// The outline to show an agent or a list: the spec while it is current, the
/// scene after a Canvas edit.
pub fn outline_for(body: &DiagramBody) -> String {
    match (&body.scene, body.origin.spec_current) {
        (Some(scene), false) => scene_outline(&scene.elements),
        _ => outline(&body.spec),
    }
}

/// Reads a stored diagram body. Fails on anything that isn't one, so a
/// Markdown body can never be saved as a diagram document.
pub fn read_body(body: &str) -> Result<DiagramBody> {
    let parsed: DiagramBody = serde_json::from_str(body).map_err(|_| {
        OrgError::invalid("This isn't a Kite diagram; agents draw diagrams with diagram_put")
    })?;
    match parsed.kind.as_str() {
        BODY_KIND => {}
        SCENE_KIND => {
            let scene = parsed.scene.as_ref().ok_or_else(|| {
                OrgError::invalid("This Kite diagram has no scene; redraw it with diagram_put")
            })?;
            if scene.elements.len() > MAX_ELEMENTS {
                return Err(OrgError::invalid(format!(
                    "A diagram is limited to {MAX_ELEMENTS} elements; split it"
                )));
            }
            check_scene_files(&scene.files)?;
        }
        _ => {
            return Err(OrgError::invalid(
                "This isn't a Kite diagram; agents draw diagrams with diagram_put",
            ))
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(value: Value) -> DiagramSpec {
        parse_spec(&value).unwrap()
    }

    fn checkout() -> DiagramSpec {
        spec(json!({
            "title": "Checkout",
            "nodes": [
                { "id": "web", "label": "Web app", "kind": "client" },
                { "id": "api", "label": "Orders API", "kind": "service", "tech": "axum" },
                { "id": "pay", "label": "POST /pay", "kind": "endpoint" },
                { "id": "db", "label": "Postgres", "kind": "database" }
            ],
            "edges": [
                { "from": "web", "to": "api" },
                { "from": "api", "to": "pay", "verb": "forwards" },
                { "from": "api", "to": "db", "verb": "writes" }
            ]
        }))
    }

    #[test]
    fn defaults_fill_in_and_text_is_trimmed() {
        let s = spec(
            json!({ "title": "  T ", "nodes": [{ "id": "a", "label": " A " }, { "id": "b", "label": "B", "tech": "  " }], "edges": [{ "from": "a", "to": "b" }] }),
        );
        assert_eq!(s.title, "T");
        assert_eq!(s.layout, Layout::Lr);
        assert_eq!(
            (s.nodes[0].label.as_str(), s.nodes[0].kind),
            ("A", NodeKind::Service)
        );
        assert_eq!(s.nodes[1].tech, None);
        assert_eq!(s.edges[0].verb, Verb::Calls);
    }

    #[test]
    fn bad_specs_are_refused_with_a_reason() {
        let cases = [
            (
                json!({ "title": "", "nodes": [{ "id": "a", "label": "A" }] }),
                "title",
            ),
            (json!({ "title": "T", "nodes": [] }), "at least one node"),
            (
                json!({ "title": "T", "nodes": [{ "id": "A!", "label": "A" }] }),
                "isn't valid",
            ),
            (
                json!({ "title": "T", "nodes": [{ "id": "a", "label": "A" }, { "id": "a", "label": "B" }] }),
                "used twice",
            ),
            (
                json!({ "title": "T", "nodes": [{ "id": "a", "label": "A" }], "edges": [{ "from": "a", "to": "b" }] }),
                "isn't in nodes",
            ),
            (
                json!({ "title": "T", "nodes": [{ "id": "a", "label": "A" }], "edges": [{ "from": "a", "to": "a" }] }),
                "itself",
            ),
            (
                json!({ "title": "T", "nodes": [{ "id": "a", "label": "A", "kind": "robot" }] }),
                "isn't a diagram spec",
            ),
            (
                json!({ "title": "T", "nodes": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }], "edges": [{ "from": "a", "to": "b", "verb": "pokes" }] }),
                "isn't a diagram spec",
            ),
        ];
        for (value, needle) in cases {
            let err = parse_spec(&value).unwrap_err().to_string();
            assert!(err.contains(needle), "{value} → {err}");
        }
        let many: Vec<Value> = (0..=MAX_NODES)
            .map(|i| json!({ "id": format!("n{i}"), "label": "x" }))
            .collect();
        assert!(parse_spec(&json!({ "title": "T", "nodes": many })).is_err());
    }

    #[test]
    fn layers_follow_the_flow_left_to_right() {
        let s = checkout();
        let p = layout(&s);
        assert!(p[0].x < p[1].x, "web before api");
        assert!(p[1].x < p[2].x && p[1].x < p[3].x, "api before its targets");
        assert_eq!(p[2].x, p[3].x, "pay and db share a layer");
        assert_ne!(p[2].y, p[3].y);
    }

    #[test]
    fn top_to_bottom_swaps_the_axes() {
        let mut s = checkout();
        s.layout = Layout::Tb;
        let p = layout(&s);
        assert!(p[0].y < p[1].y && p[1].y < p[2].y);
        assert_eq!(p[2].y, p[3].y);
    }

    #[test]
    fn a_cycle_still_lays_out_and_is_deterministic() {
        let s = spec(
            json!({ "title": "Loop", "nodes": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }, { "id": "c", "label": "C" }],
            "edges": [{ "from": "a", "to": "b" }, { "from": "b", "to": "c" }, { "from": "c", "to": "a" }] }),
        );
        let p = layout(&s);
        assert!(p[0].x < p[1].x && p[1].x < p[2].x);
        assert_eq!(p, layout(&s));
    }

    #[test]
    fn skeleton_carries_canvas_tags() {
        let els = skeleton(&checkout());
        assert_eq!(els.len(), 7);
        let api = &els[1];
        assert_eq!(api["id"], "n-api");
        assert_eq!(api["label"]["text"], "Orders API\naxum");
        assert_eq!(
            api["customData"],
            json!({ "kiteApiNode": true, "nodeId": "api", "blockType": "service", "collectionId": null, "requestId": null })
        );
        assert_eq!(els[3]["type"], "ellipse");
        assert_eq!(els[3]["customData"]["kiteAgentNode"], true);
        // web (client) → api: not two API blocks, so not a runnable Canvas edge.
        assert_eq!(els[4]["customData"]["kiteAgentEdge"], true);
        // api → pay: both API blocks, a real Canvas edge with its verb.
        assert_eq!(
            els[5]["customData"],
            json!({ "kiteEdge": true, "edgeId": "e2", "verb": "forwards" })
        );
        assert_eq!(els[5]["start"]["id"], "n-api");
        assert_eq!(els[5]["end"]["id"], "n-pay");
        assert_eq!(els[6]["label"]["text"], "writes");
    }

    #[test]
    fn outline_uses_labels_and_stays_short() {
        let s = checkout();
        let text = outline(&s);
        assert!(text.contains("Web app → Orders API (calls)"));
        assert!(text.contains("Orders API → Postgres (writes)"));
        assert!(!text.contains("n-api"), "ids stay out of the outline");
        let flat = spec(json!({
            "title": "T",
            "nodes": [{ "id": "a", "label": "Only node" }]
        }));
        assert_eq!(outline(&flat), "Only node");
    }

    #[test]
    fn a_node_can_link_to_a_real_record() {
        let s = spec(json!({
            "title": "Checkout",
            "nodes": [{
                "id": "api", "label": "Orders API", "kind": "service",
                "ref": { "type": "task", "id": "task_1", "label": "KITE-42" }
            }],
            "edges": []
        }));
        assert_eq!(s.nodes[0].target.as_ref().unwrap().id, "task_1");
        let els = scene(&s);
        assert_eq!(els[0]["customData"]["kiteRef"]["type"], "task");
        assert_eq!(els[0]["customData"]["kiteRef"]["id"], "task_1");
        assert!(scene_text(&els).contains("KITE-42"));
        let links = refs(&body(&s));
        assert_eq!(links.len(), 1);
        assert_eq!((links[0].kind.as_str(), links[0].id.as_str()), ("task", "task_1"));
        let bad = json!({
            "title": "T",
            "nodes": [{ "id": "a", "label": "A", "ref": { "type": "robot", "id": "x" } }]
        });
        assert!(parse_spec(&bad).unwrap_err().to_string().contains("ref type"));
    }

    #[test]
    fn search_text_is_labels_not_element_json() {
        let s = checkout();
        let text = search_text(&body(&s)).unwrap();
        assert!(text.contains("Checkout"));
        assert!(text.contains("Orders API"));
        assert!(text.contains("axum"));
        assert!(text.contains("forwards"));
        assert!(!text.contains("kiteApiNode"), "raw customData must not be indexed");
        assert!(!text.contains("\"x\""), "coordinates must not be indexed");
        assert!(search_text("# Plan").is_none());
    }

    fn grouped() -> DiagramSpec {
        spec(json!({
            "title": "System",
            "nodes": [
                { "id": "web", "label": "Web", "kind": "client", "group": "Clients" },
                { "id": "app", "label": "Mobile", "kind": "client", "group": "Clients" },
                { "id": "api", "label": "API", "kind": "service", "group": "Backend" },
                { "id": "db", "label": "Postgres", "kind": "database", "group": "Data" },
                { "id": "fn", "label": "charge()", "kind": "function" },
                { "id": "pay", "label": "Stripe", "kind": "external" }
            ],
            "edges": [
                { "from": "web", "to": "api" },
                { "from": "app", "to": "api" },
                { "from": "api", "to": "db", "verb": "writes" },
                { "from": "api", "to": "fn" },
                { "from": "fn", "to": "pay" }
            ]
        }))
    }

    #[test]
    fn groups_become_lanes_that_never_overlap() {
        let s = grouped();
        assert_eq!(groups(&s), vec!["Clients", "Backend", "Data"]);
        let p = layout(&s);
        let span = |ids: &[usize]| {
            let left = ids.iter().map(|&i| p[i].x).fold(f64::MAX, f64::min);
            let right = ids.iter().map(|&i| p[i].x + p[i].width).fold(f64::MIN, f64::max);
            (left, right)
        };
        // Bands along the flow: Clients, Backend, Data, then the ungrouped boxes.
        let bands = [span(&[0, 1]), span(&[2]), span(&[3]), span(&[4]), span(&[5])];
        for w in bands.windows(2) {
            assert!(w[0].1 + 2.0 * FRAME_PAD < w[1].0, "bands {:?} and {:?} overlap", w[0], w[1]);
        }
        assert_eq!(p[0].x, p[1].x, "both clients share the first column");
        assert_eq!(layout(&s), p, "deterministic");
    }

    #[test]
    fn each_group_is_one_named_box_under_its_cards() {
        let els = scene(&grouped());
        let boxes: Vec<&Value> = els.iter().filter(|e| e["customData"]["kiteGroup"].is_string() && e["type"] == "rectangle").collect();
        let names: Vec<&str> = boxes.iter().map(|b| b["customData"]["kiteGroup"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Clients", "Backend", "Data"]);
        let inside = |f: &Value, n: &Value| {
            let (fx, fy) = (f["x"].as_f64().unwrap(), f["y"].as_f64().unwrap());
            let (fw, fh) = (f["width"].as_f64().unwrap(), f["height"].as_f64().unwrap());
            let (x, y) = (n["x"].as_f64().unwrap(), n["y"].as_f64().unwrap());
            x >= fx && y >= fy && x + n["width"].as_f64().unwrap() <= fx + fw && y + n["height"].as_f64().unwrap() <= fy + fh
        };
        let web = els.iter().find(|e| e["id"] == "n-web").unwrap();
        assert!(inside(boxes[0], web));
        // Bottom to top: group boxes, cards, then arrows (drawn over a card
        // they pass, never hidden behind it); indices follow that order.
        let pos = |pred: &dyn Fn(&Value) -> bool| els.iter().position(|e| pred(e)).unwrap();
        let first_arrow = pos(&|e| e["type"] == "arrow");
        let first_card = pos(&|e| e["id"] == "n-web");
        let last_box = els.iter().rposition(|e| e["customData"]["kiteGroup"].is_string()).unwrap();
        assert!(last_box < first_card && first_card < first_arrow);
        assert_eq!(web["backgroundColor"], "#ffffff");
        let idx: Vec<&str> = els.iter().map(|e| e["index"].as_str().unwrap()).collect();
        assert!(idx.windows(2).all(|w| w[0] < w[1]), "indices increase in array order");
        // The name is searchable; a function box has no icon.
        assert!(scene_text(&els).contains("Clients"));
        assert!(!els.iter().any(|e| e["groupIds"].as_array().is_some_and(|g| g.iter().any(|g| g == "i-n-fn"))));
        assert_eq!(counts_of(&els), (6, 5), "group boxes aren't counted as nodes");
    }

    fn counts_of(els: &[Value]) -> (usize, usize) {
        (els.iter().filter(|e| node_id(e).is_some()).count(), els.iter().filter(|e| is_edge(e)).count())
    }

    /// Every straight run of every arrow, in scene coordinates.
    fn runs(els: &[Value]) -> Vec<([f64; 2], [f64; 2], String)> {
        let mut out = Vec::new();
        for a in els.iter().filter(|e| e["type"] == "arrow") {
            let (x, y) = (a["x"].as_f64().unwrap(), a["y"].as_f64().unwrap());
            let pts: Vec<[f64; 2]> = a["points"].as_array().unwrap().iter().map(|p| [x + p[0].as_f64().unwrap(), y + p[1].as_f64().unwrap()]).collect();
            for w in pts.windows(2) {
                out.push((w[0], w[1], a["id"].as_str().unwrap().to_string()));
            }
        }
        out
    }

    #[test]
    fn arrows_run_in_gaps_and_never_through_a_card() {
        // A busy system: one client fanning out to services that each reach
        // stores and a vendor two columns away.
        let s = spec(json!({
            "title": "Busy",
            "nodes": [
                { "id": "app", "label": "App", "kind": "client", "group": "Clients" },
                { "id": "a", "label": "A", "kind": "service", "group": "Services" },
                { "id": "b", "label": "B", "kind": "service", "group": "Services" },
                { "id": "c", "label": "C", "kind": "service", "group": "Services" },
                { "id": "d1", "label": "D1", "kind": "database", "group": "Data" },
                { "id": "d2", "label": "D2", "kind": "database", "group": "Data" },
                { "id": "x", "label": "X", "kind": "external", "group": "Outside" }
            ],
            "edges": [
                { "from": "app", "to": "a" }, { "from": "app", "to": "b" }, { "from": "app", "to": "c" },
                { "from": "a", "to": "d1" }, { "from": "b", "to": "d2" }, { "from": "c", "to": "d1" },
                { "from": "a", "to": "x" }, { "from": "c", "to": "x" }, { "from": "app", "to": "d2" },
                { "from": "d1", "to": "b", "verb": "watches" }, { "from": "a", "to": "c" }
            ]
        }));
        let els = scene(&s);
        let cards: Vec<&Value> = els.iter().filter(|e| node_id(e).is_some()).collect();
        for (p, q, id) in runs(&els) {
            // Runs are horizontal or vertical (orthogonal routing).
            assert!((p[0] - q[0]).abs() < 0.5 || (p[1] - q[1]).abs() < 0.5, "{id} has a diagonal run {p:?} → {q:?}");
            for c in &cards {
                let (x0, y0) = (c["x"].as_f64().unwrap(), c["y"].as_f64().unwrap());
                let (x1, y1) = (x0 + c["width"].as_f64().unwrap(), y0 + c["height"].as_f64().unwrap());
                let (lx, hx) = (p[0].min(q[0]), p[0].max(q[0]));
                let (ly, hy) = (p[1].min(q[1]), p[1].max(q[1]));
                let crosses = lx < x1 - 1.0 && hx > x0 + 1.0 && ly < y1 - 1.0 && hy > y0 + 1.0;
                assert!(!crosses, "{id} runs through {} ({p:?} → {q:?})", c["id"]);
            }
        }
        // A box's forward arrows share one trunk out of one point…
        let starts: Vec<(f64, f64)> = els.iter().filter(|e| e["startBinding"]["elementId"] == "n-app").map(|e| (e["x"].as_f64().unwrap(), e["y"].as_f64().unwrap())).collect();
        assert!(starts.windows(2).all(|w| w[0] == w[1]), "one trunk: {starts:?}");
        // …and arrows from different boxes land at different points on a target.
        let ends: Vec<f64> = els
            .iter()
            .filter(|e| e["endBinding"]["elementId"] == "n-d1" && e["type"] == "arrow")
            .map(|e| e["endBinding"]["fixedPoint"][1].as_f64().unwrap())
            .collect();
        assert_eq!(ends.len(), 2);
        assert_ne!(ends[0], ends[1], "spread entry ports: {ends:?}");
        // Siblings with the same label show it once.
        let labels = els.iter().filter(|e| e["type"] == "text" && e["containerId"].as_str().is_some_and(|c| c.starts_with("a-"))).count();
        let arrows = els.iter().filter(|e| e["type"] == "arrow").count();
        assert!(labels < arrows, "repeated sibling labels are dropped ({labels} labels, {arrows} arrows)");
        assert_eq!(scene(&s), els, "deterministic");
    }

    #[test]
    fn long_text_is_fitted_and_the_agent_is_told() {
        let s = spec(json!({
            "title": "T",
            "nodes": [
                { "id": "jobs", "label": "Background jobs (kite-server) leases hosted flows routines social publish", "tech": "Rust · axum · tokio · SQLite · many more words", "kind": "service" },
                { "id": "db", "label": "DB", "kind": "database" }
            ],
            "edges": [{ "from": "jobs", "to": "db", "verb": "reads" }, { "from": "db", "to": "jobs", "verb": "watches" }]
        }));
        let text = node_text(&s.nodes[0]);
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(text.lines().all(|l| l.chars().count() <= LINE_CHARS), "{text}");
        assert!(text.contains('…'));
        let h = hints(&s);
        assert!(h.iter().any(|m| m.contains("Shortened") && m.contains("jobs")), "{h:?}");
        assert!(h.iter().any(|m| m.contains("more than once")), "{h:?}");
        assert!(hints(&checkout()).is_empty());
    }

    #[test]
    fn too_many_or_too_long_groups_are_refused() {
        let nodes: Vec<Value> = (0..13).map(|i| json!({ "id": format!("n{i}"), "label": "x", "group": format!("G{i}") })).collect();
        let err = parse_spec(&json!({ "title": "T", "nodes": nodes })).unwrap_err();
        assert!(err.to_string().contains("12 groups"));
        let long = "x".repeat(41);
        assert!(parse_spec(&json!({ "title": "T", "nodes": [{ "id": "a", "label": "a", "group": long }] })).is_err());
        let blank = parse_spec(&json!({ "title": "T", "nodes": [{ "id": "a", "label": "a", "group": "  " }] })).unwrap();
        assert_eq!(blank.nodes[0].group, None);
    }

    #[test]
    fn scene_is_a_real_bound_excalidraw_graph() {
        let s = checkout();
        let els = scene(&s);
        let shapes = els.iter().filter(|e| e.pointer("/customData/kiteIcon").is_none()).count();
        assert_eq!(shapes, 14, "4 nodes and 3 edges, each with a label");
        assert_eq!(els, scene(&s), "compiling the same spec is deterministic");

        let ids: HashSet<&str> = els.iter().filter_map(|e| e["id"].as_str()).collect();
        assert_eq!(ids.len(), els.len(), "element ids are unique");
        let base = [
            "id", "type", "x", "y", "width", "height", "angle", "strokeColor",
            "backgroundColor", "fillStyle", "strokeWidth", "strokeStyle",
            "roughness", "opacity", "groupIds", "frameId", "roundness", "seed",
            "version", "versionNonce", "isDeleted", "boundElements", "updated",
            "created", "link", "locked", "index", "customData",
        ];
        for el in &els {
            for key in base {
                assert!(el.get(key).is_some(), "{} is missing {key}", el["id"]);
            }
        }
        for (i, el) in els.iter().enumerate() {
            assert!(el.get("label").is_none(), "the skeleton's label is not an element field");
            assert!(el["index"].as_str().unwrap().starts_with('a'));
            if el["type"] == "text" && el.pointer("/customData/kiteIcon").is_none() {
                assert!(el["containerId"].is_string());
                assert!(el["text"].as_str().is_some_and(|t| !t.is_empty()));
                // Bound text sits immediately after its container.
                let container = el["containerId"].as_str().unwrap();
                assert_eq!(els[i - 1]["id"].as_str(), Some(container));
            }
        }

        // A shape lists both its label and the arrows bound to it.
        let api = els.iter().find(|e| e["id"] == "n-api").unwrap();
        let bound: Vec<&str> = api["boundElements"].as_array().unwrap().iter().filter_map(|b| b["type"].as_str()).collect();
        assert!(bound.contains(&"text"));
        assert!(bound.contains(&"arrow"));

        // The arrow is a real bound arrow with a midpoint label.
        let arrow = els.iter().find(|e| e["id"] == "a-e1").unwrap();
        assert_eq!(arrow["startBinding"]["elementId"], "n-web");
        assert_eq!(arrow["startBinding"]["mode"], "orbit");
        assert_eq!(arrow["endBinding"]["elementId"], "n-api");
        assert_eq!(arrow["points"][0], json!([0.0, 0.0]));
        // It starts just outside the source's right side, not at its centre.
        let web = els.iter().find(|e| e["id"] == "n-web").unwrap();
        let right = web["x"].as_f64().unwrap() + web["width"].as_f64().unwrap();
        assert_eq!(arrow["x"].as_f64(), Some(right + 6.0));
        assert_eq!(arrow["endArrowhead"], "arrow");
        let label = els.iter().find(|e| e["containerId"] == "a-e1").unwrap();
        assert_eq!(label["labelPosition"], 0.5);
        assert_eq!(label["fontSize"], 12.0);

        // Two-line labels get a two-line height (14 × 1.25 × 2).
        let api_label = els.iter().find(|e| e["containerId"] == "n-api").unwrap();
        assert_eq!(api_label["height"], 35.0);
        assert_eq!(api_label["text"], "Orders API\naxum");

        // A Canvas-edited scene can still be read without the (now stale) spec.
        assert!(scene_outline(&els).contains("Web app → Orders API (calls)"));
        assert!(scene_outline(&els).contains("Orders API → Postgres (writes)"));

        // Each node carries a kit icon above its label, grouped with its card;
        // the label sits at the bottom, and icon glyphs never reach search text.
        let db = els.iter().find(|e| e["id"] == "n-db").unwrap();
        assert_eq!(db["type"], "rectangle", "an iconed database is a card, not an ellipse");
        let group = db["groupIds"][0].as_str().unwrap();
        let icon: Vec<&Value> = els.iter().filter(|e| e["customData"]["kiteIcon"] == "postgresql").collect();
        assert!(!icon.is_empty(), "Postgres gets the postgresql icon");
        assert!(icon.iter().all(|e| e["groupIds"].as_array().unwrap().iter().any(|g| g == group)));
        assert!(icon.iter().all(|e| e["y"].as_f64().unwrap() >= db["y"].as_f64().unwrap()));
        let db_label = els.iter().find(|e| e["containerId"] == "n-db").unwrap();
        assert_eq!(db_label["verticalAlign"], "bottom");
        assert!(els.iter().all(|e| e["roughness"] == 0 || e.get("roughness").is_none()));
        assert!(scene_text(&els).contains("Orders API"));
        let mut body = read_body(&body(&s)).unwrap();
        assert_eq!(counts(&body), (4, 3));
        body.origin.spec_current = false;
        assert!(outline_for(&body).contains("Orders API → Postgres (writes)"));
    }

    #[test]
    fn v1_bodies_still_read_and_v2_requires_a_scene() {
        let s = checkout();
        let v1 = json!({
            "kind": BODY_KIND, "version": 1,
            "spec": s, "skeleton": skeleton(&s)
        });
        let read = read_body(&v1.to_string()).unwrap();
        assert!(read.scene.is_none());
        assert_eq!(read.spec.nodes.len(), 4);

        let missing = json!({ "kind": SCENE_KIND, "version": 2, "spec": s });
        assert!(read_body(&missing.to_string()).is_err(), "a scene kind needs a scene");
        let empty = json!({
            "kind": SCENE_KIND, "version": 2, "spec": s,
            "scene": { "elements": [], "appState": {}, "files": {} }
        });
        assert!(read_body(&empty.to_string()).is_ok(), "a cleared canvas is savable");
    }

    #[test]
    fn a_plan_preview_is_a_task_graph() {
        let spec = plan_spec(
            "Plan · Checkout",
            &[("Draw the API".into(), vec![]), ("Write the migration".into(), vec![0])],
        );
        assert_eq!(spec.layout, Layout::Tb);
        assert_eq!(spec.nodes.len(), 2);
        assert_eq!(spec.nodes[0].kind, NodeKind::Task);
        assert_eq!(spec.nodes[1].label, "2. Write the migration");
        assert_eq!((spec.edges[0].from.as_str(), spec.edges[0].to.as_str()), ("p0", "p1"));
        assert_eq!(spec.edges[0].label.as_deref(), Some("waits"));
        let elements = scene(&spec);
        assert_eq!(elements.len(), 6, "2 boxes, 2 labels, 1 arrow, 1 label");
    }

    #[test]
    fn a_scene_stores_image_references_not_bytes() {
        let s = checkout();
        let files = json!({
            "file-1": { "mimeType": "image/png", "assetId": "asset_1" }
        });
        check_scene_files(&files).unwrap();
        let stored = scene_body(&s, scene(&s), json!({}), files, "board", true).unwrap();
        let read = read_body(&stored).unwrap();
        assert_eq!(read.scene.unwrap().files["file-1"]["assetId"], "asset_1");
        assert!(check_scene_files(&json!({
            "file-1": { "mimeType": "image/png", "assetId": "a", "dataURL": "data:" }
        }))
        .is_err());
        assert!(check_scene_files(&json!({
            "file-1": { "mimeType": "image/svg+xml", "assetId": "a" }
        }))
        .is_err());
        let too_many: serde_json::Map<String, Value> = (0..=MAX_FILES)
            .map(|i| (format!("f{i}"), json!({ "mimeType": "image/png", "assetId": "a" })))
            .collect();
        assert!(check_scene_files(&Value::Object(too_many)).is_err());
    }

    #[test]
    fn body_round_trips_and_markdown_is_refused() {
        let s = checkout();
        let read = read_body(&body(&s)).unwrap();
        assert_eq!(read.spec, s);
        assert_eq!((read.kind.as_str(), read.version), (SCENE_KIND, 2));
        assert_eq!(read.skeleton.len(), 7);
        let scene_els = &read.scene.as_ref().unwrap().elements;
        assert_eq!(scene_els.iter().filter(|e| e.pointer("/customData/kiteIcon").is_none()).count(), 14);
        assert!(read.origin.spec_current);
        let raw: Value = serde_json::from_str(&body(&s)).unwrap();
        assert!(raw["scene"]["appState"].is_object());
        assert_eq!(raw["origin"]["specCurrent"], true);
        assert!(read_body("# Plan").is_err());
        assert!(read_body(
            r#"{"kind":"other","version":1,"spec":{"title":"T","nodes":[]},"skeleton":[]}"#
        )
        .is_err());
    }
}
