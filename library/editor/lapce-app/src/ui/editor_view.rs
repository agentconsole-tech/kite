//! GPUI host for a Floem `Editor` (Phase 5.5).
//!
//! Mirrors Floem's view stack around the engine (floem 31fa8f44 `views/editor/view.rs`):
//!
//! | Floem | here |
//! |---|---|
//! | `EditorView::layout` / `compute_layout` | [`EditorElement::prepaint`]: content size, `viewport`, `parent_size` |
//! | `EditorView::paint` | [`EditorElement::paint`]: `paint_cursor` + `paint_text` on a GPUI `PaintCx` |
//! | `scroll(..).scroll_delta/scroll_to/ensure_visible` | [`ScrollState`] + the same three effects |
//! | `editor_content` pointer/key events | mouse handlers in `paint`; keys via Lapce's keymap engine |
//! | `ImePreedit` / `ImeCommit` | `EntityInputHandler` → `set_preedit` / `receive_char` |
//! | Lapce `editor_style` | [`editor_style`] fills `EditorStyle` from `LapceConfig` |
//!
//! The engine drives itself through signals (decision D21): this view publishes the viewport,
//! the engine's effects recompute wrapping and `screen_lines`, and `ViewTracker` re-renders when
//! anything painted changes.

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

use gpui::{
    App, Bounds, Context, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, InspectorElementId,
    IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Render, ScrollEvent, Style,
    UTF16Selection, Window, div, point, prelude::*, px, relative, size,
};
use lapce_core::{command::FocusCommand, mode::Mode};
use lapce_xi_rope::{Rope, rope::Utf16CodeUnitsMetric};
use peniko::kurbo::{Point, Rect, Size, Vec2};

use floem::{
    context::PaintCx,
    keyboard::Modifiers,
    pointer::{PointerInputEvent, PointerMoveEvent},
    reactive::{
        Scope, SignalGet, SignalTrack, SignalUpdate, SignalWith, ViewTracker,
    },
    text::FamilyOwned,
    views::editor::{
        Editor, EditorStyle,
        command::Command,
        text::{SimpleStyling, WrapMethod},
        view::{EditorView as FloemEditorView, LineRegion, cursor_caret},
    },
};

use crate::{
    command::{CommandExecuted, CommandKind, LapceCommand},
    config::{LapceConfig, color::LapceColor, editor::WrapStyle},
    editor::EditorData,
    keypress::{KeyPressData, KeyPressFocus, condition::Condition},
    window_tab::{Focus, WindowTabData},
};

// ---------------------------------------------------------------------------------------------
// Style from config (Lapce `editor_style` + `DocStyling`)
// ---------------------------------------------------------------------------------------------

/// Lapce `editor_wrap` (editor/view.rs).
pub fn editor_wrap(config: &LapceConfig) -> WrapMethod {
    /// Minimum width that we'll allow the view to be wrapped at.
    const MIN_WRAPPED_WIDTH: f32 = 100.0;
    match config.editor.wrap_style {
        WrapStyle::None => WrapMethod::None,
        WrapStyle::EditorWidth => WrapMethod::EditorWidth,
        WrapStyle::WrapWidth => WrapMethod::WrapWidth {
            width: (config.editor.wrap_width as f32).max(MIN_WRAPPED_WIDTH),
        },
    }
}

/// Lapce `editor_style` (editor/view.rs): the same props from the same config keys. The indent
/// style comes from the document (Lapce reads `Buffer::indent_style`).
pub fn editor_style(
    config: &LapceConfig,
    indent: lapce_core::indent::IndentStyle,
) -> EditorStyle {
    EditorStyle {
        indent_style: indent,
        caret: peniko::Brush::Solid(config.color(LapceColor::EDITOR_CARET)),
        selection: config.color(LapceColor::EDITOR_SELECTION),
        current_line: Some(config.color(LapceColor::EDITOR_CURRENT_LINE)),
        visible_whitespace: config.color(LapceColor::EDITOR_VISIBLE_WHITESPACE),
        indent_guide: config.color(LapceColor::EDITOR_INDENT_GUIDE),
        scroll_beyond_last_line: config.editor.scroll_beyond_last_line,
        text_color: Some(config.color(LapceColor::EDITOR_FOREGROUND)),
        phantom_color: config.color(LapceColor::EDITOR_DIM),
        placeholder_color: config.color(LapceColor::EDITOR_DIM),
        preedit_underline_color: config.color(LapceColor::EDITOR_FOREGROUND),
        show_indent_guide: config.editor.show_indent_guide,
        modal: config.core.modal,
        modal_relative_line: config.editor.modal_mode_relative_line_numbers,
        smart_tab: config.editor.smart_tab,
        wrap_method: editor_wrap(config),
        cursor_surrounding_lines: config.editor.cursor_surrounding_lines,
        render_whitespace: config.editor.render_whitespace,
    }
}

/// Font metrics from config, like Lapce's `DocStyling` (doc.rs) for plain documents.
pub fn simple_styling(config: &LapceConfig) -> SimpleStyling {
    let mut s = SimpleStyling::builder();
    s.font_size(config.editor.font_size())
        .line_height(config.editor.line_height() as f32)
        .font_family(FamilyOwned::parse_list(&config.editor.font_family).collect())
        .tab_width(config.editor.tab_width)
        .atomic_soft_tabs(config.editor.atomic_soft_tabs)
        .wrap(editor_wrap(config));
    s.build()
}

// ---------------------------------------------------------------------------------------------
// Scrolling (Floem `scroll` around the editor content)
// ---------------------------------------------------------------------------------------------

/// The editor owns its scroll offset (GPUI's `ScrollHandle` can't drive virtualized lines).
#[derive(Default)]
pub struct ScrollState {
    pub offset: Cell<Vec2>,
    /// Visible size (the element's bounds).
    pub size: Cell<Size>,
    /// The hosted Lapce editor: its `EditorView::layout` sizing rule applies (see [`content_size`]).
    pub lapce: RefCell<Option<EditorData>>,
}

/// Content size, as Lapce's `EditorView::layout` (editor/view.rs) computes it for a hosted
/// `EditorData`, else as Floem's `EditorView::layout`.
fn content_size(ed: &Editor, state: &ScrollState, visible: Size) -> Size {
    if let Some(e_data) = state.lapce.borrow().as_ref() {
        let editor = &e_data.editor;
        let viewport_size = visible;
        let config = e_data.common.config.get_untracked();
        let line_height = config.editor.line_height() as f64;

        let is_local = e_data.doc().content.with_untracked(|c| c.is_local());

        let width = editor.max_line_width() + 10.0;
        let width = if !is_local {
            width.max(viewport_size.width)
        } else {
            width
        };
        let last_vline = editor.last_vline().get();
        let last_vline = e_data.visual_line(last_vline);
        let last_line_height = line_height * (last_vline + 1) as f64;
        let height = last_line_height.max(line_height);
        let height = if !is_local {
            height.max(viewport_size.height)
        } else {
            height
        };

        let margin_bottom = if !is_local
            && editor.es.with_untracked(
                floem::views::editor::EditorStyle::scroll_beyond_last_line,
            ) {
            viewport_size.height.min(last_line_height) - line_height
        } else {
            0.0
        };
        return Size::new(width, height + margin_bottom);
    }
    let line_height = f64::from(ed.line_height(0));
    let width = ed.max_line_width().max(visible.width);
    let last_line_height = line_height * (ed.last_vline().get() + 1) as f64;
    let margin_bottom = if ed.es.with_untracked(|es| es.scroll_beyond_last_line()) {
        visible.height.min(last_line_height) - line_height
    } else {
        0.0
    };
    Size::new(width, last_line_height.max(visible.height) + margin_bottom)
}

/// Clamp and publish a scroll offset as the editor's viewport (Floem's scroll does both).
pub fn scroll_to(ed: &Editor, state: &ScrollState, offset: Vec2) {
    let visible = state.size.get();
    let content = content_size(ed, state, visible);
    let max = Vec2::new(
        (content.width - visible.width).max(0.0),
        (content.height - visible.height).max(0.0),
    );
    let offset = Vec2::new(offset.x.clamp(0.0, max.x), offset.y.clamp(0.0, max.y));
    state.offset.set(offset);
    let viewport = Rect::from_origin_size(offset.to_point(), visible);
    if ed.viewport.with_untracked(|v| *v != viewport) {
        ed.viewport.set(viewport);
    }
}

/// Floem scroll `ensure_visible`: pan the minimum so `rect` is inside the viewport.
fn ensure_visible(ed: &Editor, state: &ScrollState, rect: Rect) {
    let mut offset = state.offset.get();
    let size = state.size.get();
    if size.width <= 0.0 || size.height <= 0.0 {
        return;
    }
    if rect.y0 < offset.y {
        offset.y = rect.y0;
    } else if rect.y1 > offset.y + size.height {
        offset.y = rect.y1 - size.height;
    }
    if rect.x0 < offset.x {
        offset.x = rect.x0;
    } else if rect.x1 > offset.x + size.width {
        offset.x = rect.x1 - size.width;
    }
    scroll_to(ed, state, offset);
}

/// The `ensure_visible` closure of Floem's `editor_content`, verbatim in substance.
fn cursor_rect(editor: &Editor, viewport: Rect) -> Rect {
    let cursor = editor.cursor.get_untracked();
    let offset = cursor.offset();
    let LineRegion { x, width, rvline } =
        cursor_caret(editor, offset, !cursor.is_insert(), cursor.affinity);
    // TODO: don't assume line-height is constant
    let line_height = f64::from(editor.line_height(0));
    let vline = editor.vline_of_rvline(rvline);
    let rect = Rect::from_origin_size(
        (x, vline.get() as f64 * line_height),
        (width, line_height),
    )
    .inflate(10.0, 1.0);
    let smallest_distance = (viewport.y0 - rect.y0)
        .abs()
        .min((viewport.y1 - rect.y0).abs())
        .min((viewport.y0 - rect.y1).abs())
        .min((viewport.y1 - rect.y1).abs());
    let biggest_distance = (viewport.y0 - rect.y0)
        .abs()
        .max((viewport.y1 - rect.y0).abs())
        .max((viewport.y0 - rect.y1).abs())
        .max((viewport.y1 - rect.y1).abs());
    let jump_to_middle = biggest_distance > viewport.height()
        && smallest_distance > viewport.height() / 2.0;
    if jump_to_middle {
        rect.inflate(0.0, viewport.height() / 2.0)
    } else {
        let mut rect = rect;
        let cursor_surrounding_lines =
            editor.es.with(|s| s.cursor_surrounding_lines()) as f64;
        rect.y0 -= cursor_surrounding_lines * line_height;
        rect.y1 += cursor_surrounding_lines * line_height;
        rect
    }
}

// ---------------------------------------------------------------------------------------------
// The view entity
// ---------------------------------------------------------------------------------------------

pub struct EditorView {
    pub editor: Editor,
    /// Set when this view shows one of Lapce's editors (`EditorData`, via the main split): keys
    /// then bubble to the window (Lapce routes them through `WindowTabData::key_down`), text input
    /// goes to `EditorData::receive_char` and the pointer to `EditorData::pointer_*`. `None` for a
    /// bare engine editor (example, tests).
    pub data: Option<EditorData>,
    pub keypress: Rc<KeyPressData>,
    pub focus: FocusHandle,
    pub scroll: Rc<ScrollState>,
    tracker: ViewTracker,
    /// Element bounds last frame (window coords), for IME geometry and mouse mapping.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    dragging: Rc<Cell<bool>>,
    effects: Scope,
    /// Lapce's own `EditorView` (editor/view.rs: current line, diff sections, find results,
    /// document highlights, brackets/scope lines, sticky headers, scrollbar) for a hosted
    /// `EditorData`; `None` paints the bare Floem engine.
    lapce: Option<Rc<RefCell<crate::editor::view::EditorView>>>,
}

impl Drop for EditorView {
    fn drop(&mut self) {
        self.effects.dispose();
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EditorView {
    pub fn new(
        editor: Editor,
        keypress: Rc<KeyPressData>,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroll = Rc::new(ScrollState::default());
        let effects = editor.cx.get().create_child();
        // Floem `scroll_delta` / `scroll_to` / `ensure_visible`
        {
            let (ed, st) = (editor.clone(), scroll.clone());
            effects.create_effect(move |_| {
                let delta = ed.scroll_delta.get();
                if delta != Vec2::ZERO {
                    scroll_to(&ed, &st, st.offset.get() + delta);
                }
            });
        }
        {
            let (ed, st) = (editor.clone(), scroll.clone());
            effects.create_effect(move |_| {
                if let Some(to) = ed.scroll_to.get() {
                    scroll_to(&ed, &st, to);
                }
            });
        }
        {
            let (ed, st) = (editor.clone(), scroll.clone());
            // Floem tracks exactly `cursor` and the doc signal here. Tracking `cache_rev` too
            // would run this mid-edit (text changed, cursor not yet moved) on stale positions.
            effects.create_effect(move |_| {
                ed.cursor.track();
                ed.doc_signal().track();
                let viewport = ed.viewport.get_untracked();
                let rect = cursor_rect(&ed, viewport);
                ensure_visible(&ed, &st, rect);
            });
        }
        editor.editor_view_id.set(Some(cx.entity_id()));
        Self {
            editor,
            data: None,
            keypress,
            focus: cx.focus_handle(),
            scroll,
            tracker: ViewTracker::new(cx),
            bounds: Rc::default(),
            dragging: Rc::default(),
            effects,
            lapce: None,
        }
    }

    /// A view over one of Lapce's editors (`EditorData` in `MainSplitData::editors`).
    pub fn for_data(
        data: EditorData,
        keypress: Rc<KeyPressData>,
        tab: &WindowTabData,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_active = editor_is_active(&data, tab);
        Self::for_data_with(data, keypress, tab, is_active, cx)
    }

    /// [`Self::for_data`] with the caller's `is_active` (the diff editor's sides use theirs).
    pub fn for_data_with(
        data: EditorData,
        keypress: Rc<KeyPressData>,
        tab: &WindowTabData,
        is_active: impl Fn(bool) -> bool + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::new((*data.editor).clone(), keypress, cx);
        // Lapce's `editor_view(..)`: its effects live in this view's scope; its view id (repaint/
        // relayout requests from those effects) is this entity.
        let lapce = floem::reactive::with_scope(view.effects, || {
            crate::editor::view::editor_view(
                data.clone(),
                tab.terminal.breakline,
                is_active,
            )
        });
        lapce.id().bind(cx.entity_id(), None);
        view.lapce = Some(Rc::new(RefCell::new(lapce)));
        // Lapce `editor_style(config, doc, s)` as Floem's style pass ran it: tracks `config` and
        // the doc signal (the indent style is read untracked).
        {
            let (ed, config, doc) =
                (view.editor.clone(), data.common.config, data.doc_signal());
            view.effects.create_effect(move |_| {
                let config = config.get();
                let doc = doc.get();
                let indent = doc
                    .buffer
                    .with_untracked(lapce_core::buffer::Buffer::indent_style);
                ed.es.set(editor_style(&config, indent));
            });
        }
        *view.scroll.lapce.borrow_mut() = Some(data.clone());
        view.data = Some(data);
        view
    }

    /// Typed text: Lapce's `EditorData::receive_char` (completion, auto-pairs, find input) when
    /// hosting an `EditorData`, else the engine's.
    fn receive_char(&self, text: &str) {
        match &self.data {
            Some(data) => data.receive_char(text),
            None => self.editor.receive_char(text),
        }
    }

    /// Run a command from Lapce's registry on this editor (Lapce `EditorData::run_command` for the
    /// editor-core kinds; workbench-level kinds are not this view's).
    pub fn run_command(
        &self,
        cmd: &LapceCommand,
        count: Option<usize>,
        mods: Modifiers,
    ) -> CommandExecuted {
        let floem_cmd = match &cmd.kind {
            CommandKind::Edit(c) => Command::Edit(c.clone()),
            CommandKind::Move(c) => Command::Move(c.clone()),
            CommandKind::Scroll(c) => Command::Scroll(c.clone()),
            CommandKind::MotionMode(c) => Command::MotionMode(c.clone()),
            CommandKind::MultiSelection(c) => Command::MultiSelection(c.clone()),
            CommandKind::Focus(_) | CommandKind::Workbench(_) => {
                return CommandExecuted::No;
            }
        };
        let ed = &self.editor;
        ed.doc().run_command(ed, &floem_cmd, count, mods)
    }

    fn key_down(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.data.is_some() {
            // Lapce: the window root handles keys (`WindowTabData::key_down`)
            return;
        }
        let keypress = self.keypress.clone();
        let handled = crate::clipboard::with_clipboard(cx, |_| {
            keypress.key_down(e, &EditorFocus { view: self }).handled
        });
        let _ = window;
        if handled {
            cx.stop_propagation();
        }
    }

    /// Map a window position to editor content coordinates (Floem pointer positions).
    fn content_origin(&self) -> gpui::Point<Pixels> {
        let b = self
            .bounds
            .get()
            .map_or(gpui::Point::default(), |b| b.origin);
        let off = self.scroll.offset.get();
        b - point(px(off.x as f32), px(off.y as f32))
    }
}

/// `KeyPressFocus` for the editor (Lapce `EditorData`'s impl, editor-core subset for now:
/// conditions and editor-specific commands arrive with `EditorData` in 5.11).
struct EditorFocus<'a> {
    view: &'a EditorView,
}

impl std::fmt::Debug for EditorFocus<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EditorFocus")
    }
}

impl KeyPressFocus for EditorFocus<'_> {
    fn get_mode(&self) -> Mode {
        self.view.editor.cursor.with_untracked(|c| c.get_mode())
    }

    fn check_condition(&self, condition: Condition) -> bool {
        matches!(condition, Condition::EditorFocus)
    }

    fn run_command(
        &self,
        command: &LapceCommand,
        count: Option<usize>,
        mods: Modifiers,
    ) -> CommandExecuted {
        if let CommandKind::Focus(FocusCommand::ModalClose) = command.kind {
            return CommandExecuted::No;
        }
        self.view.run_command(command, count, mods)
    }

    fn receive_char(&self, c: &str) {
        self.view.editor.receive_char(c);
    }
}

impl Render for EditorView {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // Everything paint reads, tracked: a change re-renders this view (D21)
        let ed = self.editor.clone();
        self.tracker.track(move || {
            ed.doc_signal().track();
            ed.doc().cache_rev().track();
            ed.cursor.track();
            ed.screen_lines.track();
            ed.cursor_info.hidden.track();
            ed.es.track();
            ed.style_signal().track();
            ed.viewport.track();
        });
        div()
            .size_full()
            .track_focus(&self.focus)
            .cursor_text()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                this.key_down(e, window, cx)
            }))
            .child(EditorElement { view: cx.entity() })
    }
}

// ---------------------------------------------------------------------------------------------
// Element
// ---------------------------------------------------------------------------------------------

pub struct EditorElement {
    view: Entity<EditorView>,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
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
        cx: &mut App,
    ) -> Self::PrepaintState {
        let view = self.view.read(cx);
        view.bounds.set(Some(bounds));
        let ed = view.editor.clone();
        let scroll = view.scroll.clone();
        let visible = Size::new(
            f32::from(bounds.size.width) as f64,
            f32::from(bounds.size.height) as f64,
        );
        // Floem layout: fill the text layout cache for the screen lines (max width is correct)
        let screen_lines = ed.screen_lines.get_untracked();
        for (line, _) in screen_lines.iter_lines_y() {
            ed.text_layout(line);
        }
        // Floem compute_layout: parent size and viewport
        let parent = Rect::from_origin_size(Point::ZERO, visible);
        if ed.parent_size.with_untracked(|p| *p != parent) {
            ed.parent_size.set(parent);
        }
        if scroll.size.get() != visible {
            scroll.size.set(visible);
        }
        scroll_to(&ed, &scroll, scroll.offset.get());
        // Floem `on_move`: only on change (popups place themselves from it; an unconditional set
        // re-rendered them every frame, which re-rendered this, forever)
        let origin = Point::new(
            f32::from(bounds.origin.x) as f64,
            f32::from(bounds.origin.y) as f64,
        );
        if ed.window_origin.get_untracked() != origin {
            ed.window_origin.set(origin);
        }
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
        let ed = view.editor.clone();
        let focus = view.focus.clone();
        let lapce = view.lapce.clone();
        let content_origin = view.content_origin();
        let viewport = ed.viewport.get_untracked();

        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            let mut pcx = PaintCx::new(window, cx, content_origin);
            pcx.clip(&viewport);
            if let Some(lapce) = &lapce {
                // Lapce's paint order (editor/view.rs `View::paint`)
                lapce.borrow_mut().paint(&mut pcx);
            } else {
                let screen_lines = ed.screen_lines.get_untracked();
                FloemEditorView::paint_cursor(&mut pcx, &ed, &screen_lines);
                let screen_lines = ed.screen_lines.get_untracked();
                FloemEditorView::paint_text(
                    &mut pcx,
                    Some(&focus),
                    &ed,
                    viewport,
                    true,
                    &screen_lines,
                );
            }
        });

        // ---- pointer (Floem editor_content) ----
        let Some(hitbox) = hitbox.take() else { return };
        let v = self.view.clone();
        window.on_mouse_event({
            let v = v.clone();
            let hitbox = hitbox.clone();
            move |e: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble() || !hitbox.is_hovered(window) {
                    return;
                }
                v.update(cx, |this, cx| {
                    window.focus(&this.focus, cx);
                    let ev = PointerInputEvent::from_down(e, this.content_origin());
                    if e.button == MouseButton::Left {
                        this.dragging.set(true);
                    }
                    match &this.data {
                        Some(data) => data.pointer_down(&ev),
                        None => this.editor.pointer_down(&ev),
                    }
                });
                // upstream `on_event_cont(PointerDown)`: the press continues to the parents
                // (editor tab focus, a diff side's `focus_right`, the root's pointer keymaps)
            }
        });
        window.on_mouse_event({
            let v = v.clone();
            let hitbox = hitbox.clone();
            move |e: &MouseMoveEvent, phase, window, cx| {
                if !phase.bubble() {
                    return;
                }
                v.update(cx, |this, _| {
                    // Floem: moves go to the editor while hovered or while a drag-select is active
                    if this.dragging.get() || hitbox.is_hovered(window) {
                        let ev =
                            PointerMoveEvent::from_move(e, this.content_origin());
                        match &this.data {
                            Some(data) => data.pointer_move(&ev),
                            None => this.editor.pointer_move(&ev),
                        }
                    }
                });
            }
        });
        window.on_mouse_event({
            let v = v.clone();
            move |e: &MouseUpEvent, phase, _, cx| {
                if !phase.bubble() {
                    return;
                }
                v.update(cx, |this, _| {
                    if this.dragging.replace(false) || e.button != MouseButton::Left
                    {
                        let ev =
                            PointerInputEvent::from_up(e, this.content_origin());
                        match &this.data {
                            Some(data) => data.pointer_up(&ev),
                            None => this.editor.pointer_up(&ev),
                        }
                    }
                });
            }
        });
        window.on_mouse_event({
            let v = v.clone();
            move |e: &ScrollEvent, phase, window, cx| {
                // not `is_hovered`: that is false right after keyboard input (GPUI hover
                // modality), and scrolling after typing must work
                if !phase.bubble() || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let line_height = px(v.read(cx).editor.line_height(0));
                let d = e.delta.pixel_delta(line_height);
                v.update(cx, |this, _| {
                    let offset = this.scroll.offset.get()
                        - Vec2::new(f32::from(d.x) as f64, f32::from(d.y) as f64);
                    scroll_to(&this.editor, &this.scroll, offset);
                });
                cx.stop_propagation();
            }
        });
    }
}

// ---------------------------------------------------------------------------------------------
// IME / text input (S4 model on the engine's preedit; D12)
// ---------------------------------------------------------------------------------------------

/// Byte ↔ UTF-16 over the document *with the preedit spliced in at its offset*, the text the
/// platform IME sees (Floem's preedit is phantom text in the document).
struct VirtualText {
    rope: Rope,
    preedit: Option<(usize, String)>,
}

impl VirtualText {
    fn of(ed: &Editor) -> Self {
        let doc = ed.doc();
        let preedit = doc
            .preedit()
            .preedit
            .with_untracked(|p| p.as_ref().map(|p| (p.offset, p.text.clone())));
        Self {
            rope: doc.text(),
            preedit,
        }
    }

    fn utf16_of_byte(&self, byte: usize) -> usize {
        self.rope
            .count::<Utf16CodeUnitsMetric>(byte.min(self.rope.len()))
    }

    fn byte_of_utf16(&self, u: usize) -> usize {
        let total = self.rope.measure::<Utf16CodeUnitsMetric>();
        self.rope
            .count_base_units::<Utf16CodeUnitsMetric>(u.min(total))
    }

    fn preedit_utf16(&self) -> Option<(usize, usize)> {
        self.preedit
            .as_ref()
            .map(|(off, t)| (self.utf16_of_byte(*off), t.encode_utf16().count()))
    }

    /// Virtual UTF-16 offset → document byte offset (positions inside the preedit clamp to it).
    fn doc_byte(&self, v: usize) -> usize {
        match self.preedit_utf16() {
            Some((start, len)) if v >= start + len => self.byte_of_utf16(v - len),
            Some((start, _)) if v >= start => self.byte_of_utf16(start),
            _ => self.byte_of_utf16(v),
        }
    }

    /// Document byte offset → virtual UTF-16 offset (text after the preedit shifts by its length).
    fn virtual_utf16(&self, byte: usize) -> usize {
        let u = self.utf16_of_byte(byte);
        match (&self.preedit, self.preedit_utf16()) {
            (Some((o, _)), Some((_, len))) if byte > *o => u + len,
            _ => u,
        }
    }

    fn slice(&self, r: Range<usize>) -> String {
        let mut s = String::new();
        let pre = self.preedit_utf16();
        let (start, end) = (r.start, r.end);
        match pre {
            None => {
                let (a, b) = (self.byte_of_utf16(start), self.byte_of_utf16(end));
                s.push_str(&self.rope.slice_to_cow(a..b));
            }
            Some((p0, len)) => {
                let text = &self.preedit.as_ref().unwrap().1;
                // before the preedit
                if start < p0 {
                    let (a, b) =
                        (self.byte_of_utf16(start), self.byte_of_utf16(end.min(p0)));
                    s.push_str(&self.rope.slice_to_cow(a..b));
                }
                // inside
                let (i0, i1) = (start.max(p0), end.min(p0 + len));
                if i0 < i1 {
                    let units: Vec<u16> = text.encode_utf16().collect();
                    s.push_str(&String::from_utf16_lossy(&units[i0 - p0..i1 - p0]));
                }
                // after
                if end > p0 + len {
                    let a = self.byte_of_utf16(start.max(p0 + len) - len);
                    let b = self.byte_of_utf16(end - len);
                    s.push_str(&self.rope.slice_to_cow(a..b));
                }
            }
        }
        s
    }
}

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let vt = VirtualText::of(&self.editor);
        *adjusted = Some(range.clone());
        Some(vt.slice(range))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let vt = VirtualText::of(&self.editor);
        let range = match vt.preedit_utf16() {
            Some((start, len)) => {
                // caret inside the marked text (Floem `Preedit::cursor`, bytes in the preedit)
                let text = &vt.preedit.as_ref().unwrap().1;
                let c = self
                    .editor
                    .doc()
                    .preedit()
                    .preedit
                    .with_untracked(|p| p.as_ref().and_then(|p| p.cursor))
                    .map_or(len, |(_, e)| {
                        text[..e.min(text.len())].encode_utf16().count()
                    });
                start + c..start + c
            }
            None => {
                let (start, end) =
                    self.editor.cursor.with_untracked(|c| match &c.mode {
                        lapce_core::cursor::CursorMode::Insert(sel) => sel
                            .regions()
                            .last()
                            .map_or((c.offset(), c.offset()), |r| {
                                (r.min(), r.max())
                            }),
                        _ => (c.offset(), c.offset()),
                    });
                vt.utf16_of_byte(start)..vt.utf16_of_byte(end)
            }
        };
        Some(UTF16Selection {
            range,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let vt = VirtualText::of(&self.editor);
        vt.preedit_utf16().map(|(s, l)| s..s + l)
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        // Floem ImeCommit with the current preedit text
        let text = self
            .editor
            .doc()
            .preedit()
            .preedit
            .with_untracked(|p| p.as_ref().map(|p| p.text.clone()));
        if let Some(text) = text {
            self.editor.clear_preedit();
            self.receive_char(&text);
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_preedit = self
            .editor
            .doc()
            .preedit()
            .preedit
            .with_untracked(|p| p.is_some());
        if let Some(r) = range.filter(|_| !had_preedit) {
            // IME replacing committed text (accent picker, Korean): select it first
            let vt = VirtualText::of(&self.editor);
            let (a, b) = (vt.doc_byte(r.start), vt.doc_byte(r.end));
            if a != b {
                self.editor.cursor.update(|c| {
                    c.set_insert(lapce_core::selection::Selection::region(a, b))
                });
            }
        }
        // Floem ImeCommit
        self.editor.clear_preedit();
        crate::clipboard::with_clipboard(cx, |_| self.receive_char(text));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        // Floem ImePreedit { text, cursor } (cursor in bytes of the preedit text)
        if new_text.is_empty() {
            self.editor.clear_preedit();
            return;
        }
        let units: Vec<u16> = new_text.encode_utf16().collect();
        let byte =
            |u: usize| String::from_utf16_lossy(&units[..u.min(units.len())]).len();
        let cursor = new_selected.map(|r| (byte(r.start), byte(r.end)));
        let offset = self.editor.cursor.with_untracked(|c| c.offset());
        self.editor
            .set_preedit(new_text.to_string(), cursor, offset);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let vt = VirtualText::of(&self.editor);
        let offset = vt.doc_byte(range.start);
        let affinity = self.editor.cursor.with_untracked(|c| c.affinity);
        let (top, below) = self.editor.points_of_offset(offset, affinity);
        let off = self.scroll.offset.get();
        let origin = element_bounds.origin
            + point(px((top.x - off.x) as f32), px((top.y - off.y) as f32));
        Some(Bounds::new(
            origin,
            size(px(1.0), px((below.y - top.y) as f32)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let o = self.content_origin();
        let rel = p - o;
        let (offset, _) = self.editor.offset_of_point(
            Mode::Insert,
            Point::new(f32::from(rel.x) as f64, f32::from(rel.y) as f64),
        );
        Some(VirtualText::of(&self.editor).virtual_utf16(offset))
    }

    /// D12: text arrives here (not from key-down) whenever the editor takes text: Insert mode,
    /// or a pending vim char (`f`/`t`/`r`, 5.12).
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.editor.cursor.with_untracked(|c| c.is_insert())
    }
}

/// Lapce `editor_tab_content`'s `is_active` for an editor child, verbatim (shared by the editor
/// content and its find view).
pub fn editor_is_active(
    data: &EditorData,
    tab: &WindowTabData,
) -> impl Fn(bool) -> bool + Copy + 'static {
    let editor_scope = data.scope;
    let editor_tab_id = data.editor_tab_id;
    let focus = tab.common.focus;
    let active_editor_tab = tab.main_split.active_editor_tab;
    move |tracked: bool| {
        editor_scope.track();
        let focus = if tracked {
            focus.get()
        } else {
            focus.get_untracked()
        };
        if let Focus::Workbench = focus {
            let active_editor_tab = if tracked {
                active_editor_tab.get()
            } else {
                active_editor_tab.get_untracked()
            };
            let editor_tab = if tracked {
                editor_tab_id.get()
            } else {
                editor_tab_id.get_untracked()
            };
            editor_tab.is_some() && editor_tab == active_editor_tab
        } else {
            false
        }
    }
}
