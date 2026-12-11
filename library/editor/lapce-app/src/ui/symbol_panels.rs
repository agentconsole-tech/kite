//! The tree panels of Phase 8.5: GPUI counterparts of Lapce's `symbol_panel`
//! (panel/document_symbol.rs), `references_panel` / `implementation_panel` /
//! `common_reference_panel` (panel/references_view.rs, panel/implementation_view.rs) and
//! `show_hierarchy_panel` (panel/call_hierarchy_view.rs), over their verbatim data and
//! `VirtualList`s.
//!
//! All are `ui_line_height` rows indented 10px per level, hover-highlighted:
//! - Document symbols (of the active editor): chevron (only for symbols with children; a click
//!   folds), the symbol kind's icon and color, the name (newlines as "↵") and the dim detail; a
//!   click jumps to the symbol's selection range.
//! - References / implementations: per file a chevron (folds), the file symbol icon and the dim
//!   `{path:?}`; per location "line content" (dim, indented 20px per level); a click jumps there.
//! - Call hierarchy: chevron (a click folds and, the first time, asks the language server for
//!   the incoming calls: `CallHierarchyIncoming`), kind icon, name and dim detail; a click on the
//!   row also loads incoming calls and jumps to the call site (`from_range`). `scroll_to_line`
//!   scrolls to a line.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use floem::{
    peniko::Color,
    reactive::{RwSignal, SignalGet, SignalUpdate, ViewTracker},
    views::VirtualVector,
};
use gpui::{
    AnyElement, Context, IntoElement, MouseButton, Render, ScrollStrategy,
    UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};
use lsp_types::SymbolKind;

use crate::{
    command::InternalCommand,
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    editor::location::{EditorLocation, EditorPosition},
    panel::{
        call_hierarchy_view::{self, CallHierarchyItemData},
        document_symbol::{self, SymbolInformationItemData},
        implementation_view::{ReferenceLocation, ReferencesRoot},
    },
    ui::{
        components::icon::lapce_icon,
        theme::{Theme, sz},
    },
    window_tab::WindowTabData,
};

fn jump(tab: &WindowTabData, path: PathBuf, position: lsp_types::Position) {
    tab.common
        .internal_command
        .send(InternalCommand::JumpToLocation {
            location: EditorLocation {
                path,
                position: Some(EditorPosition::Position(position)),
                scroll_offset: None,
                ignore_unconfirmed: false,
                same_editor_tab: false,
            },
        });
}

/// The chevron cell every tree row starts with (upstream: 4px padding, 6 left, 2 right).
fn chevron(
    t: &Theme,
    config: &LapceConfig,
    open: bool,
    color: gpui::Hsla,
) -> gpui::Div {
    div()
        .flex_none()
        .p(sz(4.))
        .ml(sz(6.))
        .mr(sz(2.))
        .child(lapce_icon(
            &config.ui_svg(if open {
                LapceIcons::ITEM_OPENED
            } else {
                LapceIcons::ITEM_CLOSED
            }),
            Some(color),
            t.icon_size(),
        ))
}

/// A symbol kind's icon in its color (upstream `symbol_svg` / `symbol_color`).
fn symbol_icon(t: &Theme, config: &LapceConfig, kind: &SymbolKind) -> gpui::Div {
    let svg = config
        .symbol_svg(kind)
        .unwrap_or_else(|| config.ui_svg(LapceIcons::FILE));
    let color = config
        .symbol_color(kind)
        .map(crate::ui::to_hsla)
        .unwrap_or_else(|| t.c(LapceColor::LAPCE_ICON_ACTIVE));
    div()
        .flex_none()
        .mr(sz(5.))
        .child(lapce_icon(&svg, Some(color), t.icon_size()))
}

fn row_base(
    id: (&'static str, usize),
    t: &Theme,
    line_height: f32,
    level: usize,
) -> gpui::Stateful<gpui::Div> {
    let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
    div()
        .id(id)
        .debug_selector(move || format!("{}-{}", id.0, id.1))
        .flex()
        .items_center()
        .min_w_full()
        .h(sz(line_height))
        .pr(sz(5.))
        .pl(sz((level * 10) as f32))
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
}

fn list_container(id: &'static str, list: impl IntoElement) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .child(list)
        .into_any_element()
}

// ---------------------------------------------------------------------------------------------
// Document symbols
// ---------------------------------------------------------------------------------------------

pub struct DocumentSymbolView {
    tab: Rc<WindowTabData>,
    tracker: ViewTracker,
}

impl DocumentSymbolView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        Self {
            tab,
            tracker: ViewTracker::new(cx),
        }
    }
}

type SymbolRow = (usize, Rc<PathBuf>, SymbolInformationItemData);

impl Render for DocumentSymbolView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (config, rows, line_height): (Arc<LapceConfig>, Vec<SymbolRow>, f64) = {
            let tab = self.tab.clone();
            self.tracker.track(move || {
                let editor = tab.main_split.get_active_editor();
                let mut list = document_symbol::VirtualList::new(
                    editor.map(|x| x.doc().document_symbol_data),
                );
                let n = list.total_len();
                let rows = list
                    .slice(0..n)
                    .map(|(_, level, path, data)| (level, path, data.get()))
                    .collect();
                (
                    tab.common.config.get(),
                    rows,
                    tab.common.ui_line_height.get(),
                )
            })
        };
        let t = Theme(config.clone());
        let tab = self.tab.clone();
        let count = rows.len();
        let line_height = line_height as f32;
        let list = uniform_list("document-symbols", count, move |range, _, _| {
            range
                .map(|i| {
                    let (level, path, data) = &rows[i];
                    let has_child = !data.children.is_empty();
                    let open = data.open;
                    let kind = data.item.kind;
                    let (tab, path, position) = (
                        tab.clone(),
                        path.to_path_buf(),
                        data.item.selection_range.start,
                    );
                    row_base(("document-symbol", i), &t, line_height, *level)
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            jump(&tab, path.clone(), position);
                        })
                        .child(
                            chevron(
                                &t,
                                &config,
                                open.get_untracked(),
                                if has_child {
                                    t.c(LapceColor::LAPCE_ICON_ACTIVE)
                                } else {
                                    crate::ui::to_hsla(Color::TRANSPARENT)
                                },
                            )
                            .id(("document-symbol-fold", i))
                            .debug_selector(move || {
                                format!("document-symbol-fold-{i}")
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(
                                move |_, _, cx| {
                                    cx.stop_propagation();
                                    if has_child {
                                        open.update(|x| *x = !*x);
                                    }
                                },
                            ),
                        )
                        .child(symbol_icon(&t, &config, &kind))
                        .child(div().child(data.name.replace('\n', "↵")))
                        .when_some(data.item.detail.clone(), |d, detail| {
                            d.child(
                                div()
                                    .ml(sz(6.))
                                    .text_color(t.c(LapceColor::EDITOR_DIM))
                                    .child(detail),
                            )
                        })
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        })
        .size_full();
        list_container("document-symbols", list)
    }
}

// ---------------------------------------------------------------------------------------------
// References / implementations
// ---------------------------------------------------------------------------------------------

/// Which result list a [`ReferencesView`] shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReferenceKind {
    References,
    Implementations,
}

pub struct ReferencesView {
    tab: Rc<WindowTabData>,
    kind: ReferenceKind,
    tracker: ViewTracker,
}

impl ReferencesView {
    pub fn new(
        tab: Rc<WindowTabData>,
        kind: ReferenceKind,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            tab,
            kind,
            tracker: ViewTracker::new(cx),
        }
    }
}

impl Render for ReferencesView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind;
        let (config, rows, line_height) = {
            let tab = self.tab.clone();
            self.tracker.track(move || {
                // upstream `each_fn`
                let mut root: ReferencesRoot = match kind {
                    ReferenceKind::References => tab.main_split.references.get(),
                    ReferenceKind::Implementations => {
                        tab.main_split.implementations.get()
                    }
                };
                let n = root.total_len();
                // the slice reads each file's `open` (tracked), so folding re-renders
                let rows: Vec<(usize, ReferenceLocation)> = root
                    .slice(0..n)
                    .map(|(_, level, loc)| (level, loc))
                    .collect();
                (
                    tab.common.config.get(),
                    rows,
                    tab.common.ui_line_height.get() as f32,
                )
            })
        };
        let t = Theme(config.clone());
        let tab = self.tab.clone();
        let count = rows.len();
        let id = match kind {
            ReferenceKind::References => "references",
            ReferenceKind::Implementations => "implementations",
        };
        let row_id = match kind {
            ReferenceKind::References => "reference",
            ReferenceKind::Implementations => "implementation",
        };
        let list = uniform_list(id, count, move |range, _, _| {
            range
                .map(|i| {
                    let (level, loc) = &rows[i];
                    match loc {
                        ReferenceLocation::File { path, open, .. } => {
                            let open = *open;
                            row_base((row_id, i), &t, line_height, *level)
                                .on_click(move |_, _, cx| cx.stop_propagation())
                                .child(
                                    chevron(
                                        &t,
                                        &config,
                                        open.get_untracked(),
                                        t.c(LapceColor::LAPCE_ICON_ACTIVE),
                                    )
                                    .id((row_id, 1_000_000 + i))
                                    .debug_selector(move || {
                                        format!("{row_id}-fold-{i}")
                                    })
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.stop_propagation();
                                            open.update(|x| *x = !*x);
                                        },
                                    ),
                                )
                                .child(symbol_icon(&t, &config, &SymbolKind::FILE))
                                .child(
                                    div()
                                        .ml(sz(6.))
                                        .text_color(t.c(LapceColor::EDITOR_DIM))
                                        .child(format!("{path:?}")),
                                )
                                .into_any_element()
                        }
                        ReferenceLocation::Line { file_line, .. } => {
                            let (tab, path, position) = (
                                tab.clone(),
                                file_line.path.clone(),
                                file_line.position,
                            );
                            row_base((row_id, i), &t, line_height, *level * 2)
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    jump(&tab, path.clone(), position);
                                })
                                .child(
                                    div()
                                        .ml(sz(6.))
                                        .text_color(t.c(LapceColor::EDITOR_DIM))
                                        .child(format!(
                                            "{} {}",
                                            file_line.position.line + 1,
                                            file_line.content
                                        )),
                                )
                                .into_any_element()
                        }
                    }
                })
                .collect::<Vec<_>>()
        })
        .size_full();
        list_container(id, list)
    }
}

// ---------------------------------------------------------------------------------------------
// Call hierarchy
// ---------------------------------------------------------------------------------------------

pub struct CallHierarchyView {
    tab: Rc<WindowTabData>,
    scroll: UniformListScrollHandle,
    last_scroll_to: Option<f64>,
    tracker: ViewTracker,
}

impl CallHierarchyView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        Self {
            tab,
            scroll: UniformListScrollHandle::new(),
            last_scroll_to: None,
            tracker: ViewTracker::new(cx),
        }
    }
}

impl Render for CallHierarchyView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (config, rows, line_height, scroll_to) = {
            let tab = self.tab.clone();
            self.tracker.track(move || {
                let data = &tab.call_hierarchy_data;
                let mut list =
                    call_hierarchy_view::VirtualList::new(data.root.get());
                let n = list.total_len();
                let rows: Vec<(
                    usize,
                    RwSignal<CallHierarchyItemData>,
                    CallHierarchyItemData,
                )> = list
                    .slice(0..n)
                    .map(|(_, level, item)| (level, item, item.get()))
                    .collect();
                (
                    tab.common.config.get(),
                    rows,
                    tab.common.ui_line_height.get() as f32,
                    data.scroll_to_line.get(),
                )
            })
        };
        // upstream `scroll_to(scroll_to_line)`
        if scroll_to != self.last_scroll_to {
            self.last_scroll_to = scroll_to;
            if let Some(line) = scroll_to {
                self.scroll
                    .scroll_to_item(line.max(0.) as usize, ScrollStrategy::Top);
            }
        }
        let t = Theme(config.clone());
        let tab = self.tab.clone();
        let count = rows.len();
        let list = uniform_list("call-hierarchy", count, move |range, _, _| {
            range
                .map(|i| {
                    let (level, signal, data) = &rows[i];
                    let (signal, open) = (*signal, data.open);
                    let internal_command = tab.common.internal_command;
                    // upstream: load the incoming calls the first time
                    let load = move || {
                        if !signal.get_untracked().init {
                            internal_command.send(
                                InternalCommand::CallHierarchyIncoming {
                                    item_id: signal.get_untracked().view_id,
                                },
                            );
                        }
                    };
                    let tab = tab.clone();
                    row_base(("call-hierarchy-item", i), &t, line_height, *level)
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            load();
                            let data = signal.get_untracked();
                            if let Ok(path) = data.item.uri.to_file_path() {
                                jump(&tab, path, data.from_range.start);
                            }
                        })
                        .child(
                            chevron(
                                &t,
                                &config,
                                open.get_untracked(),
                                t.c(LapceColor::LAPCE_ICON_ACTIVE),
                            )
                            .id(("call-hierarchy-fold", i))
                            .debug_selector(move || {
                                format!("call-hierarchy-fold-{i}")
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(
                                move |_, _, cx| {
                                    cx.stop_propagation();
                                    open.update(|x| *x = !*x);
                                    load();
                                },
                            ),
                        )
                        .child(symbol_icon(&t, &config, &data.item.kind))
                        .child(div().child(data.item.name.clone()))
                        .when_some(data.item.detail.clone(), |d, detail| {
                            d.child(
                                div()
                                    .ml(sz(6.))
                                    .text_color(t.c(LapceColor::EDITOR_DIM))
                                    .child(detail.replace('\n', "↵")),
                            )
                        })
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .size_full();
        list_container("call-hierarchy", list)
    }
}
