//! The problems panel (Phase 8.4): GPUI counterpart of Lapce's `problem_panel` /
//! `problem_section` / `file_view` / `item_view` / `related_view`
//! (lapce-app/src/panel/problem_view.rs), over the main split's `diagnostics`.
//!
//! - Two foldable sections: "Errors" (bordered towards "Warnings") and "Warnings".
//! - Per file with diagnostics of that severity: a header (chevron, file icon, name, dim folder
//!   relative to the workspace; a click collapses the file), then one row per diagnostic (the
//!   severity icon and the message; a click jumps there: the span's offset when the doc has
//!   spans, else the LSP position) and its related information (link icon, "file [line, col]:
//!   message", dim; a click jumps there). Indents are upstream's: 10 + (icon + 6) × level.
//! - Diagnostics come from `diagnostics_span` when the doc is open, else the raw list (upstream's
//!   per-file effect, computed in the tracked pass here).

use std::{collections::HashMap, path::PathBuf, rc::Rc, sync::Arc};

use floem::reactive::{SignalGet, ViewTracker};
use gpui::{
    AnyElement, Context, IntoElement, MouseButton, Render, Window, div, prelude::*,
};
use lsp_types::{DiagnosticRelatedInformation, DiagnosticSeverity};

use crate::{
    command::InternalCommand,
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    doc::EditorDiagnostic,
    editor::location::{EditorLocation, EditorPosition},
    lsp::path_from_url,
    panel::{data::PanelSection, position::PanelPosition},
    ui::{
        components::icon::lapce_icon,
        panel_section::{SectionHeight, foldable_section, sections},
        theme::{Theme, sz},
    },
    window_tab::WindowTabData,
};

pub struct ProblemsView {
    tab: Rc<WindowTabData>,
    position: PanelPosition,
    /// Upstream `collapsed` per file view (file, is_error).
    collapsed: HashMap<(PathBuf, bool), bool>,
    tracker: ViewTracker,
}

struct Frame {
    config: Arc<LapceConfig>,
    /// (path, errors, warnings)
    files: Vec<(PathBuf, Vec<EditorDiagnostic>, Vec<EditorDiagnostic>)>,
    errors_open: bool,
    warnings_open: bool,
}

/// Upstream `file_view`'s effect: this severity's diagnostics of one file.
fn of_severity(
    data: &crate::doc::DiagnosticData,
    severity: DiagnosticSeverity,
) -> Vec<EditorDiagnostic> {
    let span = data.diagnostics_span.get();
    if !span.is_empty() {
        span.iter()
            .filter_map(|(iv, diag)| {
                if diag.severity == Some(severity) {
                    Some(EditorDiagnostic {
                        range: Some((iv.start, iv.end)),
                        diagnostic: diag.to_owned(),
                    })
                } else {
                    None
                }
            })
            .collect()
    } else {
        data.diagnostics
            .get()
            .into_iter()
            .filter_map(|d| {
                if d.severity == Some(severity) {
                    Some(EditorDiagnostic {
                        range: None,
                        diagnostic: d,
                    })
                } else {
                    None
                }
            })
            .collect()
    }
}

impl ProblemsView {
    pub fn new(
        tab: Rc<WindowTabData>,
        position: PanelPosition,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            tab,
            position,
            collapsed: HashMap::new(),
            tracker: ViewTracker::new(cx),
        }
    }

    fn read_frame(&self) -> Frame {
        let tab = &self.tab;
        let files = tab
            .main_split
            .diagnostics
            .get()
            .into_iter()
            .map(|(path, data)| {
                (
                    path,
                    of_severity(&data, DiagnosticSeverity::ERROR),
                    of_severity(&data, DiagnosticSeverity::WARNING),
                )
            })
            .collect();
        Frame {
            config: tab.common.config.get(),
            files,
            errors_open: tab.panel.section_open(PanelSection::Error).get(),
            warnings_open: tab.panel.section_open(PanelSection::Warn).get(),
        }
    }

    /// Upstream `problem_section`.
    fn section(
        &self,
        frame: &Frame,
        t: &Theme,
        is_error: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let config = &frame.config;
        let icon_size = config.ui.icon_size() as f32;
        let indent = |level: f32| sz(10. + (icon_size + 6.) * level);
        let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
        let dim = t.c(LapceColor::EDITOR_DIM);
        let internal_command = self.tab.common.internal_command;
        let (icon, icon_color) = if is_error {
            (LapceIcons::ERROR, t.c(LapceColor::LAPCE_ERROR))
        } else {
            (LapceIcons::WARNING, t.c(LapceColor::LAPCE_WARN))
        };
        let tag = if is_error { "error" } else { "warning" };
        let workspace = self.tab.workspace.clone();

        let mut files = Vec::new();
        for (fi, (full_path, errors, warnings)) in frame.files.iter().enumerate() {
            let diags = if is_error { errors } else { warnings };
            if diags.is_empty() {
                continue;
            }
            let collapsed = self
                .collapsed
                .get(&(full_path.clone(), is_error))
                .copied()
                .unwrap_or(false);
            let path = workspace
                .path
                .as_ref()
                .and_then(|w| full_path.strip_prefix(w).ok())
                .unwrap_or(full_path)
                .to_path_buf();
            let file_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let folder = path
                .parent()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let (svg, color) = config.file_svg(&path);
            let key = (full_path.clone(), is_error);
            let header = div()
                .id((
                    if is_error {
                        "problem-file-e"
                    } else {
                        "problem-file-w"
                    },
                    fi,
                ))
                .debug_selector({
                    let name = file_name.clone();
                    move || format!("problem-{tag}-file-{name}")
                })
                .relative()
                .flex()
                .w_full()
                .min_w_0()
                .pl(indent(2.))
                .pr(sz(10.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let c = this.collapsed.entry(key.clone()).or_insert(false);
                    *c = !*c;
                    cx.notify();
                }))
                .child(
                    div()
                        .mr(sz(6.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(file_name.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_color(dim)
                        .child(folder),
                )
                // chevron + file icon, absolutely placed like upstream
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left(sz(10.))
                        .h_full()
                        .flex()
                        .items_center()
                        .child(div().mr(sz(6.)).child(lapce_icon(
                            &config.ui_svg(if collapsed {
                                LapceIcons::ITEM_CLOSED
                            } else {
                                LapceIcons::ITEM_OPENED
                            }),
                            Some(t.c(LapceColor::LAPCE_ICON_ACTIVE)),
                            t.icon_size(),
                        )))
                        .child(lapce_icon(
                            &svg,
                            color.map(crate::ui::to_hsla),
                            t.icon_size(),
                        )),
                );
            let items = (!collapsed).then(|| {
                diags.iter().enumerate().map(|(di, d)| {
                    // upstream `item_view`
                    let position = if let Some((start, _)) = d.range {
                        EditorPosition::Offset(start)
                    } else {
                        EditorPosition::Position(d.diagnostic.range.start)
                    };
                    let location = EditorLocation {
                        path: full_path.clone(),
                        position: Some(position),
                        scroll_offset: None,
                        ignore_unconfirmed: false,
                        same_editor_tab: false,
                    };
                    let related =
                        d.diagnostic.related_information.clone().unwrap_or_default();
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .min_w_0()
                        .child(
                            div()
                                .id(("problem-item", fi * 10_000 + di))
                                .debug_selector({
                                    let name = file_name.clone();
                                    move || format!("problem-{tag}-{name}-{di}")
                                })
                                .relative()
                                .w_full()
                                .min_w_0()
                                .pl(indent(3.))
                                .pr(sz(10.))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    internal_command.send(
                                        InternalCommand::JumpToLocation {
                                            location: location.clone(),
                                        },
                                    );
                                })
                                .child(d.diagnostic.message.clone())
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left(indent(2.))
                                        .flex()
                                        .items_center()
                                        .child(lapce_icon(
                                            &config.ui_svg(icon),
                                            Some(icon_color),
                                            t.icon_size(),
                                        ))
                                        .child(" "),
                                ),
                        )
                        .children(related_view(
                            related,
                            internal_command,
                            config,
                            t,
                            indent(3.),
                            indent(4.),
                        ))
                })
            });
            files.push(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .w_full()
                    .child(header)
                    .children(items.into_iter().flatten()),
            );
        }
        div()
            .id(if is_error {
                "problems-errors"
            } else {
                "problems-warnings"
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .line_height(gpui::relative(1.8))
            .overflow_y_scroll()
            .children(files)
            .into_any_element()
    }
}

/// Upstream `related_view`.
fn related_view(
    related: Vec<DiagnosticRelatedInformation>,
    internal_command: crate::listener::Listener<InternalCommand>,
    config: &LapceConfig,
    t: &Theme,
    icon_left: gpui::Rems,
    text_left: gpui::Rems,
) -> Option<AnyElement> {
    if related.is_empty() {
        return None;
    }
    let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
    let rows = related.into_iter().map(|related| {
        let full_path = path_from_url(&related.location.uri);
        let path = full_path
            .file_name()
            .and_then(|f| f.to_str())
            .map(|f| {
                format!(
                    "{f} [{}, {}]: ",
                    related.location.range.start.line,
                    related.location.range.start.character
                )
            })
            .unwrap_or_default();
        let location = EditorLocation {
            path: full_path,
            position: Some(EditorPosition::Position(related.location.range.start)),
            scroll_offset: None,
            ignore_unconfirmed: false,
            same_editor_tab: false,
        };
        div()
            .id("problem-related")
            .w_full()
            .min_w_0()
            .pl(text_left)
            .pr(sz(10.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                internal_command.send(InternalCommand::JumpToLocation {
                    location: location.clone(),
                });
            })
            .child(format!("{path}{}", related.message))
    });
    Some(
        div()
            .relative()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .text_color(t.c(LapceColor::EDITOR_DIM))
            .children(rows)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(icon_left)
                    .flex()
                    .items_center()
                    .child(lapce_icon(
                        &config.ui_svg(LapceIcons::LINK),
                        Some(t.c(LapceColor::EDITOR_DIM)),
                        t.icon_size(),
                    ))
                    .child(" "),
            )
            .into_any_element(),
    )
}

impl Render for ProblemsView {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let frame = {
            let this = &*self;
            self.tracker.track(|| this.read_frame())
        };
        let t = Theme(frame.config.clone());
        let panel = self.tab.panel.clone();
        let is_bottom = self.position.is_bottom();
        let errors = if frame.errors_open {
            self.section(&frame, &t, true, cx)
        } else {
            div().into_any_element()
        };
        let warnings = if frame.warnings_open {
            self.section(&frame, &t, false, cx)
        } else {
            div().into_any_element()
        };
        let border = t.c(LapceColor::LAPCE_BORDER);
        sections(
            self.position,
            vec![
                foldable_section(
                    &t,
                    "errors",
                    "Errors",
                    panel.section_open(PanelSection::Error),
                    SectionHeight::Flex,
                    self.position,
                    errors,
                )
                // upstream `add_style`: a border towards the next section
                .border_color(border)
                .when(is_bottom, |d| d.border_r_1())
                .when(!is_bottom, |d| d.border_b_1())
                .into_any_element(),
                foldable_section(
                    &t,
                    "warnings",
                    "Warnings",
                    panel.section_open(PanelSection::Warn),
                    SectionHeight::Flex,
                    self.position,
                    warnings,
                )
                .into_any_element(),
            ],
        )
        .debug_selector(|| "problems".into())
        .text_color(t.c(LapceColor::PANEL_FOREGROUND))
    }
}
