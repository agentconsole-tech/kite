//! Workspace tabs (Phase 6.2): GPUI counterpart of Lapce's `workspace_tab_header` and
//! `workspace_title` (lapce-app/src/app.rs), over the verbatim `WindowData`
//! (`window_tabs`, `active`, `move_tab`, `run_window_command`).
//!
//! Shown only with two or more tabs, above the active tab's title bar: macOS traffic-light
//! spacer, one tab per workspace (title, close button, active underline), the "+" button
//! (`NewWorkspaceTab`), a drag area and window controls. Tab width is upstream's
//! `min(available / n, 200)`.
//! - Click activates (`active.set`), × runs `CloseWorkspaceTab`.
//! - Drag a tab onto the left or right half of another to reorder (`move_tab`); the target edge
//!   shows a 3px `LAPCE_TAB_ACTIVE_UNDERLINE` bar (upstream `drag_over_left`).
//! - Writes `window_tab_header_height` (0 while hidden), like upstream's `on_resize`.

use std::rc::Rc;

use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{AnyElement, IntoElement, Render, Window, div, prelude::*, px};

use crate::{
    command::WindowCommand,
    config::{color::LapceColor, icon::LapceIcons},
    ui::{
        components::button::clickable_icon,
        theme::{Theme, sz},
        title::{TITLE_HEIGHT, drag_window_area, window_controls},
    },
    window::WindowData,
    workspace::{LapceWorkspace, LapceWorkspaceType},
};

/// Upstream `workspace_title`, verbatim.
pub fn workspace_title(workspace: &LapceWorkspace) -> Option<String> {
    let p = workspace.path.as_ref()?;
    let dir = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
    Some(match &workspace.kind {
        LapceWorkspaceType::Local => format!("{dir}"),
        LapceWorkspaceType::RemoteSSH(remote) => format!("{dir} [{remote}]"),
        #[cfg(windows)]
        LapceWorkspaceType::RemoteWSL(remote) => format!("{dir} [{remote}]"),
    })
}

/// Upstream window title (`window(..).window_title(..)`).
pub fn window_title(data: &WindowData) -> String {
    let active = data.active.get_untracked();
    let workspace = data.window_tabs.with_untracked(|tabs| {
        tabs.get(active)
            .or_else(|| tabs.last())
            .and_then(|(_, tab)| tab.workspace.display())
    });
    match workspace {
        Some(workspace) => format!("{workspace} - Kite Code"),
        None => "Kite Code".to_string(),
    }
}

/// A workspace tab being dragged (its index).
#[derive(Clone)]
struct DraggedWorkspaceTab(usize);

struct DragPreview {
    theme: Theme,
    title: String,
}

impl Render for DragPreview {
    fn render(
        &mut self,
        _: &mut Window,
        _: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        // upstream `dragging_style`
        div()
            .px(sz(10.))
            .py(sz(6.))
            .border_1()
            .rounded(sz(6.))
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND).opacity(0.7))
            .bg(t.c(LapceColor::PANEL_BACKGROUND).opacity(0.7))
            .child(self.title.clone())
    }
}

/// Upstream `workspace_tab_header`. Reads its signals tracked (call inside the window's
/// tracker pass). `None` (and header height 0) with fewer than two tabs.
pub fn header(
    data: &WindowData,
    window_width: f64,
    theme: &Theme,
) -> Option<AnyElement> {
    let tabs = data.window_tabs.get();
    let header_height = data.common.window_tab_header_height;
    if tabs.len() < 2 {
        if header_height.get_untracked() != 0.0 {
            header_height.set(0.0);
        }
        return None;
    }
    if header_height.get_untracked() != TITLE_HEIGHT as f64 {
        header_height.set(TITLE_HEIGHT as f64);
    }
    let active = data.active.get();
    let config = data.config.get();
    let t = theme;
    let is_macos = cfg!(target_os = "macos");

    // upstream `tab_width` memo (the "+" button is 10 + icon + 8 + 10 wide)
    let add_icon_width = 10.0 + config.ui.icon_size() as f64 + 8.0 + 10.0;
    let window_control_width = if !is_macos && config.core.custom_titlebar {
        // three 16px-margin icons
        3.0 * (config.ui.icon_size() as f64 + 8.0) + 10.0 + 16.0 + 16.0 + 6.0
    } else {
        0.0
    };
    let available = window_width
        - add_icon_width
        - if is_macos { 75.0 } else { 0.0 }
        - window_control_width
        - 30.0;
    let tab_width = (available / tabs.len() as f64).min(200.0);

    let underline = t.c(LapceColor::LAPCE_TAB_ACTIVE_UNDERLINE);
    let border = t.c(LapceColor::LAPCE_BORDER);
    let items = tabs.iter().enumerate().map(|(i, (index, tab))| {
        // keep each tab's index signal current (upstream does this in the dyn_stack items fn)
        if index.get_untracked() != i {
            index.set(i);
        }
        let title = workspace_title(&tab.workspace)
            .unwrap_or_else(|| String::from("New Tab"));
        let window_data = data.clone();
        let active_signal = data.active;
        let preview = (t.clone(), title.clone());
        // upstream `drag_over_left`: two halves as drop targets
        let half = |left: bool| {
            let window_data = data.clone();
            div()
                .id(("workspace-tab-drop", i * 2 + usize::from(left)))
                .debug_selector(move || {
                    format!(
                        "workspace-tab-drop-{i}-{}",
                        if left { "left" } else { "right" }
                    )
                })
                .h_full()
                .flex_1()
                .drag_over::<DraggedWorkspaceTab>(move |s, _, _, _| {
                    if left {
                        s.border_l(px(3.)).border_color(underline)
                    } else {
                        s.border_r(px(3.)).border_color(underline)
                    }
                })
                .on_drop(move |d: &DraggedWorkspaceTab, _, _| {
                    let new_index = if left { i } else { i + 1 };
                    window_data.move_tab(d.0, new_index);
                })
        };
        div()
            .id(("workspace-tab", tab.window_tab_id.to_raw() as usize))
            .debug_selector(move || format!("workspace-tab-{i}"))
            .relative()
            .flex_none()
            .h_full()
            .w(sz(tab_width as f32))
            .on_drag(DraggedWorkspaceTab(i), move |_, _, _, cx| {
                let (theme, title) = preview.clone();
                cx.new(|_| DragPreview { theme, title })
            })
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                active_signal.set(i);
            })
            .child(
                div()
                    .flex()
                    .size_full()
                    .min_w_0()
                    .items_center()
                    .border_r_1()
                    .border_color(border)
                    .when(is_macos && i == 0, |d| d.border_l_1())
                    .child(
                        div()
                            .ml(sz(10.))
                            .min_w_0()
                            .flex_basis(px(0.))
                            .flex_grow(1.)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(title),
                    )
                    .child(div().mx(sz(6.)).child(clickable_icon(
                        ("workspace-tab-close", i),
                        t,
                        LapceIcons::WINDOW_CLOSE,
                        move |_, _| {
                            window_data.run_window_command(
                                WindowCommand::CloseWorkspaceTab { index: Some(i) },
                            );
                        },
                        false,
                        false,
                        "Close",
                    ))),
            )
            // active underline
            .when(active == i, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .px(sz(3.))
                        .child(
                            div().size_full().border_b_2().border_color(underline),
                        ),
                )
            })
            // drop halves on top
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .child(half(true))
                    .child(half(false)),
            )
    });

    let new_tab = {
        let window_data = data.clone();
        div()
            .flex()
            .h_full()
            .pl(sz(10.))
            .pr(sz(10.))
            .items_center()
            .debug_selector(|| "workspace-tab-add".into())
            .child(clickable_icon(
                "workspace-tab-add",
                t,
                LapceIcons::ADD,
                move |_, _| {
                    window_data.run_window_command(WindowCommand::NewWorkspaceTab {
                        workspace: LapceWorkspace::default(),
                        end: true,
                    });
                },
                false,
                false,
                "New Workspace Tab",
            ))
    };

    Some(
        div()
            .id("workspace-tab-header")
            .debug_selector(|| "workspace-tab-header".into())
            .flex()
            .flex_none()
            .w_full()
            .h(sz(TITLE_HEIGHT))
            .items_center()
            .border_b_1()
            .border_color(border)
            .bg(t.c(LapceColor::PANEL_BACKGROUND))
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .when(is_macos, |d| {
                d.child(
                    drag_window_area("workspace-tabs-traffic-lights")
                        .flex_none()
                        .w(sz(75.)),
                )
            })
            .child(div().flex().h_full().children(items))
            .child(new_tab)
            .child(drag_window_area("workspace-tabs-drag"))
            .children(window_controls(
                t,
                data.common.window_command,
                false,
                tabs.len(),
                data.common.window_maximized.get(),
                &config,
            ))
            .into_any_element(),
    )
}

/// Keep only the per-tab views of tabs that still exist (keys are `Rc` pointers).
pub fn live_tab_keys(data: &WindowData) -> Vec<usize> {
    data.window_tabs.with_untracked(|tabs| {
        tabs.iter().map(|(_, t)| Rc::as_ptr(t) as usize).collect()
    })
}
