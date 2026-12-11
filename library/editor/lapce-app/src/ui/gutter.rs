//! Editor gutter (Phase 5.6, Lapce level): GPUI counterpart of `editor_gutter` and
//! `EditorGutterView` (lapce-app/src/editor/{view,gutter}.rs).
//!
//! | Lapce | here |
//! |---|---|
//! | width: `icon_total*2 - 8` + last-line label + `gutter_padding_right` | [`GutterView::render`] |
//! | `EditorGutterView::paint` (line numbers, relative numbers, head changes, sticky area) | [`GutterElement::paint`], same code on the shim `PaintCx` |
//! | `editor_gutter_breakpoints` (hover column + click toggle, active/inactive markers) | breakpoint layer + [`toggle_breakpoint`] |
//! | `editor_gutter_code_lens` | code-lens icons → `WindowTabData::show_code_lens` |
//! | `editor_gutter_code_actions` (lightbulb at the cursor's vline) | lightbulb → `EditorData::show_code_actions` |
//! | `editor_gutter_folding_range` | not shown: Lapce hides it (`.hide()`, "hide for now") |
//! | gutter `PointerWheel` → `scroll_delta` | wheel handler |
//!
//! Sizes are Lapce px like the editor element (both scale with the editor, not `ui.scale` rems).

use std::{cell::Cell, collections::BTreeMap, path::PathBuf, rc::Rc, sync::Arc};

use floem::{
    context::PaintCx,
    peniko::kurbo::{Point, Rect, Size, Vec2},
    reactive::{
        RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, ViewTracker,
    },
    text::{Attrs, AttrsList, FamilyOwned, TextLayout},
};
use gpui::{
    App, Bounds, Context, Element, ElementId, Entity, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Render, ScrollEvent, Style,
    Window, div, prelude::*, px, relative,
};
use lapce_core::{buffer::rope_text::RopeText, mode::Mode};
use lapce_rpc::dap_types::{DapId, SourceBreakpoint};
use lsp_types::CodeLens;

use crate::{
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    debug::{DapData, LapceBreakpoint},
    editor::{EditorData, view::changes_colors_screen},
    ui::{color, components::icon::lapce_icon},
    window_tab::{CommonData, WindowTabData},
};

/// Lapce `editor_gutter`'s `icon_padding`.
const ICON_PADDING: f64 = 6.0;

pub struct GutterView {
    data: EditorData,
    tab: Rc<WindowTabData>,
    tracker: ViewTracker,
    /// Gutter width last frame (Lapce `gutter_rect` / `EditorGutterView::width`).
    width: Rc<Cell<f64>>,
}

impl GutterView {
    pub fn new(
        data: EditorData,
        tab: Rc<WindowTabData>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            data,
            tab,
            tracker: ViewTracker::new(cx),
            width: Rc::default(),
        }
    }
}

/// Everything the gutter shows, read in one tracked pass.
struct Frame {
    config: Arc<LapceConfig>,
    last_line_label: String,
    /// (line, y) of every screen line, and the viewport.
    lines: Vec<(usize, f64)>,
    viewport: Rect,
    breakpoints: BTreeMap<usize, LapceBreakpoint>,
    code_lens: Vec<(
        usize,
        (lapce_rpc::plugin::PluginId, usize, im::Vector<CodeLens>),
    )>,
    code_action_vline: Option<usize>,
}

fn read_frame(data: &EditorData, tab: &WindowTabData) -> Frame {
    let config = data.common.config.get();
    let doc = data.doc_signal().get();
    let ed = &data.editor;
    let last_line_label = doc.buffer.with(|b| b.last_line() + 1).to_string();
    let viewport = ed.viewport.get();
    let lines = ed
        .screen_lines
        .with(|s| s.iter_lines_y().collect::<Vec<_>>());
    // what `EditorGutterView::paint` reads (Floem repainted on any of these)
    ed.cursor.track();
    data.kind.track();
    doc.head_changes().track();
    data.sticky_header_height.track();
    let breakpoints = match doc.content.get().path() {
        Some(path) => tab
            .terminal
            .debug
            .breakpoints
            .with(|b| b.get(path).cloned())
            .unwrap_or_default(),
        None => Default::default(),
    };
    let code_lens = doc.code_lens.get().into_iter().collect();
    // Lapce `code_action_vline` memo
    let (offset, affinity) = ed.cursor.with(|c| (c.offset(), c.affinity));
    let has_code_actions = doc
        .code_actions()
        .with(|c| c.get(&offset).map(|c| !c.1.is_empty()).unwrap_or(false));
    let code_action_vline =
        has_code_actions.then(|| ed.vline_of_offset(offset, affinity).get());
    Frame {
        config,
        last_line_label,
        lines,
        viewport,
        breakpoints,
        code_lens,
        code_action_vline,
    }
}

/// Width of a label in the UI font (Floem `label` inherits the UI font).
fn label_width(config: &LapceConfig, text: &str) -> f64 {
    let family: Vec<FamilyOwned> =
        FamilyOwned::parse_list(&config.ui.font_family).collect();
    let attrs = Attrs::new()
        .family(&family)
        .font_size(config.ui.font_size() as f32);
    let mut layout = TextLayout::new();
    layout.set_text(text, AttrsList::new(attrs), None);
    layout.size().width
}

impl Render for GutterView {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (data, tab) = (self.data.clone(), self.tab.clone());
        let frame = self.tracker.track(move || read_frame(&data, &tab));
        let config = frame.config.clone();
        let c = |name| color(&config, name);

        let icon_size = config.ui.icon_size() as f64;
        let icon_total_width = icon_size + ICON_PADDING * 2.0;
        let gutter_padding_right = icon_total_width + 6.0;
        let line_height = config.editor.line_height() as f64;
        let width = icon_total_width * 2.0 - 8.0
            + label_width(&config, &frame.last_line_label)
            + gutter_padding_right;
        self.width.set(width);
        let y_of = |y: f64| px((y - frame.viewport.y0) as f32);

        // ---- breakpoints (Lapce `editor_gutter_breakpoints`) ----
        let common = self.data.common.clone();
        let doc_path = self.data.doc().content.get_untracked().path().cloned();
        let daps = self.tab.terminal.debug.daps;
        let breakpoints_sig = self.tab.terminal.debug.breakpoints;
        let bp_icon = config.ui_svg(LapceIcons::DEBUG_BREAKPOINT);
        let bp_size = px((icon_size + 2.0) as f32);
        let hover_rows = frame.lines.iter().map(|&(line, y)| {
            let (common, path, bp_icon, data) = (
                common.clone(),
                doc_path.clone(),
                bp_icon.clone(),
                self.data.clone(),
            );
            div()
                .id(("bp-row", line))
                .absolute()
                .top(y_of(y))
                .w(px(icon_total_width as f32))
                .h(px(line_height as f32))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .opacity(0.)
                .hover(|s| s.opacity(1.))
                .child(lapce_icon(
                    &bp_icon,
                    Some(c(LapceColor::DEBUG_BREAKPOINT_HOVER)),
                    bp_size,
                ))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation()
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if let Some(path) = &path {
                        let offset = data
                            .doc()
                            .buffer
                            .with_untracked(|b| b.offset_of_line(line));
                        toggle_breakpoint(
                            &common,
                            daps,
                            breakpoints_sig,
                            path,
                            line,
                            offset,
                        );
                    }
                })
        });
        let markers = frame.breakpoints.iter().filter_map(|(line, b)| {
            let y = frame
                .lines
                .iter()
                .find(|(l, _)| l == line)
                .map(|(_, y)| *y)?;
            let color = if b.active {
                LapceColor::DEBUG_BREAKPOINT
            } else {
                LapceColor::EDITOR_DIM
            };
            Some(
                div()
                    .absolute()
                    .top(y_of(y))
                    .w(px(icon_total_width as f32))
                    .h(px(line_height as f32))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(lapce_icon(&bp_icon, Some(c(color)), bp_size)),
            )
        });
        let breakpoint_layer = div()
            .absolute()
            .size_full()
            .overflow_hidden()
            .bg(c(LapceColor::EDITOR_BACKGROUND))
            .children(markers)
            .children(hover_rows);

        // ---- code lens (Lapce `editor_gutter_code_lens`) ----
        let lens_icon = config.ui_svg(LapceIcons::START);
        let lens = frame.code_lens.iter().filter_map(|(line, lens)| {
            let y = frame
                .lines
                .iter()
                .find(|(l, _)| l == line)
                .map(|(_, y)| *y)?;
            let (tab, lens) = (self.tab.clone(), lens.clone());
            Some(
                div()
                    .id(("code-lens", *line))
                    .absolute()
                    .top(y_of(y))
                    .left(px((icon_total_width - 8.0) as f32))
                    .w(px(icon_total_width as f32))
                    .h(px(line_height as f32))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id(("code-lens-button", *line))
                            .p(px(4.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(LapceColor::PANEL_HOVERED_BACKGROUND)))
                            .active(|s| {
                                s.bg(c(LapceColor::PANEL_HOVERED_ACTIVE_BACKGROUND))
                            })
                            .child(lapce_icon(
                                &lens_icon,
                                Some(c(LapceColor::LAPCE_ICON_ACTIVE)),
                                px(icon_size as f32),
                            )),
                    )
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation()
                    })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let (plugin_id, offset, lens) = lens.clone();
                        crate::clipboard::with_clipboard(cx, |_| {
                            tab.show_code_lens(true, plugin_id, offset, lens)
                        });
                    }),
            )
        });

        // ---- code actions lightbulb (Lapce `editor_gutter_code_actions`) ----
        let lightbulb = frame.code_action_vline.map(|vline| {
            let data = self.data.clone();
            let w = icon_size + ICON_PADDING * 2.0;
            div()
                .id("code-action-lightbulb")
                .absolute()
                .left(px((width - w + 1.0) as f32))
                .top(px(((vline as f64) * line_height - frame.viewport.y0) as f32))
                .w(px(w as f32))
                .h(px(line_height as f32))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("code-action-button")
                        .p(px(4.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(LapceColor::PANEL_HOVERED_BACKGROUND)))
                        .active(|s| {
                            s.bg(c(LapceColor::PANEL_HOVERED_ACTIVE_BACKGROUND))
                        })
                        .child(lapce_icon(
                            &config.ui_svg(LapceIcons::LIGHTBULB),
                            Some(c(LapceColor::LAPCE_WARN)),
                            px(icon_size as f32),
                        )),
                )
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation()
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    crate::clipboard::with_clipboard(cx, |_| {
                        data.show_code_actions(true)
                    });
                })
        });

        div()
            .flex_none()
            .relative()
            .h_full()
            .w(px(width as f32))
            .overflow_hidden()
            .child(breakpoint_layer)
            .child(
                div()
                    .absolute()
                    .size_full()
                    .child(GutterElement {
                        view: cx.entity(),
                        gutter_padding_right,
                    })
                    .children(lens)
                    .children(lightbulb),
            )
    }
}

/// Lapce `editor_gutter_breakpoint_view`'s click handler, verbatim in substance.
fn toggle_breakpoint(
    common: &Rc<CommonData>,
    daps: RwSignal<im::HashMap<DapId, DapData>>,
    breakpoints: RwSignal<BTreeMap<PathBuf, BTreeMap<usize, LapceBreakpoint>>>,
    path: &PathBuf,
    line: usize,
    offset: usize,
) {
    let path_breakpoints = breakpoints
        .try_update(|breakpoints| {
            let breakpoints = breakpoints.entry(path.clone()).or_default();
            if let std::collections::btree_map::Entry::Vacant(e) =
                breakpoints.entry(line)
            {
                e.insert(LapceBreakpoint {
                    id: None,
                    verified: false,
                    message: None,
                    line,
                    offset,
                    dap_line: None,
                    active: true,
                });
            } else {
                let mut toggle_active = false;
                if let Some(breakpoint) = breakpoints.get_mut(&line) {
                    if !breakpoint.active {
                        breakpoint.active = true;
                        toggle_active = true;
                    }
                }
                if !toggle_active {
                    breakpoints.remove(&line);
                }
            }
            breakpoints.clone()
        })
        .unwrap();
    let source_breakpoints: Vec<SourceBreakpoint> = path_breakpoints
        .iter()
        .filter_map(|(_, b)| {
            if b.active {
                Some(SourceBreakpoint {
                    line: b.line + 1,
                    column: None,
                    condition: None,
                    hit_condition: None,
                    log_message: None,
                })
            } else {
                None
            }
        })
        .collect();
    let daps: Vec<DapId> =
        daps.with_untracked(|daps| daps.keys().cloned().collect());
    for dap_id in daps {
        common.proxy.dap_set_breakpoints(
            dap_id,
            path.to_path_buf(),
            source_breakpoints.clone(),
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Painted part: Lapce `EditorGutterView`
// ---------------------------------------------------------------------------------------------

struct GutterElement {
    view: Entity<GutterView>,
    gutter_padding_right: f64,
}

impl IntoElement for GutterElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for GutterElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<gpui::Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        Some(window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let view = self.view.read(cx);
        let editor = view.data.clone();
        let width = view.width.get();
        let gutter_padding_right = self.gutter_padding_right;
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            let mut pcx = PaintCx::new(window, cx, bounds.origin);
            paint_gutter(&mut pcx, &editor, width, gutter_padding_right);
        });

        // Lapce: gutter `PointerWheel` → `scroll_delta`
        let Some(hitbox) = hitbox.take() else { return };
        let scroll_delta = editor.editor.scroll_delta;
        let line_height = px(editor.editor.line_height(0));
        window.on_mouse_event(move |e: &ScrollEvent, phase, window, _| {
            if !phase.bubble() || !hitbox.should_handle_scroll(window) {
                return;
            }
            let d = e.delta.pixel_delta(line_height);
            scroll_delta
                .set(Vec2::new(-f32::from(d.x) as f64, -f32::from(d.y) as f64));
        });
    }
}

/// `EditorGutterView::paint` (lapce-app/src/editor/gutter.rs), verbatim in substance.
fn paint_gutter(
    cx: &mut PaintCx,
    editor_data: &EditorData,
    width: f64,
    gutter_padding_right: f64,
) {
    let viewport = editor_data.viewport().get_untracked();
    let cursor = editor_data.cursor();
    let screen_lines = editor_data.screen_lines();
    let config = editor_data.common.config;

    let kind_is_normal = editor_data.kind.with_untracked(|kind| kind.is_normal());
    let (offset, mode) = cursor.with_untracked(|c| (c.offset(), c.get_mode()));
    let config = config.get_untracked();
    let line_height = config.editor.line_height() as f64;
    let last_line = editor_data.editor.last_line();
    let current_line = editor_data
        .doc()
        .buffer
        .with_untracked(|buffer| buffer.line_of_offset(offset));

    let family: Vec<FamilyOwned> =
        FamilyOwned::parse_list(&config.editor.font_family).collect();
    let attrs = Attrs::new()
        .family(&family)
        .color(config.color(LapceColor::EDITOR_DIM))
        .font_size(config.editor.font_size() as f32);
    let attrs_list = AttrsList::new(attrs.clone());
    let current_line_attrs_list = AttrsList::new(
        attrs
            .clone()
            .color(config.color(LapceColor::EDITOR_FOREGROUND)),
    );
    let show_relative = config.core.modal
        && config.editor.modal_mode_relative_line_numbers
        && mode != Mode::Insert
        && kind_is_normal;

    screen_lines.with_untracked(|screen_lines| {
        for (line, y) in screen_lines.iter_lines_y() {
            // If it ends up outside the bounds of the file, stop trying to display line numbers
            if line > last_line {
                break;
            }

            let text = if show_relative {
                if line == current_line {
                    line + 1
                } else {
                    line.abs_diff(current_line)
                }
            } else {
                line + 1
            }
            .to_string();

            let mut text_layout = TextLayout::new();
            if line == current_line {
                text_layout.set_text(&text, current_line_attrs_list.clone(), None);
            } else {
                text_layout.set_text(&text, attrs_list.clone(), None);
            }
            let size = text_layout.size();
            let height = size.height;

            cx.draw_text(
                &text_layout,
                Point::new(
                    (width - size.width - gutter_padding_right).max(0.0),
                    y + (line_height - height) / 2.0 - viewport.y0,
                ),
            );
        }
    });

    paint_head_changes(
        cx,
        editor_data,
        viewport,
        kind_is_normal,
        &config,
        width,
        gutter_padding_right,
    );
    paint_sticky_headers(cx, editor_data, kind_is_normal, &config, width);
}

/// `EditorGutterView::paint_head_changes`.
fn paint_head_changes(
    cx: &mut PaintCx,
    e_data: &EditorData,
    viewport: Rect,
    is_normal: bool,
    config: &LapceConfig,
    width: f64,
    gutter_padding_right: f64,
) {
    if !is_normal {
        return;
    }

    let changes = e_data.doc().head_changes().get_untracked();
    let line_height = config.editor.line_height() as f64;

    let changes = changes_colors_screen(config, &e_data.editor, changes);
    for (y, height, removed, color) in changes {
        let height = if removed {
            10.0
        } else {
            height as f64 * line_height
        };
        let mut y = y - viewport.y0;
        if removed {
            y -= 5.0;
        }
        cx.fill(
            &Size::new(3.0, height)
                .to_rect()
                .with_origin(Point::new(width + 5.0 - gutter_padding_right, y)),
            color,
            0.0,
        )
    }
}

/// `EditorGutterView::paint_sticky_headers`.
fn paint_sticky_headers(
    cx: &mut PaintCx,
    editor: &EditorData,
    is_normal: bool,
    config: &LapceConfig,
    width: f64,
) {
    if !is_normal {
        return;
    }

    if !config.editor.sticky_header {
        return;
    }
    let sticky_header_height = editor.sticky_header_height.get_untracked();
    if sticky_header_height == 0.0 {
        return;
    }

    let sticky_area_rect = Size::new(width + 25.0 + 30.0, sticky_header_height)
        .to_rect()
        .with_origin(Point::new(-25.0, 0.0))
        .inflate(25.0, 0.0);
    cx.fill(
        &sticky_area_rect,
        config.color(LapceColor::LAPCE_DROPDOWN_SHADOW),
        3.0,
    );
    cx.fill(
        &sticky_area_rect,
        config.color(LapceColor::EDITOR_STICKY_HEADER_BACKGROUND),
        0.0,
    );
}

/// Build the gutter view for an editor (used by the window next to its `EditorView`).
pub fn gutter_for(
    data: EditorData,
    tab: Rc<WindowTabData>,
    cx: &mut App,
) -> Entity<GutterView> {
    cx.new(|cx| GutterView::new(data, tab, cx))
}
