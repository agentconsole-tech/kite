//! The panel containers (Phase 6.6): GPUI counterpart of Lapce's `panel_container_view`,
//! `panel_view` and `panel_picker` (lapce-app/src/panel/view.rs), over the verbatim `PanelData`.
//!
//! One [`PanelContainerView`] per container (left, bottom, right), each with Lapce's layout:
//! `picker(first) | panel(first) | panel(second) | picker(second)`, a column on the sides and a
//! row at the bottom, sized by `PanelData::size` (the bottom one grows when maximized).
//! - Picker icons: click toggles the panel (`WindowTabData::toggle_panel_visual`); the active
//!   one is underlined (`LAPCE_TAB_ACTIVE_UNDERLINE`) on the edge facing its panel.
//! - Drag a picker icon onto either half of any container to move the panel there
//!   (`DragContent::Panel` in `common.dragging`, `move_panel_to_position`); the hovered half gets
//!   `EDITOR_DRAG_DROP_BACKGROUND`.
//! - The 4px resize handle on the inner edge: same clamps as upstream (150px sides, 100px
//!   bottom, and the bottom maximizes past `available_size.height - 50`).
//! - Panel contents: each `PanelKind` has its view (Phases 8–9).

use std::{cell::Cell, rc::Rc, sync::Arc};

use floem::{
    kurbo::{Point, Size},
    reactive::{SignalGet, SignalUpdate, SignalWith, ViewTracker},
};
use gpui::{
    AnyElement, App, Context, IntoElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, Pixels, Render, Window, canvas, div, prelude::*, px,
};

use crate::{
    config::{LapceConfig, color::LapceColor},
    panel::{
        kind::PanelKind,
        position::{PanelContainerPosition, PanelPosition},
    },
    ui::{
        components::button::clickable_icon,
        theme::{Theme, sz},
    },
    window_tab::{DragContent, WindowTabData},
};

/// Upstream's picker tooltip names.
pub fn panel_name(kind: PanelKind) -> &'static str {
    match kind {
        PanelKind::Terminal => "Terminal",
        PanelKind::FileExplorer => "File Explorer",
        PanelKind::SourceControl => "Source Control",
        PanelKind::Plugin => "Plugins",
        PanelKind::Search => "Search",
        PanelKind::Problem => "Problems",
        PanelKind::Debug => "Debug",
        PanelKind::CallHierarchy => "Call Hierarchy",
        PanelKind::DocumentSymbol => "Document Symbol",
        PanelKind::References => "References",
        PanelKind::Implementation => "Implementation",
    }
}

/// A panel icon being dragged (GPUI drag payload). Dropping the preview ends the drag
/// (upstream `DragEnd` → `dragging.set(None)`).
#[derive(Clone)]
struct DraggedPanel(PanelKind);

struct DragPreview {
    theme: Theme,
    kind: PanelKind,
    dragging: floem::reactive::RwSignal<Option<DragContent>>,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        // upstream `dragging_style`
        div()
            .p(sz(6.))
            .border_1()
            .rounded(sz(6.))
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .bg(t.c(LapceColor::PANEL_BACKGROUND).opacity(0.7))
            .child(crate::ui::components::icon::ui_icon(
                t,
                self.kind.svg_name(),
                t.c(LapceColor::LAPCE_ICON_ACTIVE),
            ))
    }
}

impl Drop for DragPreview {
    fn drop(&mut self) {
        let _ = self.dragging.try_update(|d| *d = None);
    }
}

pub struct PanelContainerView {
    tab: Rc<WindowTabData>,
    position: PanelContainerPosition,
    tracker: ViewTracker,
    /// Upstream `current_size` (the container's laid-out size, Lapce px).
    current_size: Rc<Cell<Size>>,
    /// The container's window origin (Lapce px), to give pointer positions relative to the
    /// resize handle like Floem's view-local events.
    origin: Rc<Cell<Point>>,
    /// Upstream `drag_start` of the resize handle (handle-local, Lapce px).
    drag_start: Rc<Cell<Option<Point>>>,
    /// Ported panels' views by (kind, position).
    contents: std::collections::HashMap<(PanelKind, PanelPosition), gpui::AnyView>,
}

struct Side {
    position: PanelPosition,
    panels: Vec<PanelKind>,
    /// The active panel when this position is shown (upstream `is_active` / `tab` content).
    active: Option<PanelKind>,
    /// Upstream `panel_view` is shown: position shown and not empty.
    view_shown: bool,
}

struct Frame {
    config: Arc<LapceConfig>,
    shown: bool,
    size: f64,
    maximized: bool,
    dragging_panel: bool,
    first: Side,
    second: Side,
}

fn read_side(tab: &WindowTabData, position: PanelPosition) -> Side {
    let panel = &tab.panel;
    let panels = panel
        .panels
        .with(|p| p.get(&position).cloned().unwrap_or_default());
    let active = panel
        .active_panel_at_position(&position, true)
        .and_then(|(kind, shown)| shown.then_some(kind));
    let view_shown = panel.is_position_shown(&position, true)
        && !panel.is_position_empty(&position, true);
    Side {
        position,
        panels: panels.into_iter().collect(),
        active,
        view_shown,
    }
}

fn read_frame(tab: &WindowTabData, position: PanelContainerPosition) -> Frame {
    let panel = &tab.panel;
    Frame {
        config: tab.common.config.get(),
        shown: panel.is_container_shown(&position, true),
        size: panel.size.with(|s| match position {
            PanelContainerPosition::Left => s.left,
            PanelContainerPosition::Bottom => s.bottom,
            PanelContainerPosition::Right => s.right,
        }),
        maximized: panel.panel_bottom_maximized(true),
        dragging_panel: tab
            .common
            .dragging
            .with(|d| d.as_ref().map(|d| d.is_panel()))
            .unwrap_or(false),
        first: read_side(tab, position.first()),
        second: read_side(tab, position.second()),
    }
}

impl PanelContainerView {
    pub fn new(
        tab: Rc<WindowTabData>,
        position: PanelContainerPosition,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            tab,
            position,
            tracker: ViewTracker::new(cx),
            current_size: Rc::default(),
            origin: Rc::default(),
            drag_start: Rc::default(),
            contents: std::collections::HashMap::new(),
        }
    }

    /// Lapce `panel_picker`.
    fn picker(&self, side: &Side, theme: &Theme) -> AnyElement {
        let position = side.position;
        let (is_bottom, is_first) = (position.is_bottom(), position.is_first());
        let t = theme;
        let underline = t.c(LapceColor::LAPCE_TAB_ACTIVE_UNDERLINE);
        let dragging = self.tab.common.dragging;
        let items = side.panels.iter().map(|&p| {
            let tab = self.tab.clone();
            let is_active = side.active == Some(p);
            let preview_theme = theme.clone();
            let icon = div()
                .id(("panel-picker-drag", p as usize))
                .debug_selector(move || format!("panel-picker-{p:?}"))
                .p(px(1.))
                .on_drag(DraggedPanel(p), move |d, _, _, cx| {
                    // upstream DragStart
                    dragging.set(Some(DragContent::Panel(d.0)));
                    let theme = preview_theme.clone();
                    let kind = d.0;
                    cx.new(|_| DragPreview {
                        theme,
                        kind,
                        dragging,
                    })
                })
                .child(clickable_icon(
                    ("panel-picker", p as usize),
                    t,
                    p.svg_name(),
                    move |_, _| tab.toggle_panel_visual(p),
                    false,
                    false,
                    panel_name(p),
                ));
            // the underline sits on the edge facing the panel, 2px inside the padding
            let mark = div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .when(!is_bottom && is_first, |d| d.mt(px(2.)))
                .when(!is_bottom && !is_first, |d| d.mt(px(-2.)))
                .when(is_bottom && is_first, |d| d.ml(px(-2.)))
                .when(is_bottom && !is_first, |d| d.ml(px(2.)))
                .when(is_active, |d| {
                    let d = d.border_color(underline);
                    if !is_bottom && is_first {
                        d.border_b_2()
                    } else if !is_bottom {
                        d.border_t_2()
                    } else if is_first {
                        d.border_l_2()
                    } else {
                        d.border_r_2()
                    }
                });
            div()
                .p(sz(6.))
                .child(div().relative().child(icon).child(mark))
        });
        div()
            .flex()
            .flex_none()
            .when(is_bottom, |d| d.flex_col())
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .when(is_bottom && is_first, |d| d.border_r_1())
            .when(is_bottom && !is_first, |d| d.border_l_1())
            .when(!is_bottom && is_first, |d| d.border_b_1())
            .when(!is_bottom && !is_first, |d| d.border_t_1())
            .children(items)
            .into_any_element()
    }

    /// Lapce `panel_view`: the active panel of a position.
    fn panel_view(
        &mut self,
        side: &Side,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !side.view_shown {
            return None;
        }
        let kind = side.active.or_else(|| side.panels.first().copied())?;
        let wrap = |d: gpui::Stateful<gpui::Div>| {
            d.id(("panel-view", side.position as usize))
                .debug_selector(move || format!("panel-view-{kind:?}"))
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
        };
        // upstream `panel_view`'s `match kind` (one view per kind and position, like upstream's
        // `tab` children)
        let view = self.content(kind, side.position, cx);
        Some(wrap(div().id("x")).child(view).into_any_element())
    }

    /// The GPUI view of a panel kind at `position` (created once).
    fn content(
        &mut self,
        kind: PanelKind,
        position: PanelPosition,
        cx: &mut Context<Self>,
    ) -> gpui::AnyView {
        if let Some(v) = self.contents.get(&(kind, position)) {
            return v.clone();
        }
        let tab = self.tab.clone();
        let view: gpui::AnyView = match kind {
            PanelKind::FileExplorer => cx
                .new(|cx| {
                    crate::ui::file_explorer::FileExplorerView::new(
                        tab, position, cx,
                    )
                })
                .into(),
            PanelKind::Search => cx
                .new(|cx| crate::ui::global_search::GlobalSearchView::new(tab, cx))
                .into(),
            PanelKind::SourceControl => cx
                .new(|cx| {
                    crate::ui::source_control::SourceControlView::new(
                        tab, position, cx,
                    )
                })
                .into(),
            PanelKind::Terminal => cx
                .new(|cx| crate::ui::terminal_panel::TerminalPanelView::new(tab, cx))
                .into(),
            PanelKind::Debug => cx
                .new(|cx| {
                    crate::ui::debug_panel::DebugPanelView::new(tab, position, cx)
                })
                .into(),
            PanelKind::Plugin => cx
                .new(|cx| {
                    crate::ui::plugins::PluginPanelView::new(tab, position, cx)
                })
                .into(),
            PanelKind::Problem => cx
                .new(|cx| crate::ui::problems::ProblemsView::new(tab, position, cx))
                .into(),
            PanelKind::DocumentSymbol => cx
                .new(|cx| crate::ui::symbol_panels::DocumentSymbolView::new(tab, cx))
                .into(),
            PanelKind::References => cx
                .new(|cx| {
                    crate::ui::symbol_panels::ReferencesView::new(
                        tab,
                        crate::ui::symbol_panels::ReferenceKind::References,
                        cx,
                    )
                })
                .into(),
            PanelKind::Implementation => cx
                .new(|cx| {
                    crate::ui::symbol_panels::ReferencesView::new(
                        tab,
                        crate::ui::symbol_panels::ReferenceKind::Implementations,
                        cx,
                    )
                })
                .into(),
            PanelKind::CallHierarchy => cx
                .new(|cx| crate::ui::symbol_panels::CallHierarchyView::new(tab, cx))
                .into(),
        };
        self.contents.insert((kind, position), view.clone());
        view
    }

    /// Upstream `drop_view` for one position.
    fn drop_zone(&self, position: PanelPosition, theme: &Theme) -> AnyElement {
        let panel = self.tab.panel.clone();
        let dragging = self.tab.common.dragging;
        let over = theme.c(LapceColor::EDITOR_DRAG_DROP_BACKGROUND);
        div()
            .id(("panel-drop", position as usize))
            .debug_selector(move || format!("panel-drop-{position:?}"))
            .flex_1()
            .size_full()
            .drag_over::<DraggedPanel>(move |s, _, _, _| s.bg(over))
            .on_drop(move |d: &DraggedPanel, _, _| {
                panel.move_panel_to_position(d.0, &position);
                dragging.set(None);
            })
            .into_any_element()
    }

    /// Upstream `resize_drag_view`'s `PointerMove`, verbatim math (Lapce px).
    fn resize_to(&self, pos: Point) {
        let Some(drag_start_point) = self.drag_start.get() else {
            return;
        };
        let panel = &self.tab.panel;
        let panel_size = panel.size;
        let current_size = self.current_size.get();
        let available_size = panel.available_size.get_untracked();
        match self.position {
            PanelContainerPosition::Left => {
                let new_size = current_size.width + pos.x - drag_start_point.x;
                let current_panel_size = panel_size.get_untracked();
                let new_size = new_size
                    .max(150.0)
                    .min(available_size.width - 150.0 - 150.0);
                if new_size != current_panel_size.left {
                    panel_size.update(|size| {
                        size.left = new_size;
                        size.right =
                            size.right.min(available_size.width - new_size - 150.0)
                    })
                }
            }
            PanelContainerPosition::Bottom => {
                let new_size = current_size.height - (pos.y - drag_start_point.y);
                let maximized = panel.panel_bottom_maximized(false);
                if (maximized && new_size < available_size.height - 50.0)
                    || (!maximized && new_size > available_size.height - 50.0)
                {
                    panel.toggle_bottom_maximize();
                }

                let new_size =
                    new_size.max(100.0).min(available_size.height - 100.0);
                let current_size = panel_size.with_untracked(|s| s.bottom);
                if current_size != new_size {
                    panel_size.update(|size| {
                        size.bottom = new_size;
                    })
                }
            }
            PanelContainerPosition::Right => {
                let new_size = current_size.width - (pos.x - drag_start_point.x);
                let current_panel_size = panel_size.get_untracked();
                let new_size = new_size
                    .max(150.0)
                    .min(available_size.width - 150.0 - 150.0);
                if new_size != current_panel_size.right {
                    panel_size.update(|size| {
                        size.right = new_size;
                        size.left =
                            size.left.min(available_size.width - new_size - 150.0)
                    })
                }
            }
        }
    }
}

/// Window px → Lapce px (Floem zoomed the whole window by `ui.scale`).
/// A window position relative to the resize handle (Floem delivered pointer events in the
/// handle's coordinates, and the handle moves with the container's edge: upstream's resize math
/// depends on that).
fn handle_local(
    position: PanelContainerPosition,
    origin: Point,
    size: Size,
    p: Point,
) -> Point {
    let handle = match position {
        PanelContainerPosition::Left => {
            Point::new(origin.x + size.width - 2.0, origin.y)
        }
        PanelContainerPosition::Right => Point::new(origin.x - 2.0, origin.y),
        PanelContainerPosition::Bottom => Point::new(origin.x, origin.y - 2.0),
    };
    Point::new(p.x - handle.x, p.y - handle.y)
}

fn lapce_point(p: gpui::Point<Pixels>, window: &Window) -> Point {
    let scale = f32::from(window.rem_size()) as f64 / 16.0;
    Point::new(f32::from(p.x) as f64 / scale, f32::from(p.y) as f64 / scale)
}

impl Render for PanelContainerView {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let frame = {
            let (tab, position) = (self.tab.clone(), self.position);
            self.tracker.track(move || read_frame(&tab, position))
        };
        if !frame.shown {
            return div().into_any_element();
        }
        let position = self.position;
        let is_bottom = position.is_bottom();
        let theme = Theme(frame.config.clone());
        let t = &theme;
        let caret = t.c(LapceColor::EDITOR_CARET);

        // upstream `resize_drag_view`
        let dragging_handle = self.drag_start.get().is_some();
        let handle = {
            let (drag_start, entity) = (self.drag_start.clone(), cx.entity());
            let (origin, current_size) =
                (self.origin.clone(), self.current_size.clone());
            div()
                .id(("panel-resize", position as usize))
                .debug_selector(move || format!("panel-resize-{position:?}"))
                .absolute()
                .when(position == PanelContainerPosition::Bottom, |d| {
                    d.w_full().h(sz(4.)).top(sz(-2.)).cursor_row_resize()
                })
                .when(position == PanelContainerPosition::Left, |d| {
                    d.w(sz(4.)).h_full().right(sz(-2.)).cursor_col_resize()
                })
                .when(position == PanelContainerPosition::Right, |d| {
                    d.w(sz(4.)).h_full().left(sz(-2.)).cursor_col_resize()
                })
                .hover(move |s| s.bg(caret))
                .when(dragging_handle, |d| d.bg(caret))
                .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                    cx.stop_propagation();
                    drag_start.set(Some(handle_local(
                        position,
                        origin.get(),
                        current_size.get(),
                        lapce_point(e.position, window),
                    )));
                    entity.update(cx, |_, cx| cx.notify());
                })
        };

        // records `current_size` (upstream `on_resize`) and drives an active resize drag
        let recorder = {
            let current_size = self.current_size.clone();
            let origin = self.origin.clone();
            let drag_start = self.drag_start.clone();
            let entity = cx.entity().downgrade();
            canvas(
                move |bounds, window, _| {
                    let scale = f32::from(window.rem_size()) as f64 / 16.0;
                    origin.set(lapce_point(bounds.origin, window));
                    current_size.set(Size::new(
                        f32::from(bounds.size.width) as f64 / scale,
                        f32::from(bounds.size.height) as f64 / scale,
                    ));
                },
                move |_, _, window, _| {
                    if drag_start.get().is_none() {
                        return;
                    }
                    {
                        let entity = entity.clone();
                        window.on_mouse_event(
                            move |e: &MouseMoveEvent,
                                  phase,
                                  window,
                                  cx: &mut App| {
                                if !phase.bubble() {
                                    return;
                                }
                                let window_pos = lapce_point(e.position, window);
                                let _ = entity.update(cx, |this, cx| {
                                    let pos = handle_local(
                                        this.position,
                                        this.origin.get(),
                                        this.current_size.get(),
                                        window_pos,
                                    );
                                    this.resize_to(pos);
                                    cx.notify();
                                });
                            },
                        );
                    }
                    let entity = entity.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase.bubble() && drag_start.take().is_some() {
                            let _ = entity.update(cx, |_, cx| cx.notify());
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };

        let drop_zones = frame.dragging_panel.then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .when(!is_bottom, |d| d.flex_col())
                .child(self.drop_zone(position.first(), t))
                .child(self.drop_zone(position.second(), t))
        });

        let size = sz(frame.size as f32);
        div()
            .id(("panel-container", position as usize))
            .debug_selector(move || format!("panel-container-{position:?}"))
            .relative()
            .flex()
            .flex_none()
            .when(!is_bottom, |d| d.flex_col().h_full().w(size))
            .when(is_bottom, |d| d.flex_row().w_full())
            .when(is_bottom && !frame.maximized, |d| d.border_t_1().h(size))
            .when(is_bottom && frame.maximized, |d| d.flex_1().min_h_0())
            .when(position == PanelContainerPosition::Left, |d| {
                d.border_r_1().bg(t.c(LapceColor::PANEL_BACKGROUND))
            })
            .when(position == PanelContainerPosition::Right, |d| {
                d.border_l_1().bg(t.c(LapceColor::PANEL_BACKGROUND))
            })
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .text_color(t.c(LapceColor::PANEL_FOREGROUND))
            .when(!frame.first.panels.is_empty(), |d| {
                d.child(self.picker(&frame.first, t))
            })
            .children(self.panel_view(&frame.first, cx))
            .children(self.panel_view(&frame.second, cx))
            .when(!frame.second.panels.is_empty(), |d| {
                d.child(self.picker(&frame.second, t))
            })
            .child(recorder)
            .child(handle)
            .children(drop_zones)
            .into_any_element()
    }
}
