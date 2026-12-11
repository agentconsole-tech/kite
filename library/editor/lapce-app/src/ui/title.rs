//! The title bar (Phase 6.1): GPUI counterpart of Lapce's `title` (lapce-app/src/title.rs), its
//! `left` / `middle` / `right` sections and `window_controls_view`, plus the window's drag and
//! resize areas.
//!
//! - Left: macOS traffic-light spacer (75px, hidden when workspace tabs show above), logo and
//!   menu button (`window_menu`, not on macOS), and the remote button (proxy-state color for
//!   remote workspaces; menu: Connect to SSH Host, Disconnect, WSL on Windows).
//! - Middle: Jump Backward / Forward (disabled from `can_jump_location_*`), the workspace search
//!   box (click: help-and-file palette, or the workspace palette with no folder) with its
//!   Open Folder / Recent menu, and Run and Debug.
//! - Right: the settings menu (command palette, settings, shortcuts, theme colors, update entry,
//!   about) with the update badge, and window controls (not on macOS, only with
//!   `core.custom_titlebar`, and not when the workspace tab header shows them).
//! - Empty parts are `drag_window_area`s: drag moves the window, double-click zooms (macOS
//!   `titlebar_double_click`).
//! - Upstream's `popout_menu` opens below the view; here the menu opens at the click.
//!
//! The window itself is created like Lapce's (`show_titlebar(false)` on macOS or with
//! `custom_titlebar`): see [`window_titlebar`] and [`window_decorations`].

use std::{rc::Rc, sync::Arc};

use floem::{
    menu::{Menu, MenuItem},
    reactive::{SignalGet, SignalUpdate, ViewTracker},
};
use gpui::{
    AnyElement, Context, Hsla, IntoElement, MouseButton, Render, ResizeEdge,
    SharedString, TitlebarOptions, Window, WindowControlArea, WindowDecorations,
    div, point, prelude::*, px,
};
use lapce_core::meta;
use lapce_rpc::proxy::ProxyStatus;

use crate::{
    app::window_menu,
    command::{LapceWorkbenchCommand, WindowCommand},
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    ui::{
        components::{
            button::clickable_icon, button::not_clickable_icon, icon::lapce_icon,
        },
        theme::{Theme, sz},
    },
    window_tab::WindowTabData,
};

/// Upstream title height (`height(37.0)`).
pub const TITLE_HEIGHT: f32 = 37.0;

/// Lapce hides the OS titlebar on macOS (traffic lights stay, over its 75px spacer) and with
/// `core.custom_titlebar` elsewhere.
pub fn window_titlebar(
    title: SharedString,
    custom_titlebar: bool,
) -> TitlebarOptions {
    let hide = cfg!(target_os = "macos") || custom_titlebar;
    TitlebarOptions {
        title: Some(title),
        appears_transparent: hide,
        // centered in the 37px bar, inside the 75px spacer
        traffic_light_position: hide.then(|| point(px(12.), px(12.))),
    }
}

/// Linux: client-side decorations with `custom_titlebar` (Lapce draws controls and resize areas).
pub fn window_decorations(custom_titlebar: bool) -> Option<WindowDecorations> {
    (!cfg!(target_os = "macos") && custom_titlebar)
        .then_some(WindowDecorations::Client)
}

pub struct TitleView {
    tab: Rc<WindowTabData>,
    tracker: ViewTracker,
}

struct Frame {
    config: Arc<LapceConfig>,
    num_window_tabs: usize,
    proxy_status: Option<ProxyStatus>,
    can_jump_backward: bool,
    can_jump_forward: bool,
    latest_version: Option<String>,
    update_in_progress: bool,
    window_maximized: bool,
}

fn read_frame(tab: &WindowTabData) -> Frame {
    let window_common = &tab.common.window_common;
    // upstream `latest_version` memo
    let latest_release = window_common.latest_release.get();
    let latest_version = latest_release.as_ref().as_ref().map(|r| r.version.clone());
    let latest_version = if latest_version.is_some()
        && latest_version.as_deref() != Some(meta::VERSION)
    {
        latest_version
    } else {
        None
    };
    Frame {
        config: tab.common.config.get(),
        num_window_tabs: window_common.num_window_tabs.get(),
        proxy_status: tab.common.proxy_status.get(),
        can_jump_backward: tab.main_split.can_jump_location_backward(true),
        can_jump_forward: tab.main_split.can_jump_location_forward(true),
        latest_version,
        update_in_progress: tab.update_in_progress.get(),
        window_maximized: window_common.window_maximized.get(),
    }
}

/// Upstream `drag_window_area(empty())` with `flex_basis(0).flex_grow(1)`.
pub fn drag_window_area(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h_full()
        .flex_basis(px(0.))
        .flex_grow(1.)
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |e, window, _| {
            if e.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
}

/// Upstream `popout_menu`: show `menu` (the shim's Floem menu, as a native menu) at the click.
fn popout(
    menu: impl Fn() -> Menu + 'static,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) {
    move |e, _, _| {
        let p = e.position();
        floem::action::show_context_menu(
            menu(),
            Some(floem::kurbo::Point::new(
                f32::from(p.x) as f64,
                f32::from(p.y) as f64,
            )),
        );
    }
}

impl TitleView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        Self {
            tab,
            tracker: ViewTracker::new(cx),
        }
    }

    fn left(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let is_macos = cfg!(target_os = "macos");
        let workspace = self.tab.workspace.clone();
        let is_local = workspace.kind.is_local();
        let common = &self.tab.common;
        let (lapce_command, workbench_command) =
            (common.lapce_command, common.workbench_command);
        let proxy_status = common.proxy_status;
        let config = &frame.config;

        let remote_icon_color = if is_local {
            t.c(LapceColor::LAPCE_ICON_ACTIVE)
        } else {
            match frame.proxy_status {
                Some(_) => gpui::white(),
                None => t.c(LapceColor::LAPCE_ICON_ACTIVE),
            }
        };
        let remote_bg: Hsla = if is_local {
            gpui::transparent_black()
        } else {
            match frame.proxy_status {
                Some(ProxyStatus::Connected) => {
                    t.c(LapceColor::LAPCE_REMOTE_CONNECTED)
                }
                Some(ProxyStatus::Connecting) => {
                    t.c(LapceColor::LAPCE_REMOTE_CONNECTING)
                }
                Some(ProxyStatus::Disconnected) => {
                    t.c(LapceColor::LAPCE_REMOTE_DISCONNECTED)
                }
                None => gpui::transparent_black(),
            }
        };
        let remote_size = sz((config.ui.icon_size() as f32 + 2.0).min(30.0));
        let (hover, active) = (
            t.c(LapceColor::PANEL_HOVERED_BACKGROUND),
            t.c(LapceColor::PANEL_HOVERED_ACTIVE_BACKGROUND),
        );
        let remote = div()
            .id("title-remote")
            .debug_selector(|| "title-remote".into())
            .flex()
            .h_full()
            .px(sz(10.))
            .items_center()
            .bg(remote_bg)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(active))
            .tooltip(crate::ui::components::tooltip::tooltip_label(
                t.clone(),
                "Connect to Remote",
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(popout(move || {
                #[allow(unused_mut)]
                let mut menu = Menu::new("").entry(
                    MenuItem::new("Connect to SSH Host").action(move || {
                        workbench_command
                            .send(LapceWorkbenchCommand::ConnectSshHost);
                    }),
                );
                if !is_local
                    && proxy_status.get_untracked().is_some_and(|p| {
                        matches!(p, ProxyStatus::Connecting | ProxyStatus::Connected)
                    })
                {
                    menu = menu.entry(MenuItem::new("Disconnect remote").action(
                        move || {
                            workbench_command
                                .send(LapceWorkbenchCommand::DisconnectRemote);
                        },
                    ));
                }
                #[cfg(windows)]
                {
                    menu = menu.entry(MenuItem::new("Connect to WSL Host").action(
                        move || {
                            workbench_command
                                .send(LapceWorkbenchCommand::ConnectWslHost);
                        },
                    ));
                }
                menu
            }))
            .child(lapce_icon(
                &config.ui_svg(LapceIcons::REMOTE),
                Some(remote_icon_color),
                remote_size,
            ));

        div()
            .flex()
            .h_full()
            .flex_basis(px(0.))
            .flex_grow(1.)
            .items_center()
            // traffic lights
            .when(is_macos && frame.num_window_tabs <= 1, |d| {
                d.child(
                    drag_window_area("title-traffic-lights")
                        .flex_none()
                        .w(sz(75.)),
                )
            })
            .when(!is_macos, |d| {
                d.child(div().mx(sz(10.)).child(lapce_icon(
                    &config.ui_svg(LapceIcons::LOGO),
                    Some(t.c(LapceColor::LAPCE_ICON_ACTIVE)),
                    sz(16.),
                )))
                .child(
                    div()
                        .id("title-menu")
                        .ml(sz(4.))
                        .mr(sz(6.))
                        .on_click(popout(move || {
                            window_menu(lapce_command, workbench_command)
                        }))
                        .child(not_clickable_icon(
                            "title-menu-icon",
                            t,
                            LapceIcons::MENU,
                            false,
                            false,
                            "Menu",
                        )),
                )
            })
            .child(remote)
            .child(drag_window_area("title-drag-left"))
            .into_any_element()
    }

    fn middle(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let workspace = self.tab.workspace.clone();
        let workbench_command = self.tab.common.workbench_command;
        let config = &frame.config;
        let has_folder = workspace.path.is_some();
        let label = workspace
            .display()
            .unwrap_or_else(|| "Open Folder".to_string());

        let search_box = div()
            .id("title-search")
            .debug_selector(|| "title-search".into())
            .flex()
            .flex_basis(px(0.))
            .flex_grow(10.)
            .min_w(sz(200.))
            .max_w(sz(500.))
            .h(sz(26.))
            .justify_center()
            .items_center()
            .border_1()
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .rounded(sz(6.))
            .bg(t.c(LapceColor::EDITOR_BACKGROUND))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                if has_folder {
                    workbench_command
                        .send(LapceWorkbenchCommand::PaletteHelpAndFile);
                } else {
                    workbench_command.send(LapceWorkbenchCommand::PaletteWorkspace);
                }
            })
            .child(lapce_icon(
                &config.ui_svg(LapceIcons::SEARCH),
                Some(t.c(LapceColor::LAPCE_ICON_ACTIVE)),
                t.icon_size(),
            ))
            .child(div().pl(sz(10.)).pr(sz(5.)).child(label))
            .child(
                div()
                    .id("title-open-folder")
                    .debug_selector(|| "title-open-folder".into())
                    .on_click(popout(move || {
                        Menu::new("")
                            .entry(MenuItem::new("Open Folder").action(move || {
                                workbench_command
                                    .send(LapceWorkbenchCommand::OpenFolder);
                            }))
                            .entry(MenuItem::new("Open Recent Workspace").action(
                                move || {
                                    workbench_command.send(
                                        LapceWorkbenchCommand::PaletteWorkspace,
                                    );
                                },
                            ))
                    }))
                    .child(not_clickable_icon(
                        "title-open-folder-icon",
                        t,
                        LapceIcons::PALETTE_MENU,
                        false,
                        false,
                        "Open Folder / Recent Workspace",
                    )),
            );

        div()
            .flex()
            .h_full()
            .flex_basis(px(0.))
            .flex_grow(2.)
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .h_full()
                    .flex_basis(px(0.))
                    .flex_grow(1.)
                    .items_center()
                    .justify_end()
                    .child(drag_window_area("title-drag-middle-left"))
                    .child(
                        div()
                            .mx(sz(6.))
                            .debug_selector(|| "title-jump-backward".into())
                            .child(clickable_icon(
                                "title-jump-backward",
                                t,
                                LapceIcons::LOCATION_BACKWARD,
                                move |_, _| {
                                    workbench_command.send(
                                        LapceWorkbenchCommand::JumpLocationBackward,
                                    )
                                },
                                false,
                                !frame.can_jump_backward,
                                "Jump Backward",
                            )),
                    )
                    .child(
                        div()
                            .mr(sz(6.))
                            .debug_selector(|| "title-jump-forward".into())
                            .child(clickable_icon(
                                "title-jump-forward",
                                t,
                                LapceIcons::LOCATION_FORWARD,
                                move |_, _| {
                                    workbench_command.send(
                                        LapceWorkbenchCommand::JumpLocationForward,
                                    )
                                },
                                false,
                                !frame.can_jump_forward,
                                "Jump Forward",
                            )),
                    ),
            )
            .child(search_box)
            .child(
                div()
                    .flex()
                    .h_full()
                    .flex_basis(px(0.))
                    .flex_grow(1.)
                    .items_center()
                    .justify_start()
                    .child(
                        div()
                            .mx(sz(6.))
                            .debug_selector(|| "title-run".into())
                            .child(clickable_icon(
                                "title-run",
                                t,
                                LapceIcons::START,
                                move |_, _| {
                                    workbench_command.send(
                                        LapceWorkbenchCommand::PaletteRunAndDebug,
                                    )
                                },
                                false,
                                false,
                                "Run and Debug",
                            )),
                    )
                    .child(drag_window_area("title-drag-middle-right")),
            )
            .into_any_element()
    }

    fn right(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let workbench_command = self.tab.common.workbench_command;
        let window_command = self.tab.common.window_common.window_command;
        let (latest_version, update_in_progress) =
            (frame.latest_version.clone(), frame.update_in_progress);
        let has_update = latest_version.is_some();

        let settings = div()
            .id("title-settings")
            .debug_selector(|| "title-settings".into())
            .relative()
            .mx(sz(6.))
            .on_click(popout(move || {
                Menu::new("")
                    .entry(MenuItem::new("Command Palette").action(move || {
                        workbench_command.send(LapceWorkbenchCommand::PaletteCommand)
                    }))
                    .separator()
                    .entry(MenuItem::new("Open Settings").action(move || {
                        workbench_command.send(LapceWorkbenchCommand::OpenSettings)
                    }))
                    .entry(MenuItem::new("Open Keyboard Shortcuts").action(
                        move || {
                            workbench_command
                                .send(LapceWorkbenchCommand::OpenKeyboardShortcuts)
                        },
                    ))
                    .entry(MenuItem::new("Open Theme Color Settings").action(
                        move || {
                            workbench_command
                                .send(LapceWorkbenchCommand::OpenThemeColorSettings)
                        },
                    ))
                    .separator()
                    .entry(if let Some(v) = latest_version.clone() {
                        if update_in_progress {
                            MenuItem::new(format!("Update in progress ({v})"))
                                .enabled(false)
                        } else {
                            MenuItem::new(format!("Restart to update ({v})")).action(
                                move || {
                                    workbench_command
                                        .send(LapceWorkbenchCommand::RestartToUpdate)
                                },
                            )
                        }
                    } else {
                        MenuItem::new("No update available").enabled(false)
                    })
                    .separator()
                    .entry(MenuItem::new("About Lapce").action(move || {
                        workbench_command.send(LapceWorkbenchCommand::ShowAbout)
                    }))
            }))
            .child(not_clickable_icon(
                "title-settings-icon",
                t,
                LapceIcons::SETTINGS,
                false,
                false,
                "Settings",
            ))
            // the update badge
            .when(has_update, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .justify_end()
                        .items_end()
                        .child(
                            div()
                                .debug_selector(|| "title-update-badge".into())
                                .text_size(sz(10.))
                                .text_color(t.c(LapceColor::EDITOR_BACKGROUND))
                                .rounded_full()
                                .ml(sz(5.))
                                .mt(sz(10.))
                                .bg(t.c(LapceColor::EDITOR_CARET))
                                .child("1"),
                        ),
                )
            });

        div()
            .flex()
            .h_full()
            .flex_basis(px(0.))
            .flex_grow(1.)
            .items_center()
            .justify_end()
            .child(drag_window_area("title-drag-right"))
            .child(settings)
            .children(window_controls(
                t,
                window_command,
                true,
                frame.num_window_tabs,
                frame.window_maximized,
                &frame.config,
            ))
            .into_any_element()
    }
}

/// Upstream `window_controls_view`; `None` where it is hidden (macOS, no custom titlebar, or the
/// title bar while the workspace tab header carries them).
pub fn window_controls(
    t: &Theme,
    window_command: crate::listener::Listener<WindowCommand>,
    is_title: bool,
    num_window_tabs: usize,
    window_maximized: bool,
    config: &LapceConfig,
) -> Option<AnyElement> {
    if cfg!(target_os = "macos")
        || !config.core.custom_titlebar
        || (is_title && num_window_tabs > 1)
    {
        return None;
    }
    Some(
        div()
            .flex()
            .items_center()
            .child(div().mr(sz(16.)).ml(sz(10.)).child(clickable_icon(
                "window-minimize",
                t,
                LapceIcons::WINDOW_MINIMIZE,
                |window, _| window.minimize_window(),
                false,
                false,
                "Minimize",
            )))
            .child(div().mr(sz(16.)).child(clickable_icon(
                "window-maximize",
                t,
                if window_maximized {
                    LapceIcons::WINDOW_RESTORE
                } else {
                    LapceIcons::WINDOW_MAXIMIZE
                },
                |window, _| window.zoom_window(),
                false,
                false,
                "Maximize",
            )))
            .child(div().mr(sz(6.)).child(clickable_icon(
                "window-close",
                t,
                LapceIcons::WINDOW_CLOSE,
                move |_, _| window_command.send(WindowCommand::CloseWindow),
                false,
                false,
                "Close Window",
            )))
            .into_any_element(),
    )
}

/// Upstream's "Drag Resize Areas" (Linux/Windows with `custom_titlebar`): 4px edges and corners
/// that start an OS resize.
pub fn resize_areas(config: &LapceConfig) -> Option<AnyElement> {
    if cfg!(target_os = "macos") || !config.core.custom_titlebar {
        return None;
    }
    let edge = |id: &'static str, e: ResizeEdge| {
        let d = div().id(id).absolute().on_mouse_down(
            MouseButton::Left,
            move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(e);
            },
        );
        let w = sz(4.);
        match e {
            ResizeEdge::Top => d.top_0().left_0().w_full().h(w).cursor_ns_resize(),
            ResizeEdge::Bottom => {
                d.bottom_0().left_0().w_full().h(w).cursor_ns_resize()
            }
            ResizeEdge::Left => d.top_0().left_0().h_full().w(w).cursor_ew_resize(),
            ResizeEdge::Right => {
                d.top_0().right_0().h_full().w(w).cursor_ew_resize()
            }
            ResizeEdge::TopLeft => d.top_0().left_0().size(w).cursor_nwse_resize(),
            ResizeEdge::TopRight => d.top_0().right_0().size(w).cursor_nesw_resize(),
            ResizeEdge::BottomLeft => {
                d.bottom_0().left_0().size(w).cursor_nesw_resize()
            }
            ResizeEdge::BottomRight => {
                d.bottom_0().right_0().size(w).cursor_nwse_resize()
            }
        }
    };
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(edge("resize-top", ResizeEdge::Top))
            .child(edge("resize-bottom", ResizeEdge::Bottom))
            .child(edge("resize-left", ResizeEdge::Left))
            .child(edge("resize-right", ResizeEdge::Right))
            .child(edge("resize-top-left", ResizeEdge::TopLeft))
            .child(edge("resize-top-right", ResizeEdge::TopRight))
            .child(edge("resize-bottom-left", ResizeEdge::BottomLeft))
            .child(edge("resize-bottom-right", ResizeEdge::BottomRight))
            .into_any_element(),
    )
}

impl Render for TitleView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let tab = self.tab.clone();
            self.tracker.track(move || read_frame(&tab))
        };
        let theme = Theme(frame.config.clone());
        let t = &theme;
        // upstream `on_resize` → `title_height`
        let height = TITLE_HEIGHT as f64;
        if self.tab.title_height.get_untracked() != height {
            self.tab.title_height.set(height);
        }
        div()
            .id("title")
            .debug_selector(|| "title".into())
            .flex()
            .flex_none()
            .w_full()
            .h(sz(TITLE_HEIGHT))
            .items_center()
            .bg(t.c(LapceColor::PANEL_BACKGROUND))
            .border_b_1()
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .child(self.left(&frame, t))
            .child(self.middle(&frame, t))
            .child(self.right(&frame, t))
    }
}
