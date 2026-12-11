//! The global search panel (Phase 8.2): GPUI counterpart of Lapce's `global_search_panel` /
//! `search_result` (lapce-app/src/panel/global_search_view.rs), over the verbatim
//! `GlobalSearchData` (the proxy search runs as the input changes).
//!
//! - A bordered box (10px around): the `TextInput` on `editor`, focused while
//!   `Focus::Panel(Search)` (a press on the box gives it that focus), then the Case Sensitive /
//!   Whole Word / Use Regex toggles shared with the find widget.
//! - Results: per file, a header (chevron, file icon, name, dim folder relative to the
//!   workspace; a click folds the file) and, while expanded, one row per match:
//!   "line: content" with the match highlighted (whitespace trimmed with
//!   `ui.trim-search-results-whitespace`, the highlight shifted like upstream); a click jumps
//!   there (`JumpToLocation`, line - 1). Upstream's nested virtual stacks become one virtual
//!   list of `ui_line_height` rows (headers and matches), the same layout.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, ViewTracker};
use gpui::{
    AnyElement, Context, Entity, IntoElement, MouseButton, Render, Window, div,
    prelude::*, uniform_list,
};
use lapce_rpc::proxy::SearchMatch;
use lapce_xi_rope::find::CaseMatching;

use crate::{
    command::InternalCommand,
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    editor::location::{EditorLocation, EditorPosition},
    panel::kind::PanelKind,
    ui::{
        components::{
            button::clickable_icon, focus_text::focus_text, icon::lapce_icon,
        },
        text_input::{TextInput, TextInputBuilder},
        theme::{Theme, sz},
    },
    window_tab::{Focus, WindowTabData},
};

/// One row of the flattened result list.
#[derive(Clone)]
enum Row {
    File {
        path: PathBuf,
        expanded: RwSignal<bool>,
    },
    Match {
        path: PathBuf,
        m: SearchMatch,
    },
}

pub struct GlobalSearchView {
    tab: Rc<WindowTabData>,
    input: Entity<TextInput>,
    tracker: ViewTracker,
}

struct Frame {
    config: Arc<LapceConfig>,
    rows: Vec<Row>,
    line_height: f64,
    case_exact: bool,
    whole_word: bool,
    is_regex: bool,
}

impl GlobalSearchView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        let focus = tab.common.focus;
        let editor = tab.global_search.editor.clone();
        let input = cx.new(move |cx| {
            TextInputBuilder::new()
                .is_focused(move || focus.get() == Focus::Panel(PanelKind::Search))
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

    fn read_frame(&self) -> Frame {
        let gs = &self.tab.global_search;
        let find = &gs.common.find;
        let mut rows = Vec::new();
        for (path, data) in gs.search_result.get() {
            let expanded = data.expanded.get();
            rows.push(Row::File {
                path: path.clone(),
                expanded: data.expanded,
            });
            if expanded {
                for m in data.matches.get() {
                    rows.push(Row::Match {
                        path: path.clone(),
                        m,
                    });
                }
            }
        }
        Frame {
            config: gs.common.config.get(),
            rows,
            line_height: gs.common.ui_line_height.get(),
            case_exact: find.case_matching.get() == CaseMatching::Exact,
            whole_word: find.whole_words.get(),
            is_regex: find.is_regex.get(),
        }
    }
}

/// Upstream's match row text and the highlighted byte range in it.
pub fn match_text(m: &SearchMatch, trim: bool) -> (String, Vec<usize>) {
    let content = if trim {
        m.line_content.trim()
    } else {
        &m.line_content
    };
    let text = format!("{}: {content}", m.line);
    let mut offset = if trim {
        m.line_content.trim_start().len() as i32 - m.line_content.len() as i32
    } else {
        0
    };
    offset += m.line.to_string().len() as i32 + 2;
    let indices = ((m.start as i32 + offset) as usize
        ..(m.end as i32 + offset) as usize)
        .collect();
    (text, indices)
}

impl Render for GlobalSearchView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let this = &*self;
            self.tracker.track(|| this.read_frame())
        };
        let t = Theme(frame.config.clone());
        let find = &self.tab.common.find;
        let (case_matching, whole_word, is_regex) =
            (find.case_matching, find.whole_words, find.is_regex);
        let focus = self.tab.common.focus;

        // ---- the search box ----
        let search_box = div().w_full().p(sz(10.)).child(
            div()
                .id("global-search-box")
                .debug_selector(|| "global-search-box".into())
                .flex()
                .w_full()
                .pr(sz(6.))
                .items_center()
                .border_1()
                .rounded(sz(6.))
                .border_color(t.c(LapceColor::LAPCE_BORDER))
                .on_any_mouse_down(move |_, _, _| {
                    focus.set(Focus::Panel(PanelKind::Search));
                })
                .child(div().flex_1().min_w_0().child(self.input.clone()))
                .child(div().py(sz(4.)).child(clickable_icon(
                    "global-search-case",
                    &t,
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
                )))
                .child(div().pl(sz(6.)).child(clickable_icon(
                    "global-search-whole-word",
                    &t,
                    LapceIcons::SEARCH_WHOLE_WORD,
                    move |_, _| whole_word.update(|w| *w = !*w),
                    frame.whole_word,
                    false,
                    "Whole Word",
                )))
                .child(div().pl(sz(6.)).child(clickable_icon(
                    "global-search-regex",
                    &t,
                    LapceIcons::SEARCH_REGEX,
                    move |_, _| is_regex.update(|r| *r = !*r),
                    frame.is_regex,
                    false,
                    "Use Regex",
                ))),
        );

        // ---- results ----
        let rows = frame.rows.clone();
        let count = rows.len();
        let line_height = frame.line_height as f32;
        let config = frame.config.clone();
        let theme = t.clone();
        let workspace = self.tab.workspace.clone();
        let internal_command = self.tab.common.internal_command;
        let results =
            uniform_list("global-search-results", count, move |range, _, _| {
                let t = &theme;
                let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
                range
                    .map(|i| match &rows[i] {
                        Row::File { path, expanded } => {
                            let expanded_signal = *expanded;
                            let rel = workspace
                                .path
                                .as_ref()
                                .and_then(|w| path.strip_prefix(w).ok())
                                .unwrap_or(path)
                                .to_path_buf();
                            let file_name = rel
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_string();
                            let folder = rel
                                .parent()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_string();
                            let (svg, color) = config.file_svg(&rel);
                            div()
                                .id(("global-search-file", i))
                                .debug_selector(move || {
                                    format!("global-search-row-{i}")
                                })
                                .flex()
                                .w_full()
                                .h(sz(line_height))
                                .items_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    expanded_signal.update(|e| *e = !*e);
                                })
                                .child(
                                    div().flex_none().ml(sz(10.)).mr(sz(6.)).child(
                                        lapce_icon(
                                            &config.ui_svg(
                                                if expanded_signal.get_untracked() {
                                                    LapceIcons::ITEM_OPENED
                                                } else {
                                                    LapceIcons::ITEM_CLOSED
                                                },
                                            ),
                                            Some(t.c(LapceColor::LAPCE_ICON_ACTIVE)),
                                            t.icon_size(),
                                        ),
                                    ),
                                )
                                .child(div().flex_none().mr(sz(6.)).child(
                                    lapce_icon(
                                        &svg,
                                        color.map(crate::ui::to_hsla),
                                        t.icon_size(),
                                    ),
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .min_w_0()
                                        .items_center()
                                        .child(
                                            div()
                                                .mr(sz(6.))
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(file_name),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_color(
                                                    t.c(LapceColor::EDITOR_DIM),
                                                )
                                                .child(folder),
                                        ),
                                )
                                .into_any_element()
                        }
                        Row::Match { path, m } => {
                            let (text, indices) = match_text(
                                m,
                                config.ui.trim_search_results_whitespace,
                            );
                            let (path, line) = (path.clone(), m.line);
                            div()
                                .id(("global-search-match", i))
                                .debug_selector(move || {
                                    format!("global-search-row-{i}")
                                })
                                .flex()
                                .w_full()
                                .h(sz(line_height))
                                .items_center()
                                .pl(sz(10. + config.ui.icon_size() as f32 + 6.))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    internal_command.send(
                                        InternalCommand::JumpToLocation {
                                            location: EditorLocation {
                                                path: path.clone(),
                                                position: Some(
                                                    EditorPosition::Line(
                                                        line.saturating_sub(1),
                                                    ),
                                                ),
                                                scroll_offset: None,
                                                ignore_unconfirmed: false,
                                                same_editor_tab: false,
                                            },
                                        },
                                    );
                                })
                                .child(focus_text(
                                    text,
                                    &indices,
                                    t.c(LapceColor::EDITOR_FOCUS),
                                ))
                                .into_any_element()
                        }
                    })
                    .collect::<Vec<AnyElement>>()
            })
            .size_full();

        div()
            .id("global-search")
            .debug_selector(|| "global-search".into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .text_color(t.c(LapceColor::PANEL_FOREGROUND))
            .child(search_box)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .line_height(gpui::relative(1.8))
                    .child(results),
            )
    }
}
