//! One editor tab (a leaf of the main split): GPUI counterpart of Lapce's `editor_tab`,
//! `editor_tab_header` and `editor_tab_content` (lapce-app/src/app.rs, Phase 6.4/6.5).
//!
//! - Header (Lapce `editor_tab_header`): Previous/Next Tab buttons, a horizontally scrolling tab
//!   strip (the active tab is scrolled into view), Split Horizontally and Close All. Each tab has
//!   its `view_info` icon and name (italic while unconfirmed, path tooltip) and a close button
//!   (unsaved dot until hovered) placed by `ui.tab-close-button`; the active tab's underline is
//!   `LAPCE_TAB_ACTIVE_UNDERLINE` when this editor tab has focus, else the inactive color.
//!   Primary press activates, middle press closes, right-click opens `tab_secondary_click`,
//!   double-click confirms a preview tab.
//! - Drag and drop (6.4): a tab can be dropped on either half of any tab (`move_editor_tab_child`,
//!   3px indicator), or on another editor tab's content: its outer quarters split in that
//!   direction (`move_editor_tab_child_to_new_split`), the middle moves the tab after the active
//!   one. The target region is shaded with `EDITOR_DRAG_DROP_BACKGROUND` (upstream
//!   `DragOverPosition`).
//! - Content: the active child. An editor is Lapce's `editor_container_view`: gutter and editor
//!   (`GutterView` + `EditorView` over the real `EditorData`).
//! - Pointer-down anywhere: `Focus::Workbench` + `InternalCommand::FocusEditorTab` (as upstream).
//! - Keyboard focus follows Lapce's state: when this is the active editor tab and the workbench
//!   has focus, its active editor view is focused (it owns the IME input handler).
//! - Cleanup as Floem's `on_cleanup`: editors that left this tab cancel completion and, when
//!   they no longer exist, dispose their scope (and an orphaned scratch doc's).

use std::{collections::HashMap, rc::Rc, sync::Arc};

use floem::{
    reactive::{
        Memo, RwSignal, Scope, SignalGet, SignalTrack, SignalUpdate, SignalWith,
        ViewTracker, with_scope,
    },
    views::editor::id::EditorId,
};
use gpui::{
    AnyElement, Context, DragMoveEvent, Entity, IntoElement, MouseButton, Render,
    ScrollHandle, Window, div, prelude::*, px, relative,
};

use crate::{
    command::{InternalCommand, LapceWorkbenchCommand},
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    doc::DocContent,
    editor_tab::{EditorTabChild, EditorTabChildViewInfo, EditorTabData},
    id::{DiffEditorId, EditorTabId},
    main_split::{SplitDirection, SplitMoveDirection},
    ui::{
        breadcrumbs::BreadcrumbsView,
        color,
        components::{
            button::clickable_icon, icon::lapce_icon, tooltip::tooltip_label,
        },
        diff_editor::DiffEditorView,
        editor_view::EditorView,
        find::FindView,
        gutter::GutterView,
        theme::{Theme, sz},
    },
    window_tab::{Focus, WindowTabData},
};

/// An editor child's views: Lapce `editor_container_view` (gutter, content, find view).
#[derive(Clone)]
struct HostedEditor {
    breadcrumbs: Entity<BreadcrumbsView>,
    view: Entity<EditorView>,
    gutter: Entity<GutterView>,
    find: Entity<FindView>,
}

struct TabInfo {
    scope: Scope,
    info: Memo<EditorTabChildViewInfo>,
}

/// What a tab label shows (from `EditorTabChildViewInfo`).
#[derive(Clone)]
struct TabLabel {
    icon: String,
    color: Option<floem::peniko::Color>,
    name: String,
    path: Option<std::path::PathBuf>,
    is_pristine: bool,
    confirmed: Option<RwSignal<bool>>,
}

/// An editor tab child being dragged (upstream `dragging: (index, editor_tab_id)`).
#[derive(Clone)]
pub struct DraggedTabChild {
    pub editor_tab_id: EditorTabId,
    pub index: usize,
    name: String,
    theme: Theme,
}

impl Render for DraggedTabChild {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        // upstream `dragging_style`
        div()
            .px(sz(10.))
            .py(sz(4.))
            .border_1()
            .rounded(sz(6.))
            .bg(t.c(LapceColor::PANEL_BACKGROUND).opacity(0.7))
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .child(self.name.clone())
    }
}

/// Upstream `DragOverPosition` (where a tab dropped on the content goes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOverPosition {
    Top,
    Bottom,
    Left,
    Right,
    Middle,
}

impl DragOverPosition {
    /// Upstream `DragOver`: outer quarters split, the middle moves into this tab.
    fn at(x: f64, y: f64, width: f64, height: f64) -> Self {
        if x < width / 4.0 {
            DragOverPosition::Left
        } else if x > width * 3.0 / 4.0 {
            DragOverPosition::Right
        } else if y < height / 4.0 {
            DragOverPosition::Top
        } else if y > height * 3.0 / 4.0 {
            DragOverPosition::Bottom
        } else {
            DragOverPosition::Middle
        }
    }
}

pub struct EditorTabView {
    tab: Rc<WindowTabData>,
    editor_tab: RwSignal<EditorTabData>,
    editor_tab_id: EditorTabId,
    editors: HashMap<EditorId, HostedEditor>,
    diff_editors: HashMap<DiffEditorId, Entity<DiffEditorView>>,
    /// Plugin pages, settings, theme colors and keymap views, by child id (raw).
    child_views: HashMap<u64, gpui::AnyView>,
    tab_infos: HashMap<u64, TabInfo>,
    tracker: ViewTracker,
    /// The tab strip's horizontal scroll (upstream `scroll(..).ensure_visible(active)`).
    scroll: ScrollHandle,
    last_active: Option<usize>,
    /// The tab whose close button is hovered (upstream `hovered`).
    hovered_close: Option<u64>,
    /// Upstream `drag_over` for the content area.
    drag_over: Option<DragOverPosition>,
}

struct Frame {
    config: Arc<LapceConfig>,
    children: Vec<EditorTabChild>,
    active: usize,
    labels: Vec<Option<TabLabel>>,
    focus: Focus,
    is_active_tab: bool,
}

impl EditorTabView {
    pub fn new(
        tab: Rc<WindowTabData>,
        editor_tab: RwSignal<EditorTabData>,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor_tab_id = editor_tab.with_untracked(|t| t.editor_tab_id);
        Self {
            tab,
            editor_tab,
            editor_tab_id,
            editors: HashMap::new(),
            tab_infos: HashMap::new(),
            diff_editors: HashMap::new(),
            child_views: HashMap::new(),
            tracker: ViewTracker::new(cx),
            scroll: ScrollHandle::new(),
            last_active: None,
            hovered_close: None,
            drag_over: None,
        }
    }

    fn children_untracked(&self) -> Vec<EditorTabChild> {
        self.editor_tab
            .try_get_untracked()
            .map(|t| t.children.iter().map(|(_, _, c)| c.clone()).collect())
            .unwrap_or_default()
    }

    /// Label memos for current children (created untracked, before the tracked pass).
    fn ensure_tab_infos(&mut self) {
        let children = self.children_untracked();
        let ids: Vec<u64> = children.iter().map(|c| c.id()).collect();
        self.tab_infos.retain(|id, t| {
            let keep = ids.contains(id);
            if !keep {
                t.scope.dispose();
            }
            keep
        });
        let tab = self.tab.clone();
        for child in children {
            let id = child.id();
            if self.tab_infos.contains_key(&id) {
                continue;
            }
            let scope = tab.scope.create_child();
            let info = with_scope(scope, || {
                child.view_info(
                    tab.main_split.editors,
                    tab.main_split.diff_editors,
                    tab.plugin.clone(),
                    tab.common.config,
                )
            });
            self.tab_infos.insert(id, TabInfo { scope, info });
        }
    }

    fn editor_view(
        &mut self,
        editor_id: EditorId,
        cx: &mut Context<Self>,
    ) -> Option<HostedEditor> {
        if let Some(v) = self.editors.get(&editor_id) {
            return Some(v.clone());
        }
        let tab = self.tab.clone();
        let data = tab.main_split.editors.editor_untracked(editor_id)?;
        let keypress = Rc::new(tab.common.keypress.get_untracked());
        let view =
            cx.new(|cx| EditorView::for_data(data.clone(), keypress, &tab, cx));
        let find = cx.new(|cx| FindView::new(&data, &tab, cx));
        let breadcrumbs = cx
            .new(|cx| BreadcrumbsView::new(data.clone(), tab.workspace.clone(), cx));
        let gutter = cx.new(|cx| GutterView::new(data, tab.clone(), cx));
        let hosted = HostedEditor {
            breadcrumbs,
            view,
            gutter,
            find,
        };
        self.editors.insert(editor_id, hosted.clone());
        Some(hosted)
    }

    /// The diff editor child's view (created once per diff editor).
    fn diff_editor_view(
        &mut self,
        id: DiffEditorId,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DiffEditorView>> {
        if let Some(v) = self.diff_editors.get(&id) {
            return Some(v.clone());
        }
        let tab = self.tab.clone();
        let data = tab
            .main_split
            .diff_editors
            .with_untracked(|d| d.get(&id).cloned())?;
        let view = cx.new(|cx| DiffEditorView::new(data, tab, cx));
        self.diff_editors.insert(id, view.clone());
        Some(view)
    }

    /// Floem `editor_container_view`'s `on_cleanup` for editors no longer in this tab.
    /// The view of a plugin page / settings / theme colors / keymap child (created once per id).
    fn child_view(
        &mut self,
        child: &EditorTabChild,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyView> {
        let id = child.id();
        if let Some(v) = self.child_views.get(&id) {
            return Some(v.clone());
        }
        let tab = self.tab.clone();
        let view: gpui::AnyView = match child {
            EditorTabChild::Volt(_, volt) => {
                let volt = volt.clone();
                cx.new(|cx| crate::ui::plugins::VoltView::new(&tab, volt, cx))
                    .into()
            }
            EditorTabChild::Settings(_) => cx
                .new(|cx| crate::ui::settings::SettingsView::new(&tab, cx))
                .into(),
            EditorTabChild::ThemeColorSettings(_) => cx
                .new(|cx| crate::ui::settings::ThemeColorSettingsView::new(&tab, cx))
                .into(),
            EditorTabChild::Keymap(_) => cx
                .new(|cx| crate::ui::keymap::KeymapView::new(&tab, cx))
                .into(),
            _ => return None,
        };
        self.child_views.insert(id, view.clone());
        Some(view)
    }

    fn cleanup_editors(&mut self) {
        let children = self.children_untracked();
        let child_ids: Vec<u64> = children.iter().map(|c| c.id()).collect();
        self.child_views.retain(|id, _| child_ids.contains(id));
        // upstream: the diff editor view's `on_cleanup` disposes its scope once it's gone
        let tab = self.tab.clone();
        self.diff_editors.retain(|id, _| {
            if children.contains(&EditorTabChild::DiffEditor(*id)) {
                return true;
            }
            if let Some(d) = tab
                .main_split
                .diff_editors
                .with_untracked(|d| d.get(id).cloned())
            {
                if !tab
                    .main_split
                    .diff_editors
                    .with_untracked(|d| d.contains_key(id))
                {
                    d.scope.dispose();
                }
            }
            false
        });
        let tab = self.tab.clone();
        self.editors.retain(|id, _| {
            if children.contains(&EditorTabChild::Editor(*id)) {
                return true;
            }
            cleanup_editor(&tab, *id);
            false
        });
    }
}

/// Lapce `editor_container_view` `on_cleanup`, verbatim in substance.
fn cleanup_editor(tab: &WindowTabData, editor_id: EditorId) {
    let editors = tab.main_split.editors;
    let scratch_docs = tab.main_split.scratch_docs;
    let Some(editor) = editors.editor_untracked(editor_id) else {
        return;
    };
    editor.cancel_completion();
    editor.cancel_inline_completion();
    if editors.contains_untracked(editor_id) {
        // editor still exist, so it might be moved to a different editor tab
        return;
    }
    let doc = editor.doc();
    editor.scope.dispose();

    let scratch_doc_name =
        if let DocContent::Scratch { name, .. } = doc.content.get_untracked() {
            Some(name.to_string())
        } else {
            None
        };
    if let Some(name) = scratch_doc_name {
        if !scratch_docs
            .with_untracked(|scratch_docs| scratch_docs.contains_key(&name))
        {
            doc.scope.dispose();
        }
    }
}

impl Drop for EditorTabView {
    fn drop(&mut self) {
        for (_, t) in self.tab_infos.drain() {
            t.scope.dispose();
        }
        // Floem `editor_tab` on_cleanup: dispose the tab's scope once it's gone from the split
        let gone = !self
            .tab
            .main_split
            .editor_tabs
            .with_untracked(|t| t.contains_key(&self.editor_tab_id));
        if gone {
            if let Some(scope) = self.editor_tab.try_get_untracked().map(|t| t.scope)
            {
                scope.dispose();
            }
        }
    }
}

fn read_frame(
    tab: &WindowTabData,
    editor_tab: RwSignal<EditorTabData>,
    editor_tab_id: EditorTabId,
    infos: &HashMap<u64, Memo<EditorTabChildViewInfo>>,
) -> Option<Frame> {
    let config = tab.common.config.get();
    let (children, active) = editor_tab.try_with(|t| {
        t.map(|t| {
            (
                t.children
                    .iter()
                    .map(|(_, _, c)| c.clone())
                    .collect::<Vec<_>>(),
                t.active,
            )
        })
    })?;
    let labels = children
        .iter()
        .map(|c| {
            infos.get(&c.id()).map(|m| {
                m.with(|i| TabLabel {
                    icon: i.icon.clone(),
                    color: i.color,
                    name: i.name.clone(),
                    path: i.path.clone(),
                    is_pristine: i.is_pristine,
                    confirmed: i.confirmed,
                })
            })
        })
        .collect();
    tab.main_split.editors.0.track();
    let focus = tab.common.focus.get();
    let is_active_tab =
        tab.main_split.active_editor_tab.get() == Some(editor_tab_id);
    Some(Frame {
        config,
        children,
        active,
        labels,
        focus,
        is_active_tab,
    })
}

impl Render for EditorTabView {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_tab_infos();
        self.cleanup_editors();
        let (tab, editor_tab, editor_tab_id) =
            (self.tab.clone(), self.editor_tab, self.editor_tab_id);
        let infos: HashMap<u64, Memo<EditorTabChildViewInfo>> =
            self.tab_infos.iter().map(|(id, t)| (*id, t.info)).collect();
        let Some(frame) = self
            .tracker
            .track(move || read_frame(&tab, editor_tab, editor_tab_id, &infos))
        else {
            return div().into_any_element();
        };
        let config = frame.config.clone();
        let c = |name| color(&config, name);

        let active_child = frame.children.get(frame.active).cloned();
        let active_editor = match &active_child {
            Some(EditorTabChild::Editor(id)) => self.editor_view(*id, cx),
            _ => None,
        };
        let active_diff = match &active_child {
            Some(EditorTabChild::DiffEditor(id)) => self.diff_editor_view(*id, cx),
            _ => None,
        };
        // the editor view that should hold keyboard focus (a diff editor's `focus_right` side)
        let focus_view = match (&active_editor, &active_diff) {
            (Some(HostedEditor { view, .. }), _) => Some(view.clone()),
            (None, Some(diff)) => Some(diff.read(cx).focused_view()),
            _ => None,
        };

        if let (Some(view), Focus::Workbench, true) =
            (&focus_view, &frame.focus, frame.is_active_tab)
        {
            let h = view.read(cx).focus.clone();
            // a focused text input (find/replace, settings) keeps focus over the editor
            if !h.is_focused(window) && !crate::ui::text_input::claims_focus(window)
            {
                window.focus(&h, cx);
            }
        }

        let content: AnyElement = match (&active_editor, &active_child) {
            // Lapce `editor_container_view`: gutter | editor content, find view on top
            (
                Some(HostedEditor {
                    breadcrumbs,
                    view,
                    gutter,
                    find,
                }),
                _,
            ) => div()
                .flex_grow(1.)
                .min_h_0()
                .flex()
                .flex_col()
                .child(breadcrumbs.clone())
                .child(
                    div()
                        .flex_grow(1.)
                        .min_h_0()
                        .relative()
                        .flex()
                        .child(gutter.clone())
                        .child(
                            div()
                                .flex_grow(1.)
                                .min_w_0()
                                .h_full()
                                .child(view.clone()),
                        )
                        .child(find.clone()),
                )
                .into_any_element(),
            (None, Some(EditorTabChild::DiffEditor(_))) => match &active_diff {
                Some(diff) => div()
                    .flex_grow(1.)
                    .min_h_0()
                    .flex()
                    .child(diff.clone())
                    .into_any_element(),
                None => div()
                    .flex_grow(1.)
                    .child("empty diff editor")
                    .into_any_element(),
            },
            (None, Some(child)) => match self.child_view(child, cx) {
                Some(view) => div()
                    .flex_grow(1.)
                    .min_h_0()
                    .relative()
                    .child(view)
                    .into_any_element(),
                // children without a view of their own (none left after 9.4)
                None => div()
                    .flex_grow(1.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(c(LapceColor::EDITOR_DIM))
                    .child(format!("{child:?}: no view"))
                    .into_any_element(),
            },
            (None, None) => div().flex_grow(1.).into_any_element(),
        };

        let content = self.content_with_drop_zones(content, &config, cx);
        if self.last_active != Some(frame.active) {
            self.last_active = Some(frame.active);
            self.scroll.scroll_to_item(frame.active);
        }

        let focus = self.tab.common.focus;
        let internal_command = self.tab.common.internal_command;
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_any_mouse_down(move |_, _, _| {
                if focus.get_untracked() != Focus::Workbench {
                    focus.set(Focus::Workbench);
                }
                internal_command
                    .send(InternalCommand::FocusEditorTab { editor_tab_id });
            })
            .child(self.header(&frame, &config, cx))
            .child(content)
            .into_any_element()
    }
}

impl EditorTabView {
    /// The content plus upstream's "Drag Over Handle" and drop target.
    fn content_with_drop_zones(
        &mut self,
        content: AnyElement,
        config: &LapceConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !cx.has_active_drag() {
            self.drag_over = None;
        }
        let shade = color(config, LapceColor::EDITOR_DRAG_DROP_BACKGROUND);
        let highlight = self.drag_over.map(|pos| {
            let d = div().absolute().bg(shade);
            match pos {
                DragOverPosition::Top => {
                    d.top_0().left_0().w_full().h(relative(0.5))
                }
                DragOverPosition::Bottom => {
                    d.bottom_0().left_0().w_full().h(relative(0.5))
                }
                DragOverPosition::Left => {
                    d.top_0().left_0().h_full().w(relative(0.5))
                }
                DragOverPosition::Right => {
                    d.top_0().right_0().h_full().w(relative(0.5))
                }
                DragOverPosition::Middle => d.top_0().left_0().size_full(),
            }
        });
        let target = div()
            .id("editor-tab-drop")
            .debug_selector({
                let id = self.editor_tab_id;
                move || format!("editor-tab-drop-{}", id.to_raw())
            })
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .on_drag_move(cx.listener(
                |this, e: &DragMoveEvent<DraggedTabChild>, _, cx| {
                    let b = e.bounds;
                    let p = e.event.position;
                    let pos = b.contains(&p).then(|| {
                        DragOverPosition::at(
                            f32::from(p.x - b.origin.x) as f64,
                            f32::from(p.y - b.origin.y) as f64,
                            f32::from(b.size.width) as f64,
                            f32::from(b.size.height) as f64,
                        )
                    });
                    if this.drag_over != pos {
                        this.drag_over = pos;
                        cx.notify();
                    }
                },
            ))
            .on_drop(cx.listener(|this, d: &DraggedTabChild, _, cx| {
                let Some(pos) = this.drag_over.take() else {
                    return;
                };
                let main_split = &this.tab.main_split;
                let editor_tab_id = this.editor_tab_id;
                let direction = match pos {
                    DragOverPosition::Top => Some(SplitMoveDirection::Up),
                    DragOverPosition::Bottom => Some(SplitMoveDirection::Down),
                    DragOverPosition::Left => Some(SplitMoveDirection::Left),
                    DragOverPosition::Right => Some(SplitMoveDirection::Right),
                    DragOverPosition::Middle => None,
                };
                match direction {
                    Some(direction) => {
                        main_split.move_editor_tab_child_to_new_split(
                            d.editor_tab_id,
                            d.index,
                            editor_tab_id,
                            direction,
                        );
                    }
                    None => {
                        main_split.move_editor_tab_child(
                            d.editor_tab_id,
                            editor_tab_id,
                            d.index,
                            this.editor_tab
                                .with_untracked(|editor_tab| editor_tab.active + 1),
                        );
                    }
                }
                cx.notify();
            }));
        div()
            .relative()
            .flex()
            .flex_grow(1.)
            .min_h_0()
            .child(content)
            .children(highlight)
            .child(target)
            .into_any_element()
    }

    /// Lapce `editor_tab_header`.
    fn header(
        &self,
        frame: &Frame,
        config: &LapceConfig,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::config::ui::{TabCloseButton, TabSeparatorHeight};

        let theme = Theme(frame.config.clone());
        let t = &theme;
        let editor_tab = self.editor_tab;
        let editor_tab_id = self.editor_tab_id;
        let main_split = self.tab.main_split.clone();
        let internal_command = self.tab.common.internal_command;
        let workbench_command = self.tab.common.workbench_command;
        let is_focused = frame.focus == Focus::Workbench && frame.is_active_tab;
        let close_button = config.ui.tab_close_button;
        let full_height = config.ui.tab_separator_height == TabSeparatorHeight::Full;
        let border = t.c(LapceColor::LAPCE_BORDER);
        let hover_bg = t.c(LapceColor::HOVER_BACKGROUND);
        let drop_bar = t.c(LapceColor::LAPCE_TAB_ACTIVE_UNDERLINE).opacity(0.5);
        let underline = t.c(if is_focused {
            LapceColor::LAPCE_TAB_ACTIVE_UNDERLINE
        } else {
            LapceColor::LAPCE_TAB_INACTIVE_UNDERLINE
        });

        let mut items = Vec::new();
        for (i, child) in frame.children.iter().enumerate() {
            let Some(info) = frame.labels.get(i).cloned().flatten() else {
                continue;
            };
            let child_id = child.id();
            let is_active = i == frame.active;
            let hovered = self.hovered_close == Some(child_id);

            // tab icon (warn color when dirty and there is no close button)
            let icon_color =
                if !info.is_pristine && close_button == TabCloseButton::Off {
                    Some(t.c(LapceColor::LAPCE_WARN))
                } else {
                    info.color.map(crate::ui::to_hsla)
                };
            let icon = div().p(sz(4.)).child(lapce_icon(
                &info.icon,
                icon_color,
                t.icon_size(),
            ));
            // name, italic while unconfirmed, with the path as tooltip
            let italic = info.confirmed.is_some_and(|c| !c.get_untracked());
            let tip = info
                .path
                .clone()
                .map(|path| path.display().to_string())
                .unwrap_or("local".to_string());
            let name = div()
                .id(("editor-tab-name", child_id as usize))
                .whitespace_nowrap()
                .when(italic, |d| d.italic())
                .when(close_button == TabCloseButton::Off, |d| d.pr(sz(4.)))
                .tooltip(tooltip_label(t.clone(), tip))
                .child(info.name.clone());
            let close = {
                let close_child = child.clone();
                div()
                    .id(("editor-tab-close-wrap", child_id as usize))
                    .debug_selector(move || format!("editor-tab-close-{i}"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation()
                    })
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        let new = if *hovered {
                            Some(child_id)
                        } else if this.hovered_close == Some(child_id) {
                            None
                        } else {
                            this.hovered_close
                        };
                        if this.hovered_close != new {
                            this.hovered_close = new;
                            cx.notify();
                        }
                    }))
                    .child(clickable_icon(
                        ("editor-tab-close", child_id as usize),
                        t,
                        if hovered || info.is_pristine {
                            LapceIcons::CLOSE
                        } else {
                            LapceIcons::UNSAVED
                        },
                        move |_, _| {
                            internal_command.send(
                                InternalCommand::EditorTabChildClose {
                                    editor_tab_id,
                                    child: close_child.clone(),
                                },
                            );
                        },
                        false,
                        false,
                        "Close",
                    ))
            };
            let parts: Vec<AnyElement> = match close_button {
                TabCloseButton::Left => vec![
                    close.into_any_element(),
                    name.flex_1().into_any_element(),
                    icon.into_any_element(),
                ],
                TabCloseButton::Right => vec![
                    icon.into_any_element(),
                    name.flex_1().into_any_element(),
                    close.into_any_element(),
                ],
                TabCloseButton::Off => {
                    vec![icon.into_any_element(), name.flex_1().into_any_element()]
                }
            };

            let confirmed = info.confirmed;
            let (middle_child, menu_child) = (child.clone(), child.clone());
            let drag = DraggedTabChild {
                editor_tab_id,
                index: i,
                name: info.name.clone(),
                theme: theme.clone(),
            };
            // upstream `drag_over_left`: the tab's two halves are drop targets
            let half = |left: bool| {
                let main_split = main_split.clone();
                div()
                    .id((
                        "editor-tab-drop-half",
                        child_id as usize * 2 + usize::from(left),
                    ))
                    .debug_selector(move || {
                        format!(
                            "editor-tab-drop-{i}-{}",
                            if left { "left" } else { "right" }
                        )
                    })
                    .h_full()
                    .flex_1()
                    .drag_over::<DraggedTabChild>(move |s, _, _, _| {
                        if left {
                            s.border_l(px(3.)).border_color(drop_bar)
                        } else {
                            s.border_r(px(3.)).border_color(drop_bar)
                        }
                    })
                    .on_drop(move |d: &DraggedTabChild, _, _| {
                        let new_index = if left { i } else { i + 1 };
                        main_split.move_editor_tab_child(
                            d.editor_tab_id,
                            editor_tab_id,
                            d.index,
                            new_index,
                        );
                    })
            };
            items.push(
                div()
                    .id(("editor-tab", child_id as usize))
                    .debug_selector(move || format!("editor-tab-{i}"))
                    .relative()
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        editor_tab.update(|editor_tab| {
                            editor_tab.active = i;
                        });
                    })
                    // upstream: an auxiliary (middle) press closes
                    .on_mouse_down(MouseButton::Middle, move |_, _, cx| {
                        cx.stop_propagation();
                        internal_command.send(
                            InternalCommand::EditorTabChildClose {
                                editor_tab_id,
                                child: middle_child.clone(),
                            },
                        );
                    })
                    .on_mouse_up(MouseButton::Right, move |_, _, cx| {
                        cx.stop_propagation();
                        crate::app::tab_secondary_click(
                            internal_command,
                            editor_tab_id,
                            menu_child.clone(),
                        );
                    })
                    .on_click(move |e, _, _| {
                        if let Some(confirmed) = confirmed
                            && e.click_count() == 2
                        {
                            confirmed.set(true);
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .px(sz(6.))
                            .gap(sz(6.))
                            .when(i == 0, |d| d.border_l_1())
                            .border_r_1()
                            .border_color(border)
                            .when(full_height, |d| d.h_full())
                            .children(parts),
                    )
                    // the active underline, 3px inset
                    .when(is_active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .px(sz(3.))
                                .child(
                                    div()
                                        .size_full()
                                        .border_b_2()
                                        .border_color(underline),
                                ),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .flex()
                            .child(half(true))
                            .child(half(false)),
                    ),
            );
        }

        let tab_nav = div()
            .flex()
            .flex_none()
            .items_center()
            .child(div().mx(sz(6.)).my(sz(7.)).child(clickable_icon(
                "editor-tab-previous",
                t,
                LapceIcons::TAB_PREVIOUS,
                move |_, _| {
                    workbench_command.send(LapceWorkbenchCommand::PreviousEditorTab)
                },
                false,
                false,
                "Previous Tab",
            )))
            .child(div().mr(sz(6.)).child(clickable_icon(
                "editor-tab-next",
                t,
                LapceIcons::TAB_NEXT,
                move |_, _| {
                    workbench_command.send(LapceWorkbenchCommand::NextEditorTab)
                },
                false,
                false,
                "Next Tab",
            )));
        let actions = div()
            .flex()
            .flex_none()
            .h_full()
            .items_center()
            .child(
                div()
                    .ml(sz(6.))
                    .debug_selector(|| "editor-tab-split".into())
                    .child(clickable_icon(
                        "editor-tab-split",
                        t,
                        LapceIcons::SPLIT_HORIZONTAL,
                        move |_, _| {
                            internal_command.send(InternalCommand::Split {
                                direction: SplitDirection::Vertical,
                                editor_tab_id,
                            });
                        },
                        false,
                        false,
                        "Split Horizontally",
                    )),
            )
            .child(
                div()
                    .mx(sz(6.))
                    .debug_selector(|| "editor-tab-close-all".into())
                    .child(clickable_icon(
                        "editor-tab-close-all",
                        t,
                        LapceIcons::CLOSE,
                        move |_, _| {
                            internal_command.send(InternalCommand::EditorTabClose {
                                editor_tab_id,
                            });
                        },
                        false,
                        false,
                        "Close All",
                    )),
            );

        div()
            .id("editor-tab-header")
            .flex()
            .flex_none()
            .items_center()
            .max_w_full()
            .h(sz(config.ui.header_height() as f32))
            .bg(t.c(LapceColor::PANEL_BACKGROUND))
            .border_b_1()
            .border_color(border)
            .child(tab_nav)
            .child(
                div()
                    .id("editor-tab-strip")
                    .flex()
                    .h_full()
                    .flex_basis(px(0.))
                    .flex_grow(1.)
                    .min_w(sz(10.))
                    .items_center()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .children(items),
            )
            .child(actions)
            .into_any_element()
    }
}
