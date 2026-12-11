//! The source control panel (Phase 8.3): GPUI counterpart of Lapce's `source_control_panel` /
//! `file_diffs_view` (lapce-app/src/panel/source_control_view.rs), over the verbatim
//! `SourceControlData`.
//!
//! - Commit area (10px padding): a 120px bordered box with Lapce's editor on `editor` (the
//!   multi-line commit message; active while `Focus::Panel(SourceControl)`, keys reach it through
//!   the window's `Focus` routing) and a dim "Commit Message" placeholder while empty; under it the
//!   "Commit" button (`SourceControlData::commit`).
//! - "Changes" (foldable, `PanelSection::Changes`): one row per changed file: checkbox (toggles
//!   whether it is included), file icon, name, dim folder relative to the workspace, and the
//!   diff-kind icon (modified / added / removed / renamed, in the source-control colors) at the
//!   right. A click opens the file's changes (`OpenFileChanges`); right-click offers
//!   "Discard Changes" (`SourceControlDiscardTargetFileChanges`).
//! - A press anywhere in the panel gives it focus (upstream `on_event_stop(PointerDown)`).

use std::{path::PathBuf, rc::Rc, sync::Arc};

use floem::{
    action::show_context_menu,
    menu::{Menu, MenuItem},
    reactive::{SignalGet, SignalUpdate, SignalWith, ViewTracker},
};
use gpui::{
    Context, Entity, IntoElement, MouseButton, Render, Window, div, prelude::*,
};
use lapce_core::buffer::rope_text::RopeText;
use lapce_rpc::source_control::FileDiff;

use crate::{
    command::{CommandKind, InternalCommand, LapceCommand, LapceWorkbenchCommand},
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    panel::{data::PanelSection, kind::PanelKind, position::PanelPosition},
    ui::{
        components::{checkbox::checkbox, icon::lapce_icon},
        editor_view::EditorView,
        panel_section::{SectionHeight, foldable_section},
        theme::{Theme, sz},
    },
    window_tab::{Focus, WindowTabData},
};

pub struct SourceControlView {
    tab: Rc<WindowTabData>,
    position: PanelPosition,
    editor: Entity<EditorView>,
    tracker: ViewTracker,
}

struct Frame {
    config: Arc<LapceConfig>,
    diffs: Vec<(PathBuf, FileDiff, bool)>,
    is_empty: bool,
    focused: bool,
    changes_open: bool,
}

impl SourceControlView {
    pub fn new(
        tab: Rc<WindowTabData>,
        position: PanelPosition,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = tab.common.focus;
        // upstream `is_active`
        let is_active = move |tracked: bool| {
            let focus = if tracked {
                focus.get()
            } else {
                focus.get_untracked()
            };
            focus == Focus::Panel(PanelKind::SourceControl)
        };
        let data = tab.source_control.editor.clone();
        let keypress = Rc::new(tab.common.keypress.get_untracked());
        let editor = cx.new(|cx| {
            EditorView::for_data_with(data, keypress, &tab, is_active, cx)
        });
        Self {
            tab,
            position,
            editor,
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn editor(&self) -> &Entity<EditorView> {
        &self.editor
    }

    fn read_frame(&self) -> Frame {
        let sc = &self.tab.source_control;
        Frame {
            config: sc.common.config.get(),
            diffs: sc
                .file_diffs
                .get()
                .into_iter()
                .map(|(path, (diff, checked))| (path, diff, checked))
                .collect(),
            is_empty: sc.editor.doc_signal().get().buffer.with(|b| b.len() == 0),
            focused: sc.common.focus.get() == Focus::Panel(PanelKind::SourceControl),
            changes_open: self.tab.panel.section_open(PanelSection::Changes).get(),
        }
    }
}

impl Render for SourceControlView {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let frame = {
            let this = &*self;
            self.tracker.track(|| this.read_frame())
        };
        let t = Theme(frame.config.clone());
        let sc = self.tab.source_control.clone();
        let focus = sc.common.focus;

        // the commit editor holds keyboard focus (IME / typed text) while the panel is focused
        if frame.focused {
            let h = self.editor.read(cx).focus.clone();
            if !h.is_focused(window) && !crate::ui::text_input::claims_focus(window)
            {
                window.focus(&h, cx);
            }
        }

        let commit_box = div()
            .id("commit-message")
            .debug_selector(|| "commit-message".into())
            .relative()
            .w_full()
            .h(sz(120.))
            .border_1()
            .rounded(sz(6.))
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .bg(t.c(LapceColor::EDITOR_BACKGROUND))
            .overflow_hidden()
            .cursor_text()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .pl(sz(10.))
                    .py(sz(6.))
                    .child(self.editor.clone()),
            )
            .when(frame.is_empty, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(sz(6.))
                        .left(sz(10.))
                        .flex()
                        .items_center()
                        .h(sz(frame.config.editor.line_height() as f32))
                        .text_color(t.c(LapceColor::EDITOR_DIM))
                        .child("Commit Message"),
                )
            });
        let commit_button = {
            let sc = sc.clone();
            let (hover, active) = (
                t.c(LapceColor::PANEL_HOVERED_BACKGROUND),
                t.c(LapceColor::PANEL_HOVERED_ACTIVE_BACKGROUND),
            );
            div()
                .id("commit-button")
                .debug_selector(|| "commit-button".into())
                .mt(sz(10.))
                .w_full()
                .flex()
                .justify_center()
                .line_height(gpui::relative(1.6))
                .border_1()
                .rounded(sz(6.))
                .border_color(t.c(LapceColor::LAPCE_BORDER))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(active))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    sc.commit();
                })
                .child("Commit")
        };

        let changes = if frame.changes_open {
            file_diffs_view(&self.tab, &frame, &t).into_any_element()
        } else {
            div().into_any_element()
        };

        div()
            .id("source-control")
            .debug_selector(|| "source-control".into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .text_color(t.c(LapceColor::PANEL_FOREGROUND))
            .on_any_mouse_down(move |_, _, _| {
                if focus.get_untracked() != Focus::Panel(PanelKind::SourceControl) {
                    focus.set(Focus::Panel(PanelKind::SourceControl));
                }
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .p(sz(10.))
                    .child(commit_box)
                    .child(commit_button),
            )
            .child(
                foldable_section(
                    &t,
                    "changes",
                    "Changes",
                    self.tab.panel.section_open(PanelSection::Changes),
                    SectionHeight::Flex,
                    self.position,
                    changes,
                )
                .flex_grow(1.),
            )
    }
}

/// Upstream `file_diffs_view`.
fn file_diffs_view(
    tab: &WindowTabData,
    frame: &Frame,
    t: &Theme,
) -> impl IntoElement {
    let sc = &tab.source_control;
    let file_diffs = sc.file_diffs;
    let workspace = sc.common.workspace.clone();
    let lapce_command = sc.common.lapce_command;
    let internal_command = sc.common.internal_command;
    let config = &frame.config;
    let icon_size = config.ui.icon_size() as f32;
    let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
    let rows = frame.diffs.iter().enumerate().map(|(i, (full_path, diff, checked))| {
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
        let (diff_icon, diff_color) = match diff {
            FileDiff::Modified(_) => {
                (LapceIcons::SCM_DIFF_MODIFIED, LapceColor::SOURCE_CONTROL_MODIFIED)
            }
            FileDiff::Added(_) => {
                (LapceIcons::SCM_DIFF_ADDED, LapceColor::SOURCE_CONTROL_ADDED)
            }
            FileDiff::Deleted(_) => {
                (LapceIcons::SCM_DIFF_REMOVED, LapceColor::SOURCE_CONTROL_REMOVED)
            }
            FileDiff::Renamed(_, _) => {
                (LapceIcons::SCM_DIFF_RENAMED, LapceColor::SOURCE_CONTROL_MODIFIED)
            }
        };
        let (toggle_path, click_path, menu_diff) =
            (full_path.clone(), full_path.clone(), diff.clone());
        div()
            .id(("scm-change", i))
            .debug_selector(move || format!("scm-change-{i}"))
            .relative()
            .flex()
            .w_full()
            .items_center()
            .pl(sz(10.))
            .pr(sz(10. + icon_size + 6.))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                internal_command.send(InternalCommand::OpenFileChanges {
                    path: click_path.clone(),
                });
            })
            .on_mouse_down(MouseButton::Right, move |_, _, _| {
                let diff = menu_diff.clone();
                let discard = move || {
                    lapce_command.send(LapceCommand {
                        kind: CommandKind::Workbench(
                            LapceWorkbenchCommand::SourceControlDiscardTargetFileChanges,
                        ),
                        data: Some(serde_json::json!(diff.clone())),
                    });
                };
                let menu = Menu::new("").entry(MenuItem::new("Discard Changes").action(discard));
                show_context_menu(menu, None);
            })
            .child(
                div()
                    .id(("scm-check", i))
                    .debug_selector(move || format!("scm-check-{i}"))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        file_diffs.update(|diffs| {
                            if let Some((_, checked)) = diffs.get_mut(&toggle_path) {
                                *checked = !*checked;
                            }
                        });
                    })
                    .child(checkbox(t, *checked)),
            )
            .child(div().flex_none().m(sz(6.)).child(lapce_icon(
                &svg,
                color.map(crate::ui::to_hsla),
                t.icon_size(),
            )))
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
                    .flex_basis(gpui::px(0.))
                    .flex_grow(1.)
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_color(t.c(LapceColor::EDITOR_DIM))
                    .child(folder),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .pr(sz(20.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(lapce_icon(
                        &config.ui_svg(diff_icon),
                        Some(t.c(diff_color)),
                        t.icon_size(),
                    )),
            )
    });
    div()
        .id("scm-changes")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .flex_col()
        .line_height(gpui::relative(1.6))
        .overflow_y_scroll()
        .children(rows)
}
