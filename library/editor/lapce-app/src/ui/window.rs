//! One top-level window: GPUI counterpart of Lapce's `app_view` + `window` + `window_tab`
//! views (lapce-app/src/app.rs), over Lapce's own `WindowData` / `WindowTabData`.
//!
//! - **Data:** `WindowData::new` (verbatim) builds the window tabs. Each tab has the proxy,
//!   `MainSplitData`, palette, panels and keymaps. Files from the command line open through
//!   `InternalCommand::GoToLocation`, as in `app_view`.
//! - **Events (as in `app_view`):** key-down and pointer-down at the root go to
//!   `WindowData::key_down`, which routes by `Focus` to the editor, palette, panel and so on.
//!   Window size, focus and close update `common.size` and send `AppCommand`s. Dropped
//!   folders open new windows; dropped files open in the active tab.
//! - **Rendering:** a `ViewTracker` re-renders when any signal read in `render` changes (D21).
//!   This step shows the active editor tab: tab header, the editor (`EditorView` over the real
//!   `EditorData`), the status line and the alert. Splits, panels, palette and popups are their
//!   phases' views (6.x–9.x).

use std::{collections::HashMap, rc::Rc, sync::Arc};

use floem::{
    ViewId,
    reactive::{
        SignalGet, SignalTrack, SignalUpdate, SignalWith, ViewTracker,
        create_rw_signal,
    },
    window::WindowId,
};
use gpui::{
    AnyElement, App, Context, Entity, ExternalPaths, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, MouseDownEvent, Render, Subscription, Window, canvas, div,
    prelude::*, px,
};
use lapce_rpc::file::PathObject;

use crate::{
    app::AppCommand,
    command::InternalCommand,
    config::{LapceConfig, color::LapceColor},
    editor::location::{EditorLocation, EditorPosition},
    editor_tab::EditorTabChild,
    keypress::KeyPressData,
    panel::position::PanelContainerPosition,
    ui::{
        alert, app::AppState, color, menu::RunLapceCommand, palette::PaletteView,
        panel::PanelContainerView, popups::Popups, snapshot::Snapshot,
        split::SplitView, status::StatusView, theme, title::TitleView,
    },
    window::{WindowData, WindowInfo},
    window_tab::{Focus, WindowTabData},
};

pub struct LapceWindow {
    pub data: WindowData,
    pub focus_handle: FocusHandle,
    /// One GPUI editor view per Lapce editor shown (keyed by `EditorId`).
    /// The main split's root view per window tab (`Rc` pointer of the tab).
    roots: HashMap<usize, Entity<SplitView>>,
    /// The status bar per window tab (same key).
    statuses: HashMap<usize, Entity<StatusView>>,
    /// The left / bottom / right panel containers per window tab (same key).
    panels: HashMap<usize, [Entity<PanelContainerView>; 3]>,
    /// The title bar per window tab (same key).
    titles: HashMap<usize, Entity<TitleView>>,
    /// The palette layer per window tab (same key).
    palettes: HashMap<usize, Entity<PaletteView>>,
    /// Completion / hover / code action / rename layers per window tab (same key).
    popups: HashMap<usize, Popups>,
    tracker: ViewTracker,
    snapshot: Snapshot,
    _subs: Vec<Subscription>,
}

impl LapceWindow {
    /// Lapce `AppData::app_view` (data part).
    pub fn new(
        info: WindowInfo,
        files: Vec<PathObject>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let app = AppState::app(cx);
        let window_id = WindowId::from(window.window_handle().window_id());
        let app_view_id = create_rw_signal(ViewId::new());
        let window_data = WindowData::new(
            window_id,
            app_view_id,
            info,
            app.window_scale,
            app.latest_release.read_only(),
            app.plugin_paths.clone(),
            app.app_command,
        );

        {
            let cur_window_tab = window_data.active.get_untracked();
            let (_, window_tab) =
                &window_data.window_tabs.get_untracked()[cur_window_tab];
            for file in files {
                let position = file.linecol.map(|pos| {
                    EditorPosition::Position(lsp_types::Position {
                        line: pos.line.saturating_sub(1) as u32,
                        character: pos.column.saturating_sub(1) as u32,
                    })
                });

                window_tab.run_internal_command(InternalCommand::GoToLocation {
                    location: EditorLocation {
                        path: file.path.clone(),
                        position,
                        scroll_offset: None,
                        // Create a new editor for the file, so we don't change any current unconfirmed
                        // editor
                        ignore_unconfirmed: true,
                        same_editor_tab: false,
                    },
                });
            }
        }

        app.windows.update(|windows| {
            windows.insert(window_id, window_data.clone());
        });

        let focus_handle = cx.focus_handle();
        // Floem view ids Lapce focuses/repaints (`app_view_id`, each tab's `common.view_id`) are
        // this root view.
        let bind = |id: ViewId| {
            id.bind(
                cx.entity_id(),
                Some((window.window_handle(), focus_handle.clone())),
            )
        };
        bind(app_view_id.get_untracked());
        for (_, tab) in window_data.window_tabs.get_untracked() {
            bind(tab.common.view_id.get_untracked());
        }

        let app_command = window_data.app_command;
        let subs = vec![
            // Floem `WindowGotFocus`
            cx.observe_window_activation(window, move |_, window, _| {
                if window.is_window_active() {
                    app_command.send(AppCommand::WindowGotFocus(window_id));
                }
            }),
            // Floem `WindowMoved` → `position` (saved by `LapceDb::insert_window` for the next
            // launch); GPUI reports moves and resizes as bounds changes
            cx.observe_window_bounds(window, |this: &mut Self, window, _| {
                let origin = window.bounds().origin;
                let pos = floem::kurbo::Point::new(
                    f32::from(origin.x) as f64,
                    f32::from(origin.y) as f64,
                );
                if this.data.position.get_untracked() != pos {
                    this.data.position.set(pos);
                }
            }),
        ];
        // Floem `WindowClosed`
        cx.on_release(move |_, _| {
            app_command.send(AppCommand::WindowClosed(window_id));
        })
        .detach();

        Self {
            data: window_data,
            focus_handle,
            roots: HashMap::new(),
            statuses: HashMap::new(),
            panels: HashMap::new(),
            titles: HashMap::new(),
            palettes: HashMap::new(),
            popups: HashMap::new(),
            tracker: ViewTracker::new(cx),
            snapshot: Snapshot::from_env(),
            _subs: subs,
        }
    }

    /// The active window tab's status bar, once rendered.
    pub fn status_bar(&self) -> Option<Entity<StatusView>> {
        let tab = self.active_tab()?;
        self.statuses.get(&(Rc::as_ptr(&tab) as usize)).cloned()
    }

    /// The active window tab (Lapce `WindowData::active_window_tab`).
    pub fn active_tab(&self) -> Option<Rc<WindowTabData>> {
        self.data.active_window_tab()
    }

    /// Floem `DroppedFile` (`app_view`): a folder opens in a new window, a file in the active
    /// window tab. GPUI drops all paths at once; each is handled like one upstream event.
    fn drop_paths(&self, paths: &ExternalPaths) {
        for path in paths.paths() {
            if path.is_dir() {
                self.data.app_command.send(AppCommand::NewWindow {
                    folder: Some(path.clone()),
                });
            } else if let Some(win_tab_data) = self.data.active_window_tab() {
                win_tab_data.common.internal_command.send(
                    InternalCommand::GoToLocation {
                        location: EditorLocation {
                            path: path.clone(),
                            position: None,
                            scroll_offset: None,
                            ignore_unconfirmed: false,
                            same_editor_tab: false,
                        },
                    },
                )
            }
        }
    }

    /// A `RunLapceCommand` action (menus, D13): Lapce's registry → `run_lapce_command`.
    fn run_menu_command(&mut self, a: &RunLapceCommand, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else { return };
        let cmd = tab
            .common
            .keypress
            .with_untracked(|k| k.commands.get(&a.command).cloned());
        match cmd {
            Some(mut cmd) => {
                cmd.data = a.data.clone();
                crate::clipboard::with_clipboard(cx, |_| tab.run_lapce_command(cmd));
            }
            None => tracing::error!("unknown command `{}`", a.command),
        }
    }

    /// The root `SplitView` of a window tab's main split (Lapce `main_split` view).
    fn root_split(
        &mut self,
        tab: &Rc<WindowTabData>,
        cx: &mut Context<Self>,
    ) -> Option<Entity<SplitView>> {
        let key = Rc::as_ptr(tab) as usize;
        if let Some(v) = self.roots.get(&key) {
            return Some(v.clone());
        }
        let root = tab.main_split.root_split;
        let split = tab
            .main_split
            .splits
            .with_untracked(|splits| splits.get(&root).copied())?;
        let view = cx.new(|cx| SplitView::new(tab.clone(), split, cx));
        self.roots.insert(key, view.clone());
        Some(view)
    }

    /// Lapce `workbench`: left container | (main split over the bottom container) | right
    /// container. Writes `main_split.width` and `common.workbench_size` like its `on_resize`s.
    fn workbench(
        &mut self,
        tab: &Rc<WindowTabData>,
        main_split: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = Rc::as_ptr(tab) as usize;
        let [left, bottom, right] = self
            .panels
            .entry(key)
            .or_insert_with(|| {
                [
                    PanelContainerPosition::Left,
                    PanelContainerPosition::Bottom,
                    PanelContainerPosition::Right,
                ]
                .map(|p| cx.new(|cx| PanelContainerView::new(tab.clone(), p, cx)))
            })
            .clone();
        let scale = |window: &Window| f32::from(window.rem_size()) as f64 / 16.0;
        let main_split_width = tab.main_split.width;
        let workbench_size = tab.common.workbench_size;
        let measure_width = canvas(
            move |bounds, window, _| {
                let width = f32::from(bounds.size.width) as f64 / scale(window);
                if main_split_width.get_untracked() != width {
                    main_split_width.set(width);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let measure_size = canvas(
            move |bounds, window, _| {
                let s = scale(window);
                let size = floem::kurbo::Size::new(
                    f32::from(bounds.size.width) as f64 / s,
                    f32::from(bounds.size.height) as f64 / s,
                );
                if size != workbench_size.get_untracked() {
                    workbench_size.set(size);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(measure_size)
            .child(left)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(measure_width)
                    .child(main_split)
                    .child(bottom),
            )
            .child(right)
            // upstream `window_message_view`, the workbench's last child
            .children(crate::ui::messages::window_message_view(
                tab,
                &tab.common.config.get_untracked(),
            ))
            .into_any_element()
    }

    fn status_view(
        &mut self,
        tab: &Rc<WindowTabData>,
        cx: &mut Context<Self>,
    ) -> Entity<StatusView> {
        let key = Rc::as_ptr(tab) as usize;
        self.statuses
            .entry(key)
            .or_insert_with(|| cx.new(|cx| StatusView::new(tab.clone(), cx)))
            .clone()
    }
}

impl Focusable for LapceWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// What one frame shows, read inside the tracker (every signal here re-renders on change).
struct Frame {
    tab: Rc<WindowTabData>,
    config: Arc<LapceConfig>,
    scale: f64,
    /// The root split has no children: Lapce's empty editor area.
    empty: bool,
    /// The active editor tab's active child is an editor.
    has_active_editor: bool,
    focus: Focus,
}

fn read_frame(data: &WindowData) -> Option<Frame> {
    let active = data.active.get();
    let tab = data
        .window_tabs
        .with(|tabs| tabs.get(active).or_else(|| tabs.last()).cloned())
        .map(|(_, t)| t)?;
    let config = tab.common.config.get();
    let scale = data.window_scale.get();
    let editor_tab = tab.main_split.active_editor_tab.get().and_then(|id| {
        tab.main_split
            .editor_tabs
            .with(|tabs| tabs.get(&id).copied())
    });
    let (children, active) = editor_tab
        .map(|t| {
            t.with(|t| {
                (
                    t.children.iter().map(|(_, _, c)| c.clone()).collect(),
                    t.active,
                )
            })
        })
        .unwrap_or_default();
    let children: Vec<EditorTabChild> = children;
    let root = tab.main_split.root_split;
    let empty = tab
        .main_split
        .splits
        .with(|splits| splits.get(&root).copied())
        .is_none_or(|s| s.with(|s| s.children.is_empty()));
    let has_active_editor =
        matches!(children.get(active), Some(EditorTabChild::Editor(_)));
    // the editors map: an editor appearing/disappearing changes what is shown
    tab.main_split.editors.0.track();
    let focus = tab.common.focus.get();
    alert::track(&tab.alert_data);
    // the About popup and the window messages (rendered from these, untracked)
    tab.about_data.visible.track();
    tab.messages.track();
    Some(Frame {
        tab,
        config,
        scale,
        empty,
        has_active_editor,
        focus,
    })
}

impl Render for LapceWindow {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.snapshot.tick(window, cx);
        // everything shown is read in ONE tracked pass (`track` replaces earlier dependencies)
        let data = self.data.clone();
        let Some(frame) = self.tracker.track(move || read_frame(&data)) else {
            return div().into_any_element();
        };
        theme::apply_ui_scale(frame.scale, window);

        // Floem `WindowResized` → `common.size`
        let vp = window.viewport_size();
        let size = floem::kurbo::Size::new(
            f32::from(vp.width) as f64,
            f32::from(vp.height) as f64,
        );
        if self.data.common.size.get_untracked() != size {
            self.data.common.size.set(size);
        }

        let tab = frame.tab.clone();
        let config = frame.config.clone();
        let c = |name| color(&config, name);
        let theme = theme::Theme(config.clone());

        // Keyboard focus follows Lapce's `Focus`: the active editor tab focuses its editor
        // (`EditorTabView`) when the workbench has focus; otherwise the root holds it.
        if !(frame.focus == Focus::Workbench && frame.has_active_editor)
            && !self.focus_handle.contains_focused(window, cx)
        {
            window.focus(&self.focus_handle, cx);
        }

        let content: AnyElement = if frame.empty {
            empty_editor_area(&tab, &config)
        } else {
            match self.root_split(&tab, cx) {
                // Lapce `main_split`: width_full, flex_grow 1, flex_basis 0
                Some(root) => div()
                    .w_full()
                    .flex_grow(1.)
                    .flex_basis(px(0.))
                    .min_h_0()
                    .border_color(c(LapceColor::LAPCE_BORDER))
                    .bg(c(LapceColor::EDITOR_BACKGROUND))
                    .child(root)
                    .into_any_element(),
                None => empty_editor_area(&tab, &config),
            }
        };
        let status = self.status_view(&tab, cx);
        let title = {
            let key = Rc::as_ptr(&tab) as usize;
            self.titles
                .entry(key)
                .or_insert_with(|| cx.new(|cx| TitleView::new(tab.clone(), cx)))
                .clone()
        };
        // per-tab views of closed workspace tabs go away
        let live = crate::ui::workspace_tabs::live_tab_keys(&self.data);
        self.roots.retain(|k, _| live.contains(k));
        self.statuses.retain(|k, _| live.contains(k));
        self.panels.retain(|k, _| live.contains(k));
        self.titles.retain(|k, _| live.contains(k));
        self.palettes.retain(|k, _| live.contains(k));
        self.popups.retain(|k, _| live.contains(k));
        // Lapce `window(..).window_title(..)`
        window
            .set_window_title(&crate::ui::workspace_tabs::window_title(&self.data));
        let tab_header = crate::ui::workspace_tabs::header(
            &self.data,
            f32::from(window.viewport_size().width) as f64 / frame.scale,
            &theme,
        );
        let content = self.workbench(&tab, content, cx);
        // Lapce `window_tab`: the base layer (title, workbench, status) with its `on_resize` /
        // `on_move` (`layout_rect`, `window_origin`), and the overlay layers on top
        let palette = {
            let key = Rc::as_ptr(&tab) as usize;
            self.palettes
                .entry(key)
                .or_insert_with(|| cx.new(|cx| PaletteView::new(tab.clone(), cx)))
                .clone()
        };
        let popup_layers = {
            let key = Rc::as_ptr(&tab) as usize;
            if !self.popups.contains_key(&key) {
                let popups = Popups::new(&tab, cx);
                self.popups.insert(key, popups);
            }
            self.popups[&key].layers()
        };
        let window_tab_layer = {
            let (layout_rect, window_origin) =
                (tab.layout_rect, tab.common.window_origin);
            let measure = canvas(
                move |bounds, window, _| {
                    let s = f32::from(window.rem_size()) as f64 / 16.0;
                    let origin = floem::kurbo::Point::new(
                        f32::from(bounds.origin.x) as f64 / s,
                        f32::from(bounds.origin.y) as f64 / s,
                    );
                    let rect = floem::kurbo::Rect::from_origin_size(
                        floem::kurbo::Point::ZERO,
                        (
                            f32::from(bounds.size.width) as f64 / s,
                            f32::from(bounds.size.height) as f64 / s,
                        ),
                    );
                    if layout_rect.get_untracked() != rect {
                        layout_rect.set(rect);
                    }
                    if window_origin.get_untracked() != origin {
                        window_origin.set(origin);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full();
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(measure)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .size_full()
                        .child(title)
                        .child(content)
                        .child(status),
                )
                .children(popup_layers)
                .child(palette)
                .children(crate::ui::about::about_popup(&tab, &config))
                .children(alert::alert_box(&tab.alert_data, &config))
        };
        // Floem's window events kept `window_maximized` current
        let maximized = window.is_maximized();
        let window_maximized = self.data.common.window_maximized;
        if window_maximized.get_untracked() != maximized {
            window_maximized.set(maximized);
        }

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(c(LapceColor::EDITOR_BACKGROUND))
            .text_color(c(LapceColor::EDITOR_FOREGROUND))
            .font_family(theme.ui_font_family())
            .text_size(theme.font_size())
            .track_focus(&self.focus_handle)
            // Lapce `app_view`: KeyDown → `window_data.key_down`
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let data = this.data.clone();
                // A text input with keyboard focus consumes text keys itself (upstream its
                // `receive_char` ran before the key bubbled): don't route them to the workbench.
                if data.active_window_tab().is_some_and(|t| {
                    t.common.keyboard_focus.get_untracked().is_some()
                }) && crate::ui::text_input::is_text_key(e)
                {
                    return;
                }
                let handled =
                    crate::clipboard::with_clipboard(cx, |_| data.key_down(e));
                if handled {
                    cx.stop_propagation();
                }
            }))
            // Lapce `app_view`: PointerDown also goes through the keymap engine
            .on_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                let data = this.data.clone();
                crate::clipboard::with_clipboard(cx, |_| data.key_down(e));
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, _| {
                this.drop_paths(paths)
            }))
            .on_action(cx.listener(|this, a: &RunLapceCommand, _, cx| {
                this.run_menu_command(a, cx)
            }))
            .on_action(|a: &crate::ui::menu::RunMenuClosure, window, cx| {
                crate::ui::menu::MenuClosures::run(a.id, window, cx)
            })
            .children(tab_header)
            .child(window_tab_layer)
            .children(crate::ui::title::resize_areas(&config))
            .into_any_element()
    }
}

/// Lapce shows the empty editor area when no editor tab is open.
fn empty_editor_area(tab: &WindowTabData, config: &LapceConfig) -> AnyElement {
    let c = |name| color(config, name);
    let workspace = tab
        .workspace
        .path
        .as_ref()
        .map_or("No folder open".to_string(), |p| p.display().to_string());
    div()
        .flex_grow(1.)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .text_color(c(LapceColor::EDITOR_DIM))
        .child(workspace)
        .child("Open a file: lapce-app <path>")
        .into_any_element()
}

/// Keymaps for a standalone `EditorView` (tests): the active tab's.
pub fn keypress_of(tab: &WindowTabData) -> Rc<KeyPressData> {
    Rc::new(tab.common.keypress.get_untracked())
}
