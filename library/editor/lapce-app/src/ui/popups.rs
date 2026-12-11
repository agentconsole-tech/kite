//! Editor-adjacent popups (Phase 7.2–7.4): GPUI counterparts of Lapce's `completion`, `hover`,
//! `code_action` and `rename` layers (lapce-app/src/app.rs), over the verbatim `CompletionData`,
//! `HoverData`, `CodeActionData` and `RenameData`.
//!
//! Each is an overlay in the window tab layer, placed at upstream's `*_origin()` (which reads
//! the popup's own size from its `layout_rect`, written here like upstream's `on_resize`), and
//! stops pointer presses/moves from reaching the editor below.
//! - Completion: `editor.completion-width` wide, at most 400 high, editor font; one row per
//!   filtered item (`line_height` tall): a bold kind letter (`completion_kind_to_str`) on the
//!   kind color at 30%, then the label (or `detail` with `completion-item-show-detail`) with match
//!   highlights; the active row is `COMPLETION_CURRENT` and kept in view; a click selects it.
//! - Hover: `PANEL_BACKGROUND`, border, at most 300 high and scrollable; markdown text blocks
//!   (`rich_text`, wrapped at 600) and separators.
//! - Code actions: 400 wide, at most 400 high, `COMPLETION_BACKGROUND`; titles on one line,
//!   active row highlighted and kept in view; a click runs it.
//! - Rename: a 150px `TextInput` on `RenameData::editor`, focused while active.

use std::{rc::Rc, sync::Arc};

use floem::{
    kurbo::{Point, Rect},
    reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, ViewTracker},
};
use gpui::{
    AnyElement, Context, Entity, IntoElement, Render, ScrollStrategy,
    UniformListScrollHandle, Window, canvas, div, prelude::*, px, uniform_list,
};
use lsp_types::CompletionItemKind;

use crate::{
    code_action::CodeActionStatus,
    completion::{CompletionStatus, ScoredCompletionItem},
    config::{LapceConfig, color::LapceColor},
    markdown::MarkdownContent,
    ui::{
        components::{focus_text::focus_text, rich_text::rich_text},
        text_input::{TextInput, TextInputBuilder},
        theme::{Theme, font_from_list, sz},
    },
    window_tab::WindowTabData,
};

/// Upstream `completion_kind_to_str`, verbatim.
pub fn completion_kind_to_str(kind: CompletionItemKind) -> &'static str {
    match kind {
        CompletionItemKind::METHOD => "f",
        CompletionItemKind::FUNCTION => "f",
        CompletionItemKind::CLASS => "c",
        CompletionItemKind::STRUCT => "s",
        CompletionItemKind::VARIABLE => "v",
        CompletionItemKind::INTERFACE => "i",
        CompletionItemKind::ENUM => "e",
        CompletionItemKind::ENUM_MEMBER => "e",
        CompletionItemKind::FIELD => "v",
        CompletionItemKind::PROPERTY => "p",
        CompletionItemKind::CONSTANT => "d",
        CompletionItemKind::MODULE => "m",
        CompletionItemKind::KEYWORD => "k",
        CompletionItemKind::SNIPPET => "n",
        _ => "t",
    }
}

/// Records a popup's laid-out size (Lapce px) into its `layout_rect`, only on change (upstream
/// `on_resize`).
pub(crate) fn measure(set: impl Fn(Rect) + 'static) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let s = f32::from(window.rem_size()) as f64 / 16.0;
            set(Rect::from_origin_size(
                Point::ZERO,
                (
                    f32::from(bounds.size.width) as f64 / s,
                    f32::from(bounds.size.height) as f64 / s,
                ),
            ));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A popup box at `origin` (window-tab coordinates) that keeps the pointer from the editor.
fn popup_at(id: &'static str, origin: Point) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .absolute()
        .left(sz(origin.x as f32))
        .top(sz(origin.y as f32))
        .occlude()
        // upstream `on_event_stop(PointerDown / PointerMove)`
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
}

fn editor_font(config: &LapceConfig) -> gpui::Font {
    font_from_list(&config.editor.font_family)
}

// ---------------------------------------------------------------------------------------------
// Completion (7.2)
// ---------------------------------------------------------------------------------------------

pub struct CompletionView {
    tab: Rc<WindowTabData>,
    tracker: ViewTracker,
    scroll: UniformListScrollHandle,
    last_active: Option<usize>,
}

struct CompletionFrame {
    config: Arc<LapceConfig>,
    shown: bool,
    items: im::Vector<ScoredCompletionItem>,
    active: usize,
    origin: Point,
}

impl CompletionView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        Self {
            tab,
            tracker: ViewTracker::new(cx),
            scroll: UniformListScrollHandle::new(),
            last_active: None,
        }
    }
}

impl Render for CompletionView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let tab = self.tab.clone();
            self.tracker.track(move || {
                let completion = tab.common.completion;
                let (shown, items, active) = completion.with(|c| {
                    (
                        c.status != CompletionStatus::Inactive,
                        c.filtered_items.clone(),
                        c.active,
                    )
                });
                CompletionFrame {
                    config: tab.common.config.get(),
                    shown,
                    items,
                    active: active.get(),
                    origin: tab.completion_origin(),
                }
            })
        };
        if !frame.shown || frame.items.is_empty() {
            self.last_active = None;
            return div().into_any_element();
        }
        let config = frame.config.clone();
        let t = Theme(config.clone());
        let line_height = config.editor.line_height() as f32;
        if self.last_active != Some(frame.active) {
            self.last_active = Some(frame.active);
            self.scroll
                .scroll_to_item(frame.active, ScrollStrategy::Nearest);
        }

        let completion = self.tab.common.completion;
        let active_signal = completion.with_untracked(|c| c.active);
        let active_editor = self.tab.main_split.active_editor;
        let count = frame.items.len();
        let list = {
            let (items, active, config) =
                (frame.items.clone(), frame.active, config.clone());
            let focus = t.c(LapceColor::EDITOR_FOCUS);
            let current = t.c(LapceColor::COMPLETION_CURRENT);
            let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
            uniform_list("completion-items", count, move |range, _, _| {
                range
                    .map(|i| {
                        let item = &items[i];
                        let kind_color = config
                            .completion_color(item.item.kind)
                            .map(crate::ui::to_hsla);
                        let label = if config.editor.completion_item_show_detail {
                            item.item
                                .detail
                                .clone()
                                .unwrap_or(item.item.label.clone())
                        } else {
                            item.item.label.clone()
                        };
                        div()
                            .flex()
                            .w_full()
                            .h(sz(line_height))
                            .items_center()
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .w(sz(line_height))
                                    .h_full()
                                    .items_center()
                                    .justify_center()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .when_some(kind_color, |d, c| {
                                        d.text_color(c).bg(c.opacity(0.3))
                                    })
                                    .child(
                                        item.item
                                            .kind
                                            .map(completion_kind_to_str)
                                            .unwrap_or(""),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("completion-item", i))
                                    .debug_selector(move || {
                                        format!("completion-item-{i}")
                                    })
                                    .flex()
                                    .size_full()
                                    .min_w_0()
                                    .px(sz(5.))
                                    .items_center()
                                    .cursor_pointer()
                                    .when(i == active, |d| d.bg(current))
                                    .hover(move |s| s.bg(hover))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        active_signal.set(i);
                                        if let Some(editor) =
                                            active_editor.get_untracked()
                                        {
                                            editor.select_completion();
                                        }
                                    })
                                    .child(focus_text(label, &item.indices, focus)),
                            )
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&self.scroll)
            .w_full()
            .h(sz((line_height * count as f32).min(400.)))
        };
        popup_at("completion", frame.origin)
            .w(sz(config.editor.completion_width as f32))
            .max_h(sz(400.))
            .bg(t.c(LapceColor::COMPLETION_BACKGROUND))
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .font(editor_font(&config))
            .text_size(sz(config.editor.font_size() as f32))
            .rounded(sz(6.))
            .child(measure(move |rect| {
                if completion.with_untracked(|c| c.layout_rect != rect) {
                    completion.update(|c| c.layout_rect = rect);
                }
            }))
            .child(list)
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------------------------
// Hover (7.3)
// ---------------------------------------------------------------------------------------------

pub struct HoverView {
    tab: Rc<WindowTabData>,
    tracker: ViewTracker,
}

struct HoverFrame {
    config: Arc<LapceConfig>,
    origin: Option<Point>,
    content: Vec<MarkdownContent>,
}

impl HoverView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        Self {
            tab,
            tracker: ViewTracker::new(cx),
        }
    }
}

impl Render for HoverView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let tab = self.tab.clone();
            self.tracker.track(move || {
                let hover = &tab.common.hover;
                let active = hover.active.get();
                HoverFrame {
                    config: tab.common.config.get(),
                    origin: if active { tab.hover_origin() } else { None },
                    content: if active {
                        hover.content.get()
                    } else {
                        Vec::new()
                    },
                }
            })
        };
        let Some(origin) = frame.origin else {
            return div().into_any_element();
        };
        let t = Theme(frame.config.clone());
        let border = t.c(LapceColor::LAPCE_BORDER);
        let layout_rect = self.tab.common.hover.layout_rect;
        let blocks = frame.content.iter().map(|content| match content {
            MarkdownContent::Text(layout) => div()
                .max_w_full()
                .child(rich_text(layout, 600.))
                .into_any_element(),
            MarkdownContent::Image { .. } => div().into_any_element(),
            MarkdownContent::Separator => div()
                .w_full()
                .my(sz(5.))
                .h(px(1.))
                .bg(border)
                .into_any_element(),
        });
        popup_at("hover", origin)
            .max_h(sz(300.))
            .border_1()
            .rounded(sz(6.))
            .border_color(border)
            .bg(t.c(LapceColor::PANEL_BACKGROUND))
            .overflow_y_scroll()
            .child(measure(move |rect| {
                if layout_rect.get_untracked() != rect {
                    layout_rect.set(rect);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px(sz(10.))
                    .py(sz(5.))
                    .children(blocks),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------------------------
// Code actions (7.4)
// ---------------------------------------------------------------------------------------------

pub struct CodeActionView {
    tab: Rc<WindowTabData>,
    tracker: ViewTracker,
    scroll: gpui::ScrollHandle,
    last_active: Option<usize>,
}

struct CodeActionFrame {
    config: Arc<LapceConfig>,
    shown: bool,
    titles: Vec<String>,
    active: usize,
    origin: Point,
}

impl CodeActionView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        Self {
            tab,
            tracker: ViewTracker::new(cx),
            scroll: gpui::ScrollHandle::new(),
            last_active: None,
        }
    }
}

impl Render for CodeActionView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let tab = self.tab.clone();
            self.tracker.track(move || {
                let code_action = tab.code_action;
                let (status, active, titles) = code_action.with(|c| {
                    (
                        c.status,
                        c.active,
                        c.filtered_items
                            .iter()
                            .map(|item| item.title().replace('\n', " "))
                            .collect::<Vec<_>>(),
                    )
                });
                CodeActionFrame {
                    config: tab.common.config.get(),
                    shown: status.get() == CodeActionStatus::Active,
                    titles,
                    active: active.get(),
                    origin: tab.code_action_origin(),
                }
            })
        };
        if !frame.shown {
            self.last_active = None;
            return div().into_any_element();
        }
        let t = Theme(frame.config.clone());
        if self.last_active != Some(frame.active) {
            self.last_active = Some(frame.active);
            self.scroll.scroll_to_item(frame.active);
        }
        let code_action = self.tab.code_action;
        let current = t.c(LapceColor::COMPLETION_CURRENT);
        let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
        let rows = frame.titles.iter().enumerate().map(|(i, title)| {
            div()
                .id(("code-action-item", i))
                .debug_selector(move || format!("code-action-item-{i}"))
                .flex()
                .w_full()
                .min_w_0()
                .px(sz(10.))
                .items_center()
                .line_height(gpui::relative(1.8))
                .rounded(sz(6.))
                .cursor_pointer()
                .when(i == frame.active, |d| d.bg(current))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let code_action = code_action.get_untracked();
                    code_action.active.set(i);
                    code_action.select();
                })
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(title.clone()),
                )
        });
        popup_at("code-action", frame.origin)
            .w(sz(400.))
            .max_h(sz(400.))
            .bg(t.c(LapceColor::COMPLETION_BACKGROUND))
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .rounded(sz(6.))
            .child(measure(move |rect| {
                if code_action.with_untracked(|c| c.layout_rect != rect) {
                    code_action.update(|c| c.layout_rect = rect);
                }
            }))
            .child(
                div()
                    .id("code-action-scroll")
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_h(sz(400.))
                    .py(sz(4.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------------------------
// Rename (7.4)
// ---------------------------------------------------------------------------------------------

pub struct RenameView {
    tab: Rc<WindowTabData>,
    input: Entity<TextInput>,
    tracker: ViewTracker,
}

impl RenameView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        let active: RwSignal<bool> = tab.rename.active;
        let editor = tab.rename.editor.clone();
        let input = cx.new(move |cx| {
            TextInputBuilder::new()
                .is_focused(move || active.get())
                .build_editor(editor, cx)
        });
        Self {
            tab,
            input,
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }
}

impl Render for RenameView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (config, active, origin) = {
            let tab = self.tab.clone();
            self.tracker.track(move || {
                (
                    tab.common.config.get(),
                    tab.rename.active.get(),
                    tab.rename_origin(),
                )
            })
        };
        if !active {
            return div().into_any_element();
        }
        let t = Theme(config.clone());
        let layout_rect = self.tab.rename.layout_rect;
        popup_at("rename", origin)
            .bg(t.c(LapceColor::PANEL_BACKGROUND))
            .rounded(sz(6.))
            .p(sz(6.))
            .child(measure(move |rect| {
                if layout_rect.get_untracked() != rect {
                    layout_rect.set(rect);
                }
            }))
            .child(
                div()
                    .font(editor_font(&config))
                    .text_size(sz(config.editor.font_size() as f32))
                    .border_1()
                    .rounded(sz(6.))
                    .border_color(t.c(LapceColor::LAPCE_BORDER))
                    .bg(t.c(LapceColor::EDITOR_BACKGROUND))
                    .child(div().w(sz(150.)).child(self.input.clone())),
            )
            .into_any_element()
    }
}

/// All four popups of a window tab.
pub struct Popups {
    pub completion: Entity<CompletionView>,
    pub hover: Entity<HoverView>,
    pub code_action: Entity<CodeActionView>,
    pub rename: Entity<RenameView>,
}

impl Popups {
    pub fn new<T: 'static>(tab: &Rc<WindowTabData>, cx: &mut Context<T>) -> Self {
        Self {
            completion: cx.new(|cx| CompletionView::new(tab.clone(), cx)),
            hover: cx.new(|cx| HoverView::new(tab.clone(), cx)),
            code_action: cx.new(|cx| CodeActionView::new(tab.clone(), cx)),
            rename: cx.new(|cx| RenameView::new(tab.clone(), cx)),
        }
    }

    /// Upstream order: completion, hover, code action, rename (then palette, about, alert).
    pub fn layers(&self) -> Vec<AnyElement> {
        vec![
            self.completion.clone().into_any_element(),
            self.hover.clone().into_any_element(),
            self.code_action.clone().into_any_element(),
            self.rename.clone().into_any_element(),
        ]
    }
}
