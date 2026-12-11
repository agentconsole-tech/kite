//! The status bar (Phase 6.7): GPUI counterpart of Lapce's `status` (lapce-app/src/status.rs).
//!
//! Same three groups, same data:
//! - Left: modal mode (only when `core.modal`), source-control branch (`*` when there are file
//!   diffs; click opens the SCM references palette), error/warning counts over all files' LSP
//!   diagnostics (click shows the Problems panel), and LSP work progress.
//! - Middle: left / bottom / right panel container toggles.
//! - Right, only for file or scratch docs: `Ln, Col, Char` with selection info (click: line
//!   palette), line ending (click: line-ending palette), language (click: language palette).
//!
//! Everything is read in one `ViewTracker` pass, so each signal upstream's closures read
//! re-renders the bar. `status_height` is written like upstream's `on_resize`.

use std::{rc::Rc, sync::Arc};

use floem::reactive::{SignalGet, SignalUpdate, SignalWith, ViewTracker};
use gpui::{
    AnyElement, Context, IntoElement, MouseButton, Render, SharedString, Window,
    div, prelude::*,
};
use lapce_core::mode::{Mode, VisualMode};
use lsp_types::DiagnosticSeverity;

use crate::{
    command::LapceWorkbenchCommand,
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    doc::DocContent,
    palette::kind::PaletteKind,
    panel::{kind::PanelKind, position::PanelContainerPosition},
    ui::{
        components::{button::clickable_icon, icon::ui_icon},
        theme::{Theme, sz},
    },
    window_tab::WindowTabData,
};

pub struct StatusView {
    tab: Rc<WindowTabData>,
    tracker: ViewTracker,
    /// Upstream's `pointer_down` for the branch item (click = down then up on it).
    branch_pointer_down: Rc<std::cell::Cell<bool>>,
    /// The texts shown last frame (mode, branch, diagnostics, progress, cursor, line ending,
    /// language), for tests.
    shown: Shown,
}

/// What the bar showed in its last frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub mode: Option<String>,
    pub branch: Option<String>,
    pub errors: usize,
    pub warnings: usize,
    pub progresses: Vec<String>,
    pub cursor: Option<String>,
    pub line_ending: Option<String>,
    pub language: Option<String>,
}

struct Frame {
    config: Arc<LapceConfig>,
    mode: Mode,
    branch: String,
    diagnostic_count: (usize, usize),
    progresses: Vec<String>,
    left_shown: bool,
    bottom_shown: bool,
    right_shown: bool,
    /// Right group: `Some` when the active editor shows a file or scratch doc.
    editor: Option<EditorInfo>,
}

struct EditorInfo {
    cursor: String,
    line_ending: &'static str,
    language: &'static str,
}

impl StatusView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        Self {
            tab,
            tracker: ViewTracker::new(cx),
            branch_pointer_down: Rc::default(),
            shown: Shown::default(),
        }
    }

    pub fn shown(&self) -> &Shown {
        &self.shown
    }
}

fn read_frame(tab: &WindowTabData) -> Frame {
    let config = tab.common.config.get();

    // `diagnostic_count`
    let mut errors = 0;
    let mut warnings = 0;
    for (_, diagnostics) in tab.main_split.diagnostics.get().iter() {
        for diagnostic in diagnostics.diagnostics.get().iter() {
            if let Some(severity) = diagnostic.severity {
                match severity {
                    DiagnosticSeverity::ERROR => errors += 1,
                    DiagnosticSeverity::WARNING => warnings += 1,
                    _ => (),
                }
            }
        }
    }

    // `branch`
    let source_control = &tab.source_control;
    let branch = format!(
        "{}{}",
        source_control.branch.get(),
        if source_control.file_diffs.with(|diffs| diffs.is_empty()) {
            ""
        } else {
            "*"
        }
    );

    // `progress_view`
    let progresses = tab
        .progresses
        .get()
        .into_iter()
        .map(|(_, p)| match p.message {
            Some(message) if !message.is_empty() => {
                format!("{}: {}", p.title, message)
            }
            _ => p.title,
        })
        .collect();

    let panel = &tab.panel;
    let left_shown = panel.is_container_shown(&PanelContainerPosition::Left, true);
    let bottom_shown =
        panel.is_container_shown(&PanelContainerPosition::Bottom, true);
    let right_shown = panel.is_container_shown(&PanelContainerPosition::Right, true);

    // `status_text`: shown only for file / scratch docs
    let editor = tab.main_split.active_editor.get().and_then(|editor| {
        let doc = editor.doc_signal().get();
        let shown = doc.content.with(|c| {
            matches!(c, DocContent::File { .. } | DocContent::Scratch { .. })
        });
        if !shown {
            return None;
        }
        // cursor info
        let mut status = String::new();
        let cursor = editor.cursor().get();
        if let Some((line, column, character)) =
            doc.buffer.with(|buffer| cursor.get_line_col_char(buffer))
        {
            status =
                format!("Ln {}, Col {}, Char {}", line + 1, column + 1, character,);
        }
        if let Some(selection) = cursor.get_selection() {
            let selection_range = selection.0.abs_diff(selection.1);

            if selection.0 != selection.1 {
                status = format!("{status} ({selection_range} selected)");
            }
        }
        let selection_count = cursor.get_selection_count();
        if selection_count > 1 {
            status = format!("{status} {selection_count} selections");
        }
        Some(EditorInfo {
            cursor: status,
            line_ending: doc.buffer.with(|b| b.line_ending()).as_str(),
            language: doc.syntax().with(|s| s.language.name()),
        })
    });

    Frame {
        config,
        mode: tab.mode(),
        branch,
        diagnostic_count: (errors, warnings),
        progresses,
        left_shown,
        bottom_shown,
        right_shown,
        editor,
    }
}

impl Render for StatusView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab.clone();
        let frame = {
            let tab = tab.clone();
            self.tracker.track(move || read_frame(&tab))
        };
        let config = &frame.config;
        let theme = Theme(config.clone());
        let t = &theme;
        let status_fg = t.c(LapceColor::STATUS_FOREGROUND);
        let hover_bg = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);

        // upstream `on_resize`: the bar's height is fixed by `ui.status_height`
        let height = config.ui.status_height() as f64;
        if tab.status_height.get_untracked() != height {
            tab.status_height.set(height);
        }

        self.shown = Shown {
            mode: None,
            branch: (!frame.branch.is_empty()).then(|| frame.branch.clone()),
            errors: frame.diagnostic_count.0,
            warnings: frame.diagnostic_count.1,
            progresses: frame.progresses.clone(),
            cursor: frame.editor.as_ref().map(|e| e.cursor.clone()),
            line_ending: frame.editor.as_ref().map(|e| e.line_ending.to_string()),
            language: frame.editor.as_ref().map(|e| e.language.to_string()),
        };

        // ---- left ----
        let mut left: Vec<AnyElement> = Vec::new();
        if config.core.modal {
            let (name, bg, fg) = match frame.mode {
                Mode::Normal => (
                    "Normal",
                    LapceColor::STATUS_MODAL_NORMAL_BACKGROUND,
                    LapceColor::STATUS_MODAL_NORMAL_FOREGROUND,
                ),
                Mode::Insert => (
                    "Insert",
                    LapceColor::STATUS_MODAL_INSERT_BACKGROUND,
                    LapceColor::STATUS_MODAL_INSERT_FOREGROUND,
                ),
                Mode::Visual(mode) => (
                    match mode {
                        VisualMode::Normal => "Visual",
                        VisualMode::Linewise => "Visual Line",
                        VisualMode::Blockwise => "Visual Block",
                    },
                    LapceColor::STATUS_MODAL_VISUAL_BACKGROUND,
                    LapceColor::STATUS_MODAL_VISUAL_FOREGROUND,
                ),
                Mode::Terminal => (
                    "Terminal",
                    LapceColor::STATUS_MODAL_TERMINAL_BACKGROUND,
                    LapceColor::STATUS_MODAL_TERMINAL_FOREGROUND,
                ),
            };
            self.shown.mode = Some(name.to_string());
            left.push(
                div()
                    .debug_selector(|| "status-mode".into())
                    .flex()
                    .h_full()
                    .items_center()
                    .px(sz(10.))
                    .bg(t.c(bg))
                    .text_color(t.c(fg))
                    .child(name)
                    .into_any_element(),
            );
        }
        if !frame.branch.is_empty() {
            let workbench_command = tab.common.workbench_command;
            let (down, up) = (
                self.branch_pointer_down.clone(),
                self.branch_pointer_down.clone(),
            );
            left.push(
                div()
                    .id("status-branch")
                    .debug_selector(|| "status-branch".into())
                    .flex()
                    .h_full()
                    .items_center()
                    .px(sz(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        down.set(true);
                    })
                    .on_mouse_up(MouseButton::Left, move |_, _, _| {
                        if up.get() {
                            workbench_command
                                .send(LapceWorkbenchCommand::PaletteSCMReferences);
                        }
                        up.set(false);
                    })
                    .child(ui_icon(
                        t,
                        LapceIcons::SCM,
                        t.c(LapceColor::LAPCE_ICON_ACTIVE),
                    ))
                    .child(
                        div()
                            .ml(sz(10.))
                            .text_color(status_fg)
                            .child(frame.branch.clone()),
                    )
                    .into_any_element(),
            );
        }
        {
            let panel = tab.panel.clone();
            let (errors, warnings) = frame.diagnostic_count;
            left.push(
                div()
                    .id("status-diagnostics")
                    .debug_selector(|| "status-diagnostics".into())
                    .flex()
                    .h_full()
                    .items_center()
                    .px(sz(10.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        panel.show_panel(&PanelKind::Problem);
                    })
                    .child(ui_icon(
                        t,
                        LapceIcons::ERROR,
                        t.c(LapceColor::LAPCE_ICON_ACTIVE),
                    ))
                    .child(
                        div()
                            .ml(sz(5.))
                            .text_color(status_fg)
                            .child(errors.to_string()),
                    )
                    .child(div().ml(sz(5.)).child(ui_icon(
                        t,
                        LapceIcons::WARNING,
                        t.c(LapceColor::LAPCE_ICON_ACTIVE),
                    )))
                    .child(
                        div()
                            .ml(sz(5.))
                            .text_color(status_fg)
                            .child(warnings.to_string()),
                    )
                    .into_any_element(),
            );
        }
        left.push(
            div()
                .flex()
                .flex_row()
                .h_full()
                .min_w_0()
                .children(frame.progresses.iter().map(|p| {
                    div()
                        .flex()
                        .h_full()
                        .min_w_0()
                        .ml(sz(10.))
                        .items_center()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_color(status_fg)
                        .child(p.clone())
                }))
                .into_any_element(),
        );

        // ---- middle: panel container toggles ----
        let toggle = |id: &'static str,
                      pos: PanelContainerPosition,
                      shown: bool,
                      on: &'static str,
                      off: &'static str,
                      tooltip: &'static str| {
            let panel = tab.panel.clone();
            div()
                .debug_selector(move || id.into())
                .child(clickable_icon(
                    id,
                    t,
                    if shown { on } else { off },
                    move |_, _| panel.toggle_container_visual(&pos),
                    false,
                    false,
                    tooltip,
                ))
        };
        let middle = div()
            .flex()
            .h_full()
            .items_center()
            .text_color(status_fg)
            .child(toggle(
                "status-toggle-left",
                PanelContainerPosition::Left,
                frame.left_shown,
                LapceIcons::SIDEBAR_LEFT,
                LapceIcons::SIDEBAR_LEFT_OFF,
                "Toggle Left Panel",
            ))
            .child(toggle(
                "status-toggle-bottom",
                PanelContainerPosition::Bottom,
                frame.bottom_shown,
                LapceIcons::LAYOUT_PANEL,
                LapceIcons::LAYOUT_PANEL_OFF,
                "Toggle Bottom Panel",
            ))
            .child(toggle(
                "status-toggle-right",
                PanelContainerPosition::Right,
                frame.right_shown,
                LapceIcons::SIDEBAR_RIGHT,
                LapceIcons::SIDEBAR_RIGHT_OFF,
                "Toggle Right Panel",
            ));

        // ---- right: `status_text` items ----
        let mut right: Vec<AnyElement> = Vec::new();
        if let Some(info) = &frame.editor {
            let item = |id: &'static str, text: SharedString, kind: PaletteKind| {
                let palette = tab.palette.clone();
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .flex()
                    .h_full()
                    .items_center()
                    .px(sz(10.))
                    .text_color(status_fg)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        palette.run(kind.clone());
                    })
                    .child(text)
                    .into_any_element()
            };
            right.push(item(
                "status-cursor",
                info.cursor.clone().into(),
                PaletteKind::Line,
            ));
            right.push(item(
                "status-line-ending",
                info.line_ending.into(),
                PaletteKind::LineEnding,
            ));
            right.push(item(
                "status-language",
                info.language.into(),
                PaletteKind::Language,
            ));
        }

        div()
            .flex()
            .flex_none()
            .items_center()
            .h(sz(height as f32))
            .border_t_1()
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .bg(t.c(LapceColor::STATUS_BACKGROUND))
            .child(
                div()
                    .flex()
                    .h_full()
                    .min_w_0()
                    .flex_basis(sz(0.))
                    .flex_grow(1.)
                    .items_center()
                    .children(left),
            )
            .child(middle)
            .child(
                div()
                    .flex()
                    .h_full()
                    .flex_basis(sz(0.))
                    .flex_grow(1.)
                    .justify_end()
                    .children(right),
            )
    }
}
