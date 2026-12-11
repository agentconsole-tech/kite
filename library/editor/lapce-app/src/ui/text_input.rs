//! Lapce's single-line text input (Phase 7.6), the GPUI port of `lapce-app/src/text_input.rs`.
//!
//! Upstream's `TextInput` is a **renderer over a real local `EditorData`** (`Editors::make_local`):
//! editing, selection, word movement, clipboard and undo are the editor's; the view only lays out
//! one line of text, paints selection / placeholder / preedit / caret, keeps the caret visible by
//! scrolling horizontally, and turns pointer and IME events into cursor and preedit updates. This
//! file keeps that design and the same builder API. Upstream's file is view code only (no data
//! part), so there is no data file at the Lapce path.
//!
//! | Floem (`text_input.rs`) | here |
//! |---|---|
//! | `TextInputBuilder` (`is_focused`, `value`, `key_focus`, `build`, `build_editor`) | same names; `build*` take the GPUI `Context` |
//! | the content effect (buffer + preedit spliced at the caret) | [`read_frame`], read in one `ViewTracker` pass |
//! | `TextInput::placeholder`, `on_cursor_pos`, `editor`, `doc_signal`, `doc`, `cursor` | same |
//! | `.keyboard_navigable()`, `.request_focus(..)`, `on_event_*(FocusGained/FocusLost/PointerDown)` | [`TextInput::keyboard_navigable`], [`TextInput::request_focus`], [`TextInput::on_focus_gained`] / [`on_focus_lost`](TextInput::on_focus_lost) / [`on_pointer_down`](TextInput::on_pointer_down) |
//! | `style(.. editor_style(..).padding_horiz(10).padding_vert(6))` | text color from the config, font inherited from the parent (GPUI text style), [`TextInput::padding`] |
//! | `layout` / `compute_layout` / `paint` / `clamp_text_viewport` / `ensure_cursor_visible` | [`TextInputElement`], same math |
//! | `KeyDown` → `keypress.key_down(key_focus or editor)` | `on_key_down`, only while the input has *keyboard focus* (below) |
//! | `ImePreedit` / `ImeCommit` | `EntityInputHandler` (D12: all text arrives here) |
//!
//! **Two kinds of focus, as upstream.**
//! - *Keyboard focus* (Floem's view focus: `keyboard_navigable` click, `request_focus`, a
//!   `ViewId::request_focus`): the input runs keys itself through Lapce's keymaps with `key_focus`
//!   (or its editor) as the `KeyPressFocus`; unhandled keys bubble to the window root. Sets
//!   `common.keyboard_focus` like upstream's `FocusGained`.
//! - *`is_focused` only* (palette, rename, find, global search, plugin search): upstream never
//!   focused the view; the window routes keys by `Focus` to the owning data. GPUI only delivers
//!   text to the focused element's input handler, so while `is_focused()` is true the input takes
//!   GPUI focus *without* keyboard focus: keys still bubble to the root unhandled, and typed text
//!   goes to the editor (what the owner's `receive_char` does: `PaletteData`, `RenameData`,
//!   `GlobalSearchData`, `PluginData`, the find editors). When `is_focused()` turns false the
//!   input gives GPUI focus back.
//!
//! **Single line.** Newline commands are swallowed while the input runs keys on its own editor
//! (with a `key_focus`, that owner gets them: the file explorer finishes naming on Enter), and
//! newlines in typed/IME/pasted text become spaces (upstream inserted them; Lapce's settings code trims
//! them with a "FIXME").
//!
//! **Blur (G31).** GPUI blurs on window deactivation, Floem did not: blur handling is skipped
//! while the window is inactive.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use floem::{
    ViewId,
    context::PaintCx,
    kurbo::Stroke,
    peniko::kurbo::{Line, Point, Rect, Size, Vec2},
    reactive::{
        Memo, RwSignal, Scope, SignalGet, SignalUpdate, SignalWith, ViewTracker,
    },
    text::{Attrs, AttrsList, FamilyOwned, TextLayout, Weight},
};
use gpui::{
    App, Bounds, Context, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, InspectorElementId,
    IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Render, ScrollEvent, Style, Subscription,
    UTF16Selection, Window, div, point, prelude::*, px, relative, size,
};
use lapce_core::{
    buffer::rope_text::RopeText,
    command::EditCommand,
    cursor::{Cursor, CursorMode},
    mode::Mode,
    selection::Selection,
};
use lapce_xi_rope::Rope;

use crate::{
    command::{CommandExecuted, CommandKind, LapceCommand},
    config::{LapceConfig, color::LapceColor},
    doc::Doc,
    editor::{DocSignal, EditorData},
    keypress::{KeyPressFocus, condition::Condition},
    main_split::Editors,
    window_tab::CommonData,
};

// ---------------------------------------------------------------------------------------------
// Builder (upstream API)
// ---------------------------------------------------------------------------------------------

/// Builder for creating a [`TextInput`] easily.
pub struct TextInputBuilder {
    is_focused: Option<Box<dyn Fn() -> bool>>,
    // TODO: it'd be nice to not need to box this
    key_focus: Option<Box<dyn KeyPressFocus>>,
    value: Option<Rope>,
}

impl Default for TextInputBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl TextInputBuilder {
    pub fn new() -> Self {
        Self {
            is_focused: None,
            key_focus: None,
            value: None,
        }
    }

    /// Whether the owner considers this input focused (e.g. `focus.get() == Focus::Palette`).
    /// Reactive: read inside a memo. The input is also focused while it has keyboard focus.
    pub fn is_focused(mut self, is_focused: impl Fn() -> bool + 'static) -> Self {
        self.is_focused = Some(Box::new(is_focused));
        self
    }

    /// Initialize with a specific value.
    /// If this is set it will apply the value via reloading the editor's doc as pristine.
    pub fn value(mut self, value: impl Into<Rope>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn key_focus(mut self, key_focus: impl KeyPressFocus + 'static) -> Self {
        self.key_focus = Some(Box::new(key_focus));
        self
    }

    /// Build on a new local editor in `editors`; the editor is removed when the input is dropped
    /// (upstream `on_cleanup`). Call inside `cx.new(|cx| ..)`.
    pub fn build(
        self,
        cx: Scope,
        editors: Editors,
        common: Rc<CommonData>,
        gcx: &mut Context<TextInput>,
    ) -> TextInput {
        let editor = editors.make_local(cx, common);
        let mut input = self.build_editor(editor, gcx);
        input.owned_by = Some(editors);
        input
    }

    /// Build the text input with a specific editor.
    /// This function does *not* perform add/cleanup the editor to/from [`Editors`]
    pub fn build_editor(
        self,
        editor: EditorData,
        cx: &mut Context<TextInput>,
    ) -> TextInput {
        if let Some(value) = self.value {
            editor.doc().reload(value, true);
        }
        TextInput::new(editor, self.key_focus, self.is_focused, cx)
    }
}

// ---------------------------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------------------------

type Callback = Rc<dyn Fn()>;

/// Layout and scroll state shared by the view, its element and the IME handler (element-relative
/// Lapce px times the UI scale, like upstream's view-relative coordinates).
#[derive(Default)]
struct State {
    text_layout: RefCell<Option<TextLayout>>,
    placeholder_layout: RefCell<Option<TextLayout>>,
    /// Upstream `text_rect`: the element minus horizontal padding.
    text_rect: Cell<Rect>,
    /// Upstream `text_viewport`: the visible part of the text (origin = horizontal scroll).
    text_viewport: Cell<Rect>,
    /// Upstream text-node location (padding left / centered vertically).
    location: Cell<Point>,
    cursor_pos: Cell<Option<Point>>,
    bounds: Cell<Option<Bounds<Pixels>>>,
    dragging: Cell<bool>,
    /// Painted the placeholder last frame (tests).
    placeholder_shown: Cell<bool>,
    /// Content length (bytes, with preedit) of the last layout.
    content_len: Cell<usize>,
}

pub struct TextInput {
    id: ViewId,
    editor: EditorData,
    key_focus: Option<Box<dyn KeyPressFocus>>,
    /// The owner's `is_focused` (without keyboard focus).
    external_focus: Option<Memo<bool>>,
    /// Upstream `is_focused` memo: owner's or keyboard focus.
    is_focused: Memo<bool>,
    /// Upstream `keyboard_focus`: Floem's view focus.
    keyboard_focus: RwSignal<bool>,
    placeholder: Option<Rc<dyn Fn() -> String>>,
    on_cursor_pos: Option<Rc<dyn Fn(Point)>>,
    on_focus_gained: Vec<Callback>,
    on_focus_lost: Vec<Callback>,
    on_pointer_down: Vec<Callback>,
    keyboard_navigable: bool,
    pending_request_focus: bool,
    padding: (f64, f64),
    pub focus: FocusHandle,
    state: Rc<State>,
    tracker: ViewTracker,
    scope: Scope,
    owned_by: Option<Editors>,
    subs: Vec<Subscription>,
    bound: bool,
    /// GPUI focus was taken because `is_focused()` (not keyboard focus); consumed by `on_focus`.
    pending_auto_focus: bool,
    has_focus: bool,
    last_is_focused: bool,
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for TextInput {
    fn drop(&mut self) {
        REGISTRY.with(|r| r.borrow_mut().remove(&self.id));
        self.id.unbind();
        if let Some(editors) = self.owned_by {
            editors.remove(self.editor.id());
        }
        self.scope.dispose();
    }
}

thread_local! {
    /// Live inputs: their focus handle and `is_focused` memo ([`claims_focus`]).
    static REGISTRY: RefCell<HashMap<ViewId, (FocusHandle, Memo<bool>)>> =
        RefCell::default();
}

/// True when a text input that wants focus (`is_focused()`) holds GPUI focus. The window's
/// focus-follows-`Focus` logic must not take focus away from it (e.g. the find input while
/// `Focus::Workbench`).
pub fn claims_focus(window: &Window) -> bool {
    REGISTRY.with(|r| {
        r.borrow().values().any(|(h, m)| {
            h.is_focused(window) && m.try_get_untracked().unwrap_or(false)
        })
    })
}

/// A key that produces text (no Ctrl/Cmd/Fn). While an input has keyboard focus such keys must
/// reach its input handler, so the window root should not route them to the workbench (upstream
/// the input consumed them via `receive_char` before they bubbled).
pub fn is_text_key(e: &KeyDownEvent) -> bool {
    let m = &e.keystroke.modifiers;
    e.keystroke
        .key_char
        .as_ref()
        .is_some_and(|c| !c.is_empty() && c.chars().all(|c| !c.is_control()))
        && !m.control
        && !m.platform
        && !m.function
}

impl TextInput {
    fn new(
        editor: EditorData,
        key_focus: Option<Box<dyn KeyPressFocus>>,
        is_focused: Option<Box<dyn Fn() -> bool>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = editor.scope.create_child();
        let keyboard_focus = scope.create_rw_signal(false);
        let external_focus = is_focused.map(|f| scope.create_memo(move |_| f()));
        let is_focused = scope.create_memo(move |_| {
            external_focus.is_some_and(|m| m.get()) || keyboard_focus.get()
        });
        let id = ViewId::new();
        let focus = cx.focus_handle();
        REGISTRY.with(|r| r.borrow_mut().insert(id, (focus.clone(), is_focused)));
        Self {
            id,
            editor,
            key_focus,
            external_focus,
            is_focused,
            keyboard_focus,
            placeholder: None,
            on_cursor_pos: None,
            on_focus_gained: Vec::new(),
            on_focus_lost: Vec::new(),
            on_pointer_down: Vec::new(),
            keyboard_navigable: false,
            pending_request_focus: false,
            padding: (10.0, 6.0),
            focus,
            state: Rc::default(),
            tracker: ViewTracker::new(cx),
            scope,
            owned_by: None,
            subs: Vec::new(),
            bound: false,
            pending_auto_focus: false,
            has_focus: false,
            last_is_focused: false,
        }
    }

    // ---- upstream `TextInput` API ----

    pub fn placeholder(
        mut self,
        placeholder: impl Fn() -> String + 'static,
    ) -> Self {
        self.placeholder = Some(Rc::new(placeholder));
        self
    }

    pub fn on_cursor_pos(mut self, cursor_pos: impl Fn(Point) + 'static) -> Self {
        self.on_cursor_pos = Some(Rc::new(cursor_pos));
        self
    }

    pub fn editor(&self) -> EditorData {
        self.editor.clone()
    }

    pub fn doc_signal(&self) -> DocSignal {
        self.editor.doc_signal()
    }

    pub fn doc(&self) -> Rc<Doc> {
        self.editor.doc()
    }

    pub fn cursor(&self) -> RwSignal<Cursor> {
        self.editor.cursor()
    }

    /// Floem's view id (bound to this entity and its focus handle on first render):
    /// `id().request_focus()` gives the input keyboard focus.
    pub fn id(&self) -> ViewId {
        self.id
    }

    // ---- Floem view decorators used by the call sites ----

    /// Floem `keyboard_navigable`: a click (or Tab) gives the input keyboard focus.
    pub fn keyboard_navigable(mut self) -> Self {
        self.keyboard_navigable = true;
        self.focus = self.focus.clone().tab_stop(true);
        REGISTRY.with(|r| {
            r.borrow_mut()
                .insert(self.id, (self.focus.clone(), self.is_focused))
        });
        self
    }

    /// Floem `request_focus(|| {})`: take keyboard focus on first render.
    pub fn request_focus(mut self) -> Self {
        self.pending_request_focus = true;
        self
    }

    /// Floem `on_event_stop(EventListener::FocusGained, ..)`.
    pub fn on_focus_gained(mut self, f: impl Fn() + 'static) -> Self {
        self.on_focus_gained.push(Rc::new(f));
        self
    }

    /// Floem `on_event_stop(EventListener::FocusLost, ..)` (not on window deactivation, G31).
    pub fn on_focus_lost(mut self, f: impl Fn() + 'static) -> Self {
        self.on_focus_lost.push(Rc::new(f));
        self
    }

    /// Floem `on_event_cont(EventListener::PointerDown, ..)`.
    pub fn on_pointer_down(mut self, f: impl Fn() + 'static) -> Self {
        self.on_pointer_down.push(Rc::new(f));
        self
    }

    /// Upstream style `padding_horiz(h).padding_vert(v)` (default 10 × 6, Lapce px).
    pub fn padding(mut self, horiz: f64, vert: f64) -> Self {
        self.padding = (horiz, vert);
        self
    }

    // ---- state queries ----

    /// Upstream `is_focused` memo value.
    pub fn is_focused_now(&self) -> bool {
        self.is_focused.get_untracked()
    }

    /// Floem view focus (keys run by this input).
    pub fn has_keyboard_focus(&self) -> bool {
        self.keyboard_focus.get_untracked()
    }

    /// The placeholder was painted in the last frame.
    pub fn placeholder_shown(&self) -> bool {
        self.state.placeholder_shown.get()
    }

    /// Horizontal scroll of the text (upstream `text_viewport.x0`).
    pub fn scroll_x(&self) -> f64 {
        self.state.text_viewport.get().x0
    }

    /// Bounds of the input last frame (window coordinates).
    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.state.bounds.get()
    }

    // ---- focus ----

    /// Take keyboard focus (upstream `FocusGained` on a focused view).
    pub fn focus_keyboard(&mut self, window: &mut Window, cx: &mut App) {
        self.keyboard_focus.set(true);
        self.editor.common.keyboard_focus.set(Some(self.id));
        self.pending_auto_focus = false;
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
    }

    fn on_focus_in(&mut self) {
        if self.has_focus {
            // window re-activation after a deactivation blur we ignored (G31)
            return;
        }
        self.has_focus = true;
        if std::mem::take(&mut self.pending_auto_focus) {
            // focused because `is_focused()`: no keyboard focus (upstream never focused it)
        } else {
            self.keyboard_focus.set(true);
            self.editor.common.keyboard_focus.set(Some(self.id));
        }
        for f in self.on_focus_gained.clone() {
            f();
        }
    }

    fn on_focus_out(&mut self, window: &Window) {
        if !window.is_window_active() {
            // G31: Floem sent no FocusLost on window deactivation
            return;
        }
        if !self.has_focus {
            return;
        }
        self.has_focus = false;
        self.pending_auto_focus = false;
        self.keyboard_focus.set(false);
        let common_keyboard_focus = self.editor.common.keyboard_focus;
        if common_keyboard_focus.get_untracked() == Some(self.id) {
            common_keyboard_focus.set(None);
        }
        for f in self.on_focus_lost.clone() {
            f();
        }
    }

    /// GPUI focus follows `is_focused()` (text only reaches the focused element).
    fn follow_focus(&mut self, is_focused: bool, window: &mut Window, cx: &mut App) {
        if std::mem::take(&mut self.pending_request_focus) {
            self.focus_keyboard(window, cx);
        }
        let external = self.external_focus.is_some_and(|m| m.get_untracked());
        let focused = self.focus.is_focused(window);
        if external && !focused && window.is_window_active() {
            self.pending_auto_focus = !self.keyboard_focus.get_untracked();
            window.focus(&self.focus, cx);
        } else if self.last_is_focused && !is_focused && focused {
            // the owner moved focus away (e.g. palette closed) and nobody took it yet
            window.blur(cx);
        }
        self.last_is_focused = is_focused;
    }

    fn ensure_subscriptions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bound {
            return;
        }
        self.bound = true;
        self.id.bind(
            cx.entity_id(),
            Some((window.window_handle(), self.focus.clone())),
        );
        let focus = self.focus.clone();
        self.subs
            .push(cx.on_focus(&focus, window, |this, _, _| this.on_focus_in()));
        self.subs.push(
            cx.on_blur(&focus, window, |this, window, _| this.on_focus_out(window)),
        );
    }

    // ---- keys and text ----

    fn keys_focus(&self) -> &dyn KeyPressFocus {
        match &self.key_focus {
            Some(k) => k.as_ref(),
            None => &self.editor,
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.keyboard_focus.get_untracked() {
            // `is_focused`-only: the window routes keys by `Focus` (upstream)
            return;
        }
        let keypress = self.editor.common.keypress.get_untracked();
        let handled = crate::clipboard::with_clipboard(cx, |_| {
            match &self.key_focus {
                // the owner decides what Enter does (e.g. the file explorer finishes naming)
                Some(key_focus) => keypress.key_down(e, key_focus.as_ref()).handled,
                // a bare editor: keep it to one line
                None => keypress.key_down(e, &SingleLine(&self.editor)).handled,
            }
        });
        if handled {
            cx.stop_propagation();
        }
    }

    /// Typed / committed text: the key focus's `receive_char` (file explorer naming), else the
    /// editor's (what every `is_focused` owner forwards to).
    fn receive(&self, text: &str) {
        let text = single_line(text);
        if text.is_empty() {
            return;
        }
        match &self.key_focus {
            Some(k) => k.receive_char(&text),
            None => self.editor.receive_char(&text),
        }
    }

    fn hit_index(&self, window_pos: gpui::Point<Pixels>) -> usize {
        let st = &self.state;
        let Some(b) = st.bounds.get() else { return 0 };
        let rel = window_pos - b.origin;
        // upstream: pointer offset by the text viewport, minus padding-left
        let x = f32::from(rel.x) as f64 + st.text_viewport.get().x0
            - st.location.get().x;
        st.text_layout.borrow().as_ref().map_or(0, |l| {
            l.hit_point(Point::new(x, 0.0))
                .index
                .min(st.content_len.get())
        })
    }
}

/// Newlines → spaces (single-line input).
fn single_line(s: &str) -> String {
    if s.contains(['\n', '\r']) {
        s.split(['\n', '\r'])
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        s.to_string()
    }
}

/// The input's `KeyPressFocus` while it runs keys itself: the key focus (or editor), with newline
/// commands swallowed and multi-line pastes flattened.
struct SingleLine<'a>(&'a dyn KeyPressFocus);

impl std::fmt::Debug for SingleLine<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SingleLine({:?})", self.0)
    }
}

impl KeyPressFocus for SingleLine<'_> {
    fn get_mode(&self) -> Mode {
        self.0.get_mode()
    }

    fn check_condition(&self, condition: Condition) -> bool {
        self.0.check_condition(condition)
    }

    fn run_command(
        &self,
        command: &LapceCommand,
        count: Option<usize>,
        mods: floem::keyboard::Modifiers,
    ) -> CommandExecuted {
        match &command.kind {
            CommandKind::Edit(
                EditCommand::InsertNewLine
                | EditCommand::NewLineAbove
                | EditCommand::NewLineBelow,
            ) => CommandExecuted::Yes,
            CommandKind::Edit(
                EditCommand::ClipboardPaste
                | EditCommand::Paste
                | EditCommand::PasteBefore,
            ) => match floem::clipboard::scoped_get() {
                Some(s) if s.contains(['\n', '\r']) => {
                    self.0.receive_char(&single_line(&s));
                    CommandExecuted::Yes
                }
                _ => self.0.run_command(command, count, mods),
            },
            _ => self.0.run_command(command, count, mods),
        }
    }

    fn expect_char(&self) -> bool {
        self.0.expect_char()
    }

    fn focus_only(&self) -> bool {
        self.0.focus_only()
    }

    fn receive_char(&self, c: &str) {
        self.0.receive_char(&single_line(c))
    }
}

// ---------------------------------------------------------------------------------------------
// Frame (upstream's content / focus / placeholder effects, one tracked read)
// ---------------------------------------------------------------------------------------------

struct Frame {
    content: String,
    /// Caret offset in `content` (preedit-aware).
    offset: usize,
    preedit_range: Option<(usize, usize)>,
    cursor: Cursor,
    placeholder: String,
    focus: bool,
    hide_cursor: bool,
    config: Arc<LapceConfig>,
}

fn read_frame(
    editor: &EditorData,
    placeholder: Option<&Rc<dyn Fn() -> String>>,
    is_focused: Memo<bool>,
) -> Frame {
    let doc = editor.doc_signal().get();
    let cursor = editor.cursor().get();
    // upstream content effect, verbatim in substance
    let offset = cursor.offset();
    let (content, offset, preedit_range) = {
        let content = doc.buffer.with(|b| b.to_string());
        if let Some(preedit) = doc.preedit.preedit.get().as_ref() {
            let mut new_content = String::new();
            new_content.push_str(&content[..offset]);
            new_content.push_str(&preedit.text);
            new_content.push_str(&content[offset..]);
            let range = (offset, offset + preedit.text.len());
            let offset = preedit
                .cursor
                .as_ref()
                .map(|(_, end)| offset + *end)
                .unwrap_or(offset);
            (new_content, offset, Some(range))
        } else {
            (content, offset, None)
        }
    };
    Frame {
        content,
        offset,
        preedit_range,
        cursor,
        placeholder: placeholder.map(|p| p()).unwrap_or_default(),
        focus: is_focused.get(),
        hide_cursor: editor.editor.cursor_info.hidden.get(),
        config: editor.common.config.get(),
    }
}

impl Render for TextInput {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_subscriptions(window, cx);
        let (editor, placeholder, is_focused) = (
            self.editor.clone(),
            self.placeholder.clone(),
            self.is_focused,
        );
        let frame = self
            .tracker
            .track(move || read_frame(&editor, placeholder.as_ref(), is_focused));
        self.follow_focus(frame.focus, window, cx);
        div()
            .w_full()
            .track_focus(&self.focus)
            .cursor_text()
            .on_key_down(
                cx.listener(|this, e: &KeyDownEvent, _, cx| this.key_down(e, cx)),
            )
            .child(TextInputElement {
                view: cx.entity(),
                state: self.state.clone(),
                padding: self.padding,
                frame: Some(frame),
                on_cursor_pos: self.on_cursor_pos.clone(),
            })
    }
}

// ---------------------------------------------------------------------------------------------
// Element (upstream layout / compute_layout / paint / events)
// ---------------------------------------------------------------------------------------------

pub struct TextInputElement {
    view: Entity<TextInput>,
    state: Rc<State>,
    padding: (f64, f64),
    frame: Option<Frame>,
    on_cursor_pos: Option<Rc<dyn Fn(Point)>>,
}

impl IntoElement for TextInputElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// Upstream `set_text_layout`: text and placeholder layouts from the (inherited) text style.
fn set_text_layout(st: &State, frame: &Frame, window: &Window) {
    let ts = window.text_style();
    let font_size = f32::from(ts.font_size.to_pixels(window.rem_size()));
    let family: Vec<FamilyOwned> =
        FamilyOwned::parse_list(&ts.font_family).collect();
    let color = frame.config.color(LapceColor::EDITOR_FOREGROUND);
    let mut attrs = Attrs::new()
        .color(color)
        .font_size(font_size)
        .weight(Weight(ts.font_weight.0 as u16));
    if !family.is_empty() {
        attrs = attrs.family(&family);
    }
    if matches!(
        ts.font_style,
        gpui::FontStyle::Italic | gpui::FontStyle::Oblique
    ) {
        attrs = attrs.style(floem::text::Style::Italic);
    }
    let mut text_layout = TextLayout::new();
    text_layout.set_text(
        if frame.content.is_empty() {
            " "
        } else {
            frame.content.as_str()
        },
        AttrsList::new(attrs.clone()),
        None,
    );
    *st.text_layout.borrow_mut() = Some(text_layout);

    let mut placeholder_text_layout = TextLayout::new();
    let attrs = attrs.color(color.multiply_alpha(0.5));
    placeholder_text_layout.set_text(
        &frame.placeholder,
        AttrsList::new(attrs),
        None,
    );
    *st.placeholder_layout.borrow_mut() = Some(placeholder_text_layout);
    st.content_len.set(frame.content.len());
}

/// Upstream `clamp_text_viewport`.
fn clamp_text_viewport(st: &State, text_viewport: Rect) {
    let text_rect = st.text_rect.get();
    let actual_size = text_rect.size();
    let width = text_rect.width();
    let height = text_rect.height();
    let child_size = st
        .text_layout
        .borrow()
        .as_ref()
        .map_or(Size::ZERO, |l| l.size());

    let mut text_viewport = text_viewport;
    if width >= child_size.width {
        text_viewport.x0 = 0.0;
    } else if text_viewport.x0 > child_size.width - width {
        text_viewport.x0 = child_size.width - width;
    } else if text_viewport.x0 < 0.0 {
        text_viewport.x0 = 0.0;
    }

    if height >= child_size.height {
        text_viewport.y0 = 0.0;
    } else if text_viewport.y0 > child_size.height - height {
        text_viewport.y0 = child_size.height - height;
    } else if text_viewport.y0 < 0.0 {
        text_viewport.y0 = 0.0;
    }

    let text_viewport = text_viewport.with_size(actual_size);
    st.text_viewport.set(text_viewport);
}

/// Upstream `ensure_cursor_visible`.
fn ensure_cursor_visible(st: &State, cursor_pos: Point) {
    fn closest_on_axis(val: f64, min: f64, max: f64) -> f64 {
        assert!(min <= max);
        if val > min && val < max {
            0.0
        } else if val <= min {
            val - min
        } else {
            val - max
        }
    }

    let text_viewport = st.text_viewport.get();
    let rect = Rect::ZERO.with_origin(cursor_pos).inflate(10.0, 0.0);
    // clamp the target region size to our own size.
    // this means we will show the portion of the target region that
    // includes the origin.
    let target_size = Size::new(
        rect.width().min(text_viewport.width()),
        rect.height().min(text_viewport.height()),
    );
    let rect = rect.with_size(target_size);

    let x0 =
        closest_on_axis(rect.min_x(), text_viewport.min_x(), text_viewport.max_x());
    let x1 =
        closest_on_axis(rect.max_x(), text_viewport.min_x(), text_viewport.max_x());
    let y0 =
        closest_on_axis(rect.min_y(), text_viewport.min_y(), text_viewport.max_y());
    let y1 =
        closest_on_axis(rect.max_y(), text_viewport.min_y(), text_viewport.max_y());

    let delta_x = if x0.abs() > x1.abs() { x0 } else { x1 };
    let delta_y = if y0.abs() > y1.abs() { y0 } else { y1 };
    let new_origin = text_viewport.origin() + Vec2::new(delta_x, delta_y);
    clamp_text_viewport(st, text_viewport.with_origin(new_origin));
}

impl Element for TextInputElement {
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
        let frame = self.frame.as_ref().expect("frame");
        set_text_layout(&self.state, frame, window);
        let scale = f32::from(window.rem_size()) / 16.0;
        let text_h = self
            .state
            .text_layout
            .borrow()
            .as_ref()
            .map_or(0.0, |l| l.size().height) as f32;
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(text_h + 2.0 * self.padding.1 as f32 * scale).into();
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
        let st = &self.state;
        st.bounds.set(Some(bounds));
        let scale = f32::from(window.rem_size()) as f64 / 16.0;
        let (pad_x, pad_y) = (self.padding.0 * scale, self.padding.1 * scale);
        let size = Size::new(
            f32::from(bounds.size.width) as f64,
            f32::from(bounds.size.height) as f64,
        );
        // upstream compute_layout: text_rect = size minus horizontal padding
        let mut text_rect = size.to_rect();
        text_rect.x0 += pad_x;
        text_rect.x1 -= pad_x;
        st.text_rect.set(text_rect);
        st.location.set(Point::new(pad_x, pad_y));
        clamp_text_viewport(st, st.text_viewport.get());

        // upstream layout: keep the caret visible when it moved
        let doc_offset = self.frame.as_ref().map_or(0, |f| f.cursor.offset());
        let cursor_point = st
            .text_layout
            .borrow()
            .as_ref()
            .map_or(Point::ZERO, |l| l.hit_position(doc_offset).point);
        if st.cursor_pos.get() != Some(cursor_point) {
            st.cursor_pos.set(Some(cursor_point));
            ensure_cursor_visible(st, cursor_point);
            if let Some(f) = &self.on_cursor_pos {
                f(cursor_point);
            }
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
        let frame = self.frame.take().expect("frame");
        let st = self.state.clone();
        let focus = self.view.read(cx).focus.clone();
        let gpui_focused = focus.is_focused(window);

        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        // ---- upstream paint ----
        {
            let mut pcx = PaintCx::new(window, cx, bounds.origin);
            let text_rect = st.text_rect.get();
            let text_viewport = st.text_viewport.get();
            let location = st.location.get();
            pcx.save();
            pcx.clip(&text_rect.inflate(1.0, 0.0));
            let point = location - text_viewport.origin().to_vec2();
            let layout_origin = location;

            let text_layout = st.text_layout.borrow();
            let text_layout = text_layout.as_ref().unwrap();
            let height = text_layout.size().height;
            let config = &frame.config;

            if let CursorMode::Insert(selection) = &frame.cursor.mode {
                for region in selection.regions() {
                    if !region.is_caret() {
                        let min = text_layout.hit_position(region.min()).point.x;
                        let max = text_layout.hit_position(region.max()).point.x;
                        pcx.fill(
                            &Rect::ZERO
                                .with_size(Size::new(max - min, height))
                                .with_origin(Point::new(min + point.x, point.y)),
                            config.color(LapceColor::EDITOR_SELECTION),
                            0.0,
                        );
                    }
                }
            }

            let placeholder_shown =
                frame.content.is_empty() && !frame.placeholder.is_empty();
            if !frame.content.is_empty() {
                pcx.draw_text(text_layout, point);
            } else if placeholder_shown {
                pcx.draw_text(
                    st.placeholder_layout.borrow().as_ref().unwrap(),
                    point,
                );
            }
            st.placeholder_shown.set(placeholder_shown);

            if let Some((start, end)) = frame.preedit_range {
                let start_position = text_layout.hit_position(start);
                let start_point = start_position.point + layout_origin.to_vec2()
                    - text_viewport.origin().to_vec2();
                let end_position = text_layout.hit_position(end);
                let end_point = end_position.point + layout_origin.to_vec2()
                    - text_viewport.origin().to_vec2();

                let line = Line::new(
                    Point::new(
                        start_point.x,
                        start_point.y + start_position.glyph_descent,
                    ),
                    Point::new(
                        end_point.x,
                        end_point.y + end_position.glyph_descent,
                    ),
                );
                pcx.stroke(
                    &line,
                    config.color(LapceColor::EDITOR_FOREGROUND),
                    &Stroke::new(1.0),
                );
            }

            if !frame.hide_cursor && (frame.focus || gpui_focused) {
                pcx.clip(&text_rect.inflate(2.0, 2.0));

                let hit_position = text_layout.hit_position(frame.offset);
                let cursor_point = hit_position.point + layout_origin.to_vec2()
                    - text_viewport.origin().to_vec2();

                let line = Line::new(
                    Point::new(
                        cursor_point.x,
                        cursor_point.y - hit_position.glyph_ascent,
                    ),
                    Point::new(
                        cursor_point.x,
                        cursor_point.y + hit_position.glyph_descent,
                    ),
                );

                pcx.stroke(
                    &line,
                    config.color(LapceColor::EDITOR_CARET),
                    &Stroke::new(2.0),
                );
            }

            pcx.restore();
        }

        // ---- upstream event_before_children ----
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
                    if this.keyboard_navigable {
                        this.focus_keyboard(window, cx);
                    }
                    for f in this.on_pointer_down.clone() {
                        f();
                    }
                    let offset = this.hit_index(e.position);
                    let cursor = this.cursor();
                    cursor.update(|cursor| {
                        cursor.set_insert(Selection::caret(offset));
                    });
                    if e.button == MouseButton::Left && e.click_count == 2 {
                        let (start, end) = this
                            .doc()
                            .buffer
                            .with_untracked(|buffer| buffer.select_word(offset));
                        cursor.update(|cursor| {
                            cursor.set_insert(Selection::region(start, end));
                        });
                    } else if e.button == MouseButton::Left && e.click_count == 3 {
                        let len = this.state.content_len.get();
                        cursor.update(|cursor| {
                            cursor.set_insert(Selection::region(0, len));
                        });
                    }
                    this.state.dragging.set(true);
                });
                // upstream: EventPropagation::Continue
            }
        });
        window.on_mouse_event({
            let v = v.clone();
            move |e: &MouseMoveEvent, phase, _, cx| {
                if !phase.bubble() {
                    return;
                }
                v.update(cx, |this, _| {
                    if this.state.dragging.get() && e.dragging() {
                        let offset = this.hit_index(e.position);
                        this.cursor().update(|cursor| {
                            cursor.set_offset(offset, true, false);
                        });
                    }
                });
            }
        });
        window.on_mouse_event({
            let v = v.clone();
            move |_: &MouseUpEvent, phase, _, cx| {
                if phase.bubble() {
                    v.read(cx).state.dragging.set(false);
                }
            }
        });
        window.on_mouse_event({
            let v = v.clone();
            move |e: &ScrollEvent, phase, window, cx| {
                if !phase.bubble() || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let d = e.delta.pixel_delta(px(16.0));
                // Floem wheel delta points the other way; vertical wheel scrolls horizontally
                let (dx, dy) = (-f32::from(d.x) as f64, -f32::from(d.y) as f64);
                let delta = if dx == 0.0 && dy != 0.0 {
                    Vec2::new(dy, dx)
                } else {
                    Vec2::new(dx, dy)
                };
                let st = v.read(cx).state.clone();
                clamp_text_viewport(&st, st.text_viewport.get() + delta);
                window.refresh();
                // upstream: EventPropagation::Continue
            }
        });
        let _ = st;
    }
}

// ---------------------------------------------------------------------------------------------
// IME / text input (upstream `ImePreedit` / `ImeCommit`, D12)
// ---------------------------------------------------------------------------------------------

/// The text the platform sees: the doc with the preedit spliced in at its offset.
struct ImeText {
    full: String,
    /// (byte offset in the doc, preedit length in bytes, caret end within the preedit)
    preedit: Option<(usize, usize, Option<usize>)>,
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// UTF-16 offset → byte offset in `s` (clamped to a char boundary).
fn byte_of_utf16(s: &str, u: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= u {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

fn utf16_of_byte(s: &str, b: usize) -> usize {
    let mut b = b.min(s.len());
    while !s.is_char_boundary(b) {
        b -= 1;
    }
    utf16_len(&s[..b])
}

impl ImeText {
    fn of(editor: &EditorData) -> Self {
        let doc = editor.doc();
        let text = doc.buffer.with_untracked(|b| b.to_string());
        let preedit = doc.preedit.preedit.with_untracked(|p| {
            p.as_ref()
                .map(|p| (p.offset, p.text.clone(), p.cursor.map(|c| c.1)))
        });
        match preedit {
            Some((o, t, c)) => {
                let o = o.min(text.len());
                let mut full = String::with_capacity(text.len() + t.len());
                full.push_str(&text[..o]);
                full.push_str(&t);
                full.push_str(&text[o..]);
                Self {
                    full,
                    preedit: Some((o, t.len(), c)),
                }
            }
            None => Self {
                full: text,
                preedit: None,
            },
        }
    }

    /// Virtual (full-text) byte → doc byte (inside the preedit clamps to its start).
    fn doc_byte(&self, b: usize) -> usize {
        match self.preedit {
            Some((o, len, _)) if b >= o + len => b - len,
            Some((o, _, _)) if b >= o => o,
            _ => b,
        }
    }

    /// Doc byte → virtual byte.
    fn virtual_byte(&self, b: usize) -> usize {
        match self.preedit {
            Some((o, len, _)) if b > o => b + len,
            _ => b,
        }
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let t = ImeText::of(&self.editor);
        let (a, b) = (
            byte_of_utf16(&t.full, range.start),
            byte_of_utf16(&t.full, range.end),
        );
        *adjusted = Some(utf16_of_byte(&t.full, a)..utf16_of_byte(&t.full, b));
        Some(t.full[a..b.max(a)].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let t = ImeText::of(&self.editor);
        let range = match t.preedit {
            Some((o, len, c)) => {
                let caret = utf16_of_byte(&t.full, o + c.unwrap_or(len).min(len));
                caret..caret
            }
            None => {
                let (start, end) = self.cursor().with_untracked(|c| match &c.mode {
                    CursorMode::Insert(sel) => sel
                        .regions()
                        .last()
                        .map_or((c.offset(), c.offset()), |r| (r.min(), r.max())),
                    _ => (c.offset(), c.offset()),
                });
                utf16_of_byte(&t.full, start)..utf16_of_byte(&t.full, end)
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
        let t = ImeText::of(&self.editor);
        t.preedit.map(|(o, len, _)| {
            utf16_of_byte(&t.full, o)..utf16_of_byte(&t.full, o + len)
        })
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // upstream ImeCommit with the current preedit text
        let text = self
            .doc()
            .preedit
            .preedit
            .with_untracked(|p| p.as_ref().map(|p| p.text.clone()));
        if let Some(text) = text {
            self.editor.editor.clear_preedit();
            crate::clipboard::with_clipboard(cx, |_| self.receive(&text));
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_preedit = self.doc().preedit.preedit.with_untracked(|p| p.is_some());
        if let Some(r) = range.filter(|_| !had_preedit) {
            // IME replacing committed text (accent picker, Korean): select it first
            let t = ImeText::of(&self.editor);
            let a = t.doc_byte(byte_of_utf16(&t.full, r.start));
            let b = t.doc_byte(byte_of_utf16(&t.full, r.end));
            if a != b {
                self.cursor()
                    .update(|c| c.set_insert(Selection::region(a, b)));
            }
        }
        // upstream ImeCommit: clear_preedit + receive_char
        self.editor.editor.clear_preedit();
        crate::clipboard::with_clipboard(cx, |_| self.receive(text));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        // upstream ImePreedit { text, cursor } (cursor in bytes of the preedit text)
        if new_text.is_empty() {
            self.editor.editor.clear_preedit();
            return;
        }
        let cursor = new_selected.map(|r| {
            (
                byte_of_utf16(new_text, r.start),
                byte_of_utf16(new_text, r.end),
            )
        });
        let offset = self.cursor().with_untracked(|c| c.offset());
        self.editor
            .editor
            .set_preedit(new_text.to_string(), cursor, offset);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // upstream `set_ime_cursor_area` at the caret line
        let t = ImeText::of(&self.editor);
        let byte = byte_of_utf16(&t.full, range.start);
        let st = &self.state;
        let layout = st.text_layout.borrow();
        let hit = layout.as_ref()?.hit_position(byte);
        let origin = st.location.get() - st.text_viewport.get().origin().to_vec2()
            + hit.point.to_vec2();
        let top = origin.y - hit.glyph_ascent;
        Some(Bounds::new(
            element_bounds.origin + point(px(origin.x as f32), px(top as f32)),
            size(px(1.0), px((hit.glyph_ascent + hit.glyph_descent) as f32)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let t = ImeText::of(&self.editor);
        let doc_byte = t.doc_byte(self.hit_index(p));
        Some(utf16_of_byte(&t.full, t.virtual_byte(doc_byte)))
    }

    /// D12: text arrives here (not from key-down) whenever the input takes text.
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        let focus = self.keys_focus();
        focus.get_mode() == Mode::Insert || focus.expect_char()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_line_flattens_newlines() {
        assert_eq!(single_line("a\nb\r\nc\n"), "a b c");
        assert_eq!(single_line("plain"), "plain");
    }

    #[test]
    fn utf16_round_trip() {
        let s = "aé日😀b";
        for (b, _) in s.char_indices() {
            assert_eq!(byte_of_utf16(s, utf16_of_byte(s, b)), b);
        }
        assert_eq!(utf16_len(s), 1 + 1 + 1 + 2 + 1);
    }
}
