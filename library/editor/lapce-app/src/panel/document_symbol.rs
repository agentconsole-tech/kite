use std::{ops::AddAssign, path::PathBuf, rc::Rc};

use floem::{
    reactive::{RwSignal, Scope, SignalGet, SignalWith},
    views::{VirtualVector, editor::id::Id},
};
use lsp_types::{DocumentSymbol, SymbolKind};

#[derive(Clone, Debug)]
pub struct SymbolData {
    pub path: PathBuf,
    pub file: RwSignal<SymbolInformationItemData>,
}

impl SymbolData {
    pub fn new(
        items: Vec<RwSignal<SymbolInformationItemData>>,
        path: PathBuf,
        cx: Scope,
    ) -> Self {
        let name = path
            .file_name()
            .and_then(|x| x.to_str())
            .map(|x| x.to_string())
            .unwrap_or_default();
        #[allow(deprecated)]
        let file_ds = DocumentSymbol {
            name: name.clone(),
            detail: None,
            kind: SymbolKind::FILE,
            tags: None,
            deprecated: None,
            range: Default::default(),
            selection_range: Default::default(),
            children: None,
        };
        let file = cx.create_rw_signal(SymbolInformationItemData {
            id: Id::next(),
            name,
            detail: None,
            item: file_ds,
            open: cx.create_rw_signal(true),
            children: items,
        });
        Self { path, file }
    }
    fn get_children(
        &self,
        min: usize,
        max: usize,
    ) -> Vec<(
        usize,
        usize,
        Rc<PathBuf>,
        RwSignal<SymbolInformationItemData>,
    )> {
        let path = Rc::new(self.path.clone());
        let level: usize = 0;
        let mut next = 0;
        get_children(self.file, &mut next, min, max, level, path.clone())
    }
}

#[derive(Debug, Clone)]
pub struct SymbolInformationItemData {
    pub id: Id,
    pub name: String,
    pub detail: Option<String>,
    pub item: DocumentSymbol,
    pub open: RwSignal<bool>,
    pub children: Vec<RwSignal<SymbolInformationItemData>>,
}

impl From<(DocumentSymbol, Scope)> for SymbolInformationItemData {
    fn from((mut item, cx): (DocumentSymbol, Scope)) -> Self {
        let children = if let Some(children) = item.children.take() {
            children
                .into_iter()
                .map(|x| cx.create_rw_signal(Self::from((x, cx))))
                .collect()
        } else {
            Vec::with_capacity(0)
        };
        Self {
            id: Id::next(),
            name: item.name.clone(),
            detail: item.detail.clone(),
            item,
            open: cx.create_rw_signal(true),
            children,
        }
    }
}

impl SymbolInformationItemData {
    pub fn child_count(&self) -> usize {
        let mut count = 1;
        if self.open.get() {
            for child in &self.children {
                count += child.with(|x| x.child_count())
            }
        }
        count
    }
}

fn get_children(
    data: RwSignal<SymbolInformationItemData>,
    next: &mut usize,
    min: usize,
    max: usize,
    level: usize,
    path: Rc<PathBuf>,
) -> Vec<(
    usize,
    usize,
    Rc<PathBuf>,
    RwSignal<SymbolInformationItemData>,
)> {
    let mut children = Vec::new();
    if *next >= min && *next < max {
        children.push((*next, level, path.clone(), data));
    } else if *next >= max {
        return children;
    }
    next.add_assign(1);
    if data.get_untracked().open.get() {
        for child in data.get().children {
            let child_children =
                get_children(child, next, min, max, level + 1, path.clone());
            children.extend(child_children);
            if *next > max {
                break;
            }
        }
    }
    children
}

pub struct VirtualList {
    root: Option<RwSignal<Option<SymbolData>>>,
}

impl VirtualList {
    pub fn new(root: Option<RwSignal<Option<SymbolData>>>) -> Self {
        Self { root }
    }
}

impl
    VirtualVector<(
        usize,
        usize,
        Rc<PathBuf>,
        RwSignal<SymbolInformationItemData>,
    )> for VirtualList
{
    fn total_len(&self) -> usize {
        if let Some(root) = self.root.as_ref().and_then(|x| x.get()) {
            root.file.get_untracked().child_count()
        } else {
            0
        }
    }

    fn slice(
        &mut self,
        range: std::ops::Range<usize>,
    ) -> impl Iterator<
        Item = (
            usize,
            usize,
            Rc<PathBuf>,
            RwSignal<SymbolInformationItemData>,
        ),
    > {
        if let Some(root) = self.root.as_ref().and_then(|x| x.get()) {
            let min = range.start;
            let max = range.end;
            let children = root.get_children(min, max);
            children.into_iter()
        } else {
            Vec::new().into_iter()
        }
    }
}

// GPUI: `symbol_panel` (Floem view) is rebuilt in GPUI with the panels (Phase 8).
