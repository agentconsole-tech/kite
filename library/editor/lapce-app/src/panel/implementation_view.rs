// GPUI: data part of lapce-app/src/panel/implementation_view.rs, verbatim.
// `implementation_panel` / `common_reference_panel` (Floem views) are rebuilt in GPUI (Phase 8).
use std::{ops::AddAssign, path::PathBuf};

use floem::{
    ViewId,
    reactive::{RwSignal, Scope, SignalGet},
    views::VirtualVector,
};
use im::HashMap;
use itertools::Itertools;
use lapce_rpc::file_line::FileLine;
use lsp_types::{Location, request::GotoImplementationResponse};

pub fn map_to_location(resp: Option<GotoImplementationResponse>) -> Vec<Location> {
    let Some(resp) = resp else {
        return Vec::new();
    };
    match resp {
        GotoImplementationResponse::Scalar(local) => {
            vec![local]
        }
        GotoImplementationResponse::Array(items) => items,
        GotoImplementationResponse::Link(items) => items
            .into_iter()
            .map(|x| Location {
                uri: x.target_uri,
                range: x.target_range,
            })
            .collect(),
    }
}

pub fn init_implementation_root(
    items: Vec<FileLine>,
    scope: Scope,
) -> ReferencesRoot {
    let mut refs_map: HashMap<PathBuf, HashMap<u32, Reference>> = HashMap::new();
    for item in items {
        let entry = refs_map.entry(item.path.clone()).or_default();
        (*entry).insert(
            item.position.line,
            Reference::Line {
                location: ReferenceLocation::Line {
                    file_line: item,
                    view_id: ViewId::new(),
                },
            },
        );
    }

    let mut refs = Vec::new();
    for (path, items) in refs_map {
        let open = scope.create_rw_signal(true);
        let children = items
            .into_iter()
            .sorted_by(|x, y| x.0.cmp(&y.0))
            .map(|x| x.1)
            .collect();
        let ref_item = Reference::File {
            location: ReferenceLocation::File {
                open,
                path,
                view_id: ViewId::new(),
            },
            children,
            open,
        };
        refs.push(ref_item);
    }
    ReferencesRoot { children: refs }
}

#[derive(Clone, Default)]
pub struct ReferencesRoot {
    pub(crate) children: Vec<Reference>,
}

impl ReferencesRoot {
    pub fn total(&self) -> usize {
        let mut total = 0;
        for child in &self.children {
            total += child.total_len()
        }
        total
    }

    fn get_children(
        &self,
        next: &mut usize,
        min: usize,
        max: usize,
        level: usize,
    ) -> Vec<(usize, usize, ReferenceLocation)> {
        let mut children = Vec::new();
        for child in &self.children {
            let child_children = child.get_children(next, min, max, level + 1);
            if !child_children.is_empty() {
                children.extend(child_children);
            }
            if *next > max {
                break;
            }
        }
        children
    }
}

impl VirtualVector<(usize, usize, ReferenceLocation)> for ReferencesRoot {
    fn total_len(&self) -> usize {
        self.total()
    }

    fn slice(
        &mut self,
        range: std::ops::Range<usize>,
    ) -> impl Iterator<Item = (usize, usize, ReferenceLocation)> {
        let min = range.start;
        let max = range.end;
        let children = self.get_children(&mut 0, min, max, 0);
        children.into_iter()
    }
}

#[derive(Clone)]
pub enum Reference {
    File {
        location: ReferenceLocation,
        open: RwSignal<bool>,
        children: Vec<Reference>,
    },
    Line {
        location: ReferenceLocation,
    },
}

#[derive(Clone)]
pub enum ReferenceLocation {
    File {
        path: PathBuf,
        open: RwSignal<bool>,
        view_id: ViewId,
    },
    Line {
        file_line: FileLine,
        view_id: ViewId,
    },
}

impl ReferenceLocation {
    pub fn view_id(&self) -> ViewId {
        match self {
            ReferenceLocation::File { view_id, .. } => *view_id,
            ReferenceLocation::Line { view_id, .. } => *view_id,
        }
    }
}

impl Reference {
    pub fn location(&self) -> ReferenceLocation {
        match self {
            Reference::File { location, .. } => location.clone(),
            Reference::Line { location } => location.clone(),
        }
    }
    pub fn total_len(&self) -> usize {
        match self {
            Reference::File { children, .. } => {
                let mut total = 1;
                for child in children {
                    total += child.total_len()
                }
                total
            }
            Reference::Line { .. } => 1,
        }
    }
    pub fn children(&self) -> Option<&Vec<Reference>> {
        match self {
            Reference::File { children, open, .. } => {
                if open.get() {
                    return Some(children);
                }
                None
            }
            Reference::Line { .. } => None,
        }
    }

    fn get_children(
        &self,
        next: &mut usize,
        min: usize,
        max: usize,
        level: usize,
    ) -> Vec<(usize, usize, ReferenceLocation)> {
        let mut children = Vec::new();
        if *next >= min && *next < max {
            children.push((*next, level, self.location()));
        } else if *next >= max {
            return children;
        }
        next.add_assign(1);
        if let Some(children_tmp) = self.children() {
            for child in children_tmp {
                let child_children = child.get_children(next, min, max, level + 1);
                if !child_children.is_empty() {
                    children.extend(child_children);
                }
                if *next > max {
                    break;
                }
            }
        }
        children
    }
}
