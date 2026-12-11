//! The find / replace widget over an editor (Phase 7.4): GPUI counterpart of Lapce's `find_view`,
//! `search_editor_view` and `replace_editor_view` (lapce-app/src/editor/view.rs).
//!
//! - One per hosted editor, like upstream (each split has its own), all over the main split's
//!   shared `find_editor` / `replace_editor` (`TextInput`s built with `build_editor`).
//! - The inputs are `is_focused` inputs (upstream predicates verbatim): while focused they hold
//!   GPUI focus so typed text reaches the find/replace editor; keys bubble to the window root,
//!   where Lapce's editor routes them to the find editors by `find_focus` / `replace_focus`.
//! - The match counter, button actions and the box's pointer-down are upstream's, in
//!   `editor::view::find_view` (they call `EditorData`'s private find methods).
//! - The box `occlude`s so clicks don't reach the editor under it (upstream `on_event_stop`).

use std::sync::Arc;

use lapce_xi_rope::find::CaseMatching;

use floem::reactive::{
    Memo, RwSignal, Scope, SignalGet, SignalUpdate, ViewTracker, with_scope,
};
use gpui::{Context, Entity, IntoElement, Render, Window, div, prelude::*};

use crate::{
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    editor::{DocSignal, EditorData, view::find_view},
    ui::{
        components::button::clickable_icon,
        editor_view::editor_is_active,
        text_input::{TextInput, TextInputBuilder},
        theme::{Theme, sz},
    },
    window_tab::WindowTabData,
};

pub struct FindView {
    editor: RwSignal<EditorData>,
    scope: Scope,
    find_input: Entity<TextInput>,
    replace_input: Entity<TextInput>,
    find_pos: Memo<(usize, usize)>,
    replace_doc: DocSignal,
    case_matching: RwSignal<CaseMatching>,
    whole_word: RwSignal<bool>,
    is_regex: RwSignal<bool>,
    visual: RwSignal<bool>,
    replace_active: RwSignal<bool>,
    config: floem::reactive::ReadSignal<Arc<LapceConfig>>,
    tracker: ViewTracker,
}

struct Frame {
    config: Arc<LapceConfig>,
    visual: bool,
    replace_active: bool,
    find_pos: (usize, usize),
    case_exact: bool,
    whole_word: bool,
    is_regex: bool,
}

impl FindView {
    /// The find view of `data` (a main-split editor).
    pub fn new(
        data: &EditorData,
        tab: &WindowTabData,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_active(data, tab, editor_is_active(data, tab), cx)
    }

    /// [`Self::new`] with the caller's `is_active` (diff editor sides).
    pub fn with_active(
        data: &EditorData,
        tab: &WindowTabData,
        is_active: impl Fn(bool) -> bool + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = data.scope.create_child();
        let (editor, find_pos) = with_scope(scope, || {
            let editor = scope.create_rw_signal(data.clone());
            (editor, find_view::find_pos(editor, data.common.find.visual))
        });
        let find_focus = data.find_focus;
        let main_split = &tab.main_split;
        let find = &main_split.common.find;
        let (visual, replace_active, replace_focus) =
            (find.visual, find.replace_active, find.replace_focus);

        // `search_editor_view`'s input
        let find_editor = main_split.find_editor.clone();
        let find_input = cx.new(|cx| {
            TextInputBuilder::new()
                .is_focused(move || {
                    is_active(true)
                        && visual.get()
                        && find_focus.get()
                        && !replace_focus.get()
                })
                .build_editor(find_editor, cx)
                .on_pointer_down(move || {
                    find_focus.set(true);
                    replace_focus.set(false);
                })
        });
        // `replace_editor_view`'s input
        let replace_editor = main_split.replace_editor.clone();
        let replace_doc = replace_editor.doc_signal();
        let replace_input = cx.new(|cx| {
            TextInputBuilder::new()
                .is_focused(move || {
                    is_active(true)
                        && visual.get()
                        && find_focus.get()
                        && replace_active.get()
                        && replace_focus.get()
                })
                .build_editor(replace_editor, cx)
                .on_pointer_down(move || {
                    find_focus.set(true);
                    replace_focus.set(true);
                })
        });

        Self {
            editor,
            scope,
            find_input,
            replace_input,
            find_pos,
            replace_doc,
            case_matching: find.case_matching,
            whole_word: find.whole_words,
            is_regex: find.is_regex,
            visual,
            replace_active,
            config: data.common.config,
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn find_input(&self) -> &Entity<TextInput> {
        &self.find_input
    }

    pub fn replace_input(&self) -> &Entity<TextInput> {
        &self.replace_input
    }

    fn read_frame(&self) -> Frame {
        Frame {
            config: self.config.get(),
            visual: self.visual.get(),
            replace_active: self.replace_active.get(),
            find_pos: self.find_pos.get(),
            case_exact: self.case_matching.get() == CaseMatching::Exact,
            whole_word: self.whole_word.get(),
            is_regex: self.is_regex.get(),
        }
    }
}

impl Drop for FindView {
    fn drop(&mut self) {
        self.scope.dispose();
    }
}

/// Upstream's search / replace box: 200 wide, 1px `LAPCE_BORDER`, radius 6, editor background.
fn input_box(theme: &Theme) -> gpui::Div {
    div()
        .w(sz(200.))
        .flex_none()
        .flex()
        .items_center()
        .border_1()
        .rounded(sz(6.))
        .border_color(theme.c(LapceColor::LAPCE_BORDER))
        .bg(theme.c(LapceColor::EDITOR_BACKGROUND))
}

impl Render for FindView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let this = &*self;
            self.tracker.track(|| this.read_frame())
        };
        if !frame.visual {
            return div().into_any_element();
        }
        let theme = Theme(frame.config.clone());
        let t = &theme;
        let editor = self.editor;
        let replace_doc = self.replace_doc;
        let (case_matching, whole_word, is_regex, replace_active) = (
            self.case_matching,
            self.whole_word,
            self.is_regex,
            self.replace_active,
        );
        let icon_size = frame.config.ui.icon_size() as f32;

        let (current, all) = frame.find_pos;
        let pos_label = if all == 0 {
            "No Results".to_string()
        } else {
            format!("{current} of {all}")
        };

        let search_box = input_box(t)
            .child(div().flex_1().min_w_0().child(self.find_input.clone()))
            .child(
                div()
                    .py(sz(4.))
                    .debug_selector(|| "find-case".into())
                    .child(clickable_icon(
                        "find-case",
                        t,
                        LapceIcons::SEARCH_CASE_SENSITIVE,
                        move |_, _| {
                            let new = match case_matching.get_untracked() {
                                CaseMatching::Exact => CaseMatching::CaseInsensitive,
                                CaseMatching::CaseInsensitive => CaseMatching::Exact,
                            };
                            case_matching.set(new);
                        },
                        frame.case_exact,
                        false,
                        "Case Sensitive",
                    )),
            )
            .child(
                div()
                    .pl(sz(6.))
                    .debug_selector(|| "find-whole-word".into())
                    .child(clickable_icon(
                        "find-whole-word",
                        t,
                        LapceIcons::SEARCH_WHOLE_WORD,
                        move |_, _| whole_word.update(|w| *w = !*w),
                        frame.whole_word,
                        false,
                        "Whole Word",
                    )),
            )
            .child(
                div()
                    .px(sz(6.))
                    .debug_selector(|| "find-regex".into())
                    .child(clickable_icon(
                        "find-regex",
                        t,
                        LapceIcons::SEARCH_REGEX,
                        move |_, _| is_regex.update(|r| *r = !*r),
                        frame.is_regex,
                        false,
                        "Use Regex",
                    )),
            );

        let find_row = div()
            .flex()
            .items_center()
            .child(
                div()
                    .px(sz(6.))
                    .debug_selector(|| "find-toggle-replace".into())
                    .child(clickable_icon(
                        "find-toggle-replace",
                        t,
                        if frame.replace_active {
                            LapceIcons::ITEM_OPENED
                        } else {
                            LapceIcons::ITEM_CLOSED
                        },
                        move |_, _| replace_active.update(|a| *a = !*a),
                        false,
                        false,
                        "Toggle Replace",
                    )),
            )
            .child(search_box)
            .child(
                div()
                    .ml(sz(6.))
                    .min_w(sz(70.))
                    .debug_selector(|| "find-pos".into())
                    .child(pos_label),
            )
            .child(
                div()
                    .pl(sz(6.))
                    .debug_selector(|| "find-previous".into())
                    .child(clickable_icon(
                        "find-previous",
                        t,
                        LapceIcons::SEARCH_BACKWARD,
                        move |_, _| find_view::previous(editor),
                        false,
                        false,
                        "Previous Match",
                    )),
            )
            .child(
                div()
                    .pl(sz(6.))
                    .debug_selector(|| "find-next".into())
                    .child(clickable_icon(
                        "find-next",
                        t,
                        LapceIcons::SEARCH_FORWARD,
                        move |_, _| find_view::next(editor),
                        false,
                        false,
                        "Next Match",
                    )),
            )
            .child(
                div()
                    .px(sz(6.))
                    .debug_selector(|| "find-close".into())
                    .child(clickable_icon(
                        "find-close",
                        t,
                        LapceIcons::CLOSE,
                        move |_, _| find_view::close(editor),
                        false,
                        false,
                        "Close",
                    )),
            );

        let replace_row = div()
            .flex()
            .items_center()
            .mt(sz(4.))
            .child(div().flex_none().w(sz(icon_size + 10. + 6. * 2.)))
            .child(
                input_box(t)
                    .child(
                        div().flex_1().min_w_0().child(self.replace_input.clone()),
                    )
                    // upstream's spacer keeps the box as tall as the search box
                    .child(div().w(sz(0.)).h(sz(icon_size + 10.)).py(sz(4.))),
            )
            .child(
                div()
                    .pl(sz(6.))
                    .debug_selector(|| "find-replace-next".into())
                    .child(clickable_icon(
                        "find-replace-next",
                        t,
                        LapceIcons::SEARCH_REPLACE,
                        move |_, _| find_view::replace_next(editor, replace_doc),
                        false,
                        false,
                        "Replace Next",
                    )),
            )
            .child(
                div()
                    .pl(sz(6.))
                    .debug_selector(|| "find-replace-all".into())
                    .child(clickable_icon(
                        "find-replace-all",
                        t,
                        LapceIcons::SEARCH_REPLACE_ALL,
                        move |_, _| find_view::replace_all(editor, replace_doc),
                        false,
                        false,
                        "Replace All",
                    )),
            );

        let panel = div()
            .id("find-view")
            .occlude()
            .mr(sz(50.))
            .flex()
            .flex_col()
            .py(sz(4.))
            .rounded(sz(6.))
            .border_1()
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .bg(t.c(LapceColor::PANEL_BACKGROUND))
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .cursor_default()
            .on_any_mouse_down(move |_, _, cx| {
                cx.stop_propagation();
                find_view::pointer_down(editor);
            })
            .child(find_row)
            .when(frame.replace_active, |d| d.child(replace_row));

        // upstream: absolute, full width, content at the end, 1px up over the tab border
        div()
            .absolute()
            .top(sz(-1.))
            .left_0()
            .w_full()
            .flex()
            .justify_end()
            .child(panel)
            .into_any_element()
    }
}
