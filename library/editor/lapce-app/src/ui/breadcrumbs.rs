//! Editor breadcrumbs: GPUI counterpart of Lapce's `editor_breadcrumbs`
//! (lapce-app/src/editor/view.rs), the top row of `editor_container_view`.
//!
//! The doc's path relative to the workspace, one section per component with
//! `BREADCRUMB_SEPARATOR` icons between them, plus "(version)" for history docs. One editor line
//! high, bottom border, hidden without a path or with `editor.show-bread-crumbs = false`.
//! Upstream scrolls the row to its end (`scroll_to(3000, 0)`) whenever the doc changes, so the
//! file name stays visible; the row's scroll handle does the same.

use std::{path::PathBuf, sync::Arc};

use floem::reactive::{SignalGet, ViewTracker};
use gpui::{
    Context, IntoElement, Render, ScrollHandle, Window, div, point, prelude::*,
};

use crate::{
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    doc::DocContent,
    editor::EditorData,
    ui::{
        components::icon::lapce_icon,
        theme::{Theme, sz},
    },
    workspace::LapceWorkspace,
};

pub struct BreadcrumbsView {
    data: EditorData,
    workspace: Arc<LapceWorkspace>,
    tracker: ViewTracker,
    scroll: ScrollHandle,
    last_path: Option<PathBuf>,
}

struct Frame {
    config: Arc<LapceConfig>,
    /// Upstream `doc_path` memo.
    path: Option<PathBuf>,
    history_version: Option<String>,
}

impl BreadcrumbsView {
    pub fn new(
        data: EditorData,
        workspace: Arc<LapceWorkspace>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            data,
            workspace,
            tracker: ViewTracker::new(cx),
            scroll: ScrollHandle::new(),
            last_path: None,
        }
    }
}

fn read_frame(data: &EditorData) -> Frame {
    let doc = data.doc_signal().get();
    let content = doc.content.get();
    let (path, history_version) = if let DocContent::History(history) = &content {
        (Some(history.path.clone()), Some(history.version.clone()))
    } else {
        (content.path().cloned(), None)
    };
    Frame {
        config: data.common.config.get(),
        path,
        history_version,
    }
}

/// Upstream's sections: the path relative to the workspace, by component.
pub fn sections(workspace: &LapceWorkspace, full_path: PathBuf) -> Vec<String> {
    let mut path = full_path;
    if let Some(workspace_path) = workspace.path.as_ref() {
        path = path
            .strip_prefix(workspace_path)
            .unwrap_or(&path)
            .to_path_buf();
    }
    path.ancestors()
        .filter_map(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

impl Render for BreadcrumbsView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let data = self.data.clone();
            self.tracker.track(move || read_frame(&data))
        };
        let config = &frame.config;
        let Some(path) = frame.path.clone() else {
            return div().into_any_element();
        };
        if !config.editor.show_bread_crumbs {
            return div().into_any_element();
        }
        // upstream `scroll_to(3000, 0)` on doc change: show the end
        if self.last_path.as_ref() != Some(&path) {
            self.last_path = Some(path.clone());
        }
        let max = self.scroll.max_offset();
        if max.x > gpui::px(0.) {
            self.scroll.set_offset(point(-max.x, gpui::px(0.)));
        }
        let t = Theme(config.clone());
        let separator = config.ui_svg(LapceIcons::BREADCRUMB_SEPARATOR);
        let items = sections(&self.workspace, path).into_iter().enumerate().map(
            |(i, section)| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .when(i > 0, |d| {
                        d.child(lapce_icon(
                            &separator,
                            Some(t.c(LapceColor::LAPCE_ICON_ACTIVE)),
                            t.icon_size(),
                        ))
                    })
                    .child(div().whitespace_nowrap().child(section))
            },
        );
        div()
            .id("editor-breadcrumbs")
            .debug_selector(|| "editor-breadcrumbs".into())
            .flex()
            .flex_none()
            .w_full()
            .h(sz(config.editor.line_height() as f32))
            .items_center()
            .border_b_1()
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .child(
                div()
                    .id("editor-breadcrumbs-scroll")
                    .flex()
                    .size_full()
                    .items_center()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .px(sz(10.))
                            .children(items),
                    )
                    .when_some(frame.history_version.clone(), |d, v| {
                        d.child(
                            div()
                                .flex_none()
                                .pr(sz(10.))
                                .whitespace_nowrap()
                                .child(format!("({v})")),
                        )
                    }),
            )
            .into_any_element()
    }
}
