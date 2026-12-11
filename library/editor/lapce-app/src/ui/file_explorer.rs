//! The file explorer panel (Phase 8.1): GPUI counterpart of lapce-app/src/file_explorer/view.rs
//! (`file_explorer_panel`, `file_explorer_view`, `file_node_text_view`, `file_node_input_view`,
//! `open_editors_view`), over the verbatim `FileExplorerData`.
//!
//! - Two foldable sections: "Open Editors" (150px, hidden by `ui.open-editors-visible = false`)
//!   and "File Explorer".
//! - The tree is a virtual list (`uniform_list`) over `FileNodeVirtualList` (the verbatim
//!   flattening of the open nodes), `ui_line_height` rows indented 10px per level: chevron (dirs
//!   only), folder/file icon, and the name colored by its git status (a folder takes "modified"
//!   when anything under it changed); the root also shows its full path dimmed. The selected
//!   node is `PANEL_CURRENT_BACKGROUND`.
//! - Pointer: click = `click` + select + `Focus::Panel(FileExplorer)`, double-click =
//!   `double_click`, right-click = `secondary_click` (native menu; on empty space, for the
//!   workspace root), middle press = `middle_click`. `scroll_to_line` centers a line
//!   (reveal-in-explorer).
//! - Naming (new file/folder, rename, duplicate): that row becomes a `TextInput` on
//!   `naming_editor_data` with the explorer as key focus, prefilled as upstream (name before the
//!   extension selected); an error shows under it; losing focus finishes naming.
//! - Open Editors: "Group N" per editor tab, a row per child (close / unsaved button, icon, name
//!   italic while unconfirmed); the active one is highlighted; a press activates it.

use std::{collections::HashMap, path::Path, rc::Rc, sync::Arc};

use floem::{
    peniko::Color,
    reactive::{
        Memo, RwSignal, Scope, SignalGet, SignalTrack, SignalUpdate, SignalWith,
        ViewTracker, with_scope,
    },
    views::VirtualVector,
};
use gpui::{
    AnyElement, Context, Entity, IntoElement, MouseButton, Render, ScrollStrategy,
    UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};
use lapce_core::selection::Selection;
use lapce_rpc::{
    file::{FileNodeItem, FileNodeViewData, FileNodeViewKind, Naming},
    source_control::FileDiffKind,
};
use lapce_xi_rope::Rope;

use crate::{
    command::InternalCommand,
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    editor_tab::{EditorTabChild, EditorTabChildViewInfo},
    file_explorer::{data::FileExplorerData, node::FileNodeVirtualList},
    id::EditorTabId,
    panel::{data::PanelSection, kind::PanelKind, position::PanelPosition},
    ui::{
        components::{button::clickable_icon, icon::lapce_icon},
        panel_section::{SectionHeight, foldable_section, sections},
        text_input::{TextInput, TextInputBuilder},
        theme::{Theme, sz},
    },
    window_tab::{Focus, WindowTabData},
};

/// Upstream `blend_colors`, verbatim.
fn blend_colors(background: Color, foreground: Color) -> Color {
    let background = background.to_rgba8();
    let foreground = foreground.to_rgba8();
    let a: u16 = foreground.a.into();
    let [r, g, b] = [
        [background.r, foreground.r],
        [background.g, foreground.g],
        [background.b, foreground.b],
    ]
    .map(|x| x.map(u16::from))
    .map(|[b, f]| (a * f + (255 - a) * b) / 255)
    .map(|x| x as u8);

    Color::from_rgba8(r, g, b, 255)
}

/// Upstream `initialize_naming_editor_with_path`, verbatim.
fn initialize_naming_editor_with_path(data: &FileExplorerData, path: &Path) {
    let file_name = path.file_name().unwrap_or_default().to_string_lossy();
    // Start with the part of the file or directory name before the extension
    // selected.
    let selection_end = {
        let without_leading_dot = file_name.strip_prefix('.').unwrap_or(&file_name);
        let idx = without_leading_dot
            .find('.')
            .unwrap_or(without_leading_dot.len());

        idx + file_name.len() - without_leading_dot.len()
    };

    initialize_naming_editor(data, &file_name, Some(selection_end));
}

/// Upstream `initialize_naming_editor`, verbatim.
fn initialize_naming_editor(
    data: &FileExplorerData,
    text: &str,
    selection_end: Option<usize>,
) {
    let text = Rope::from(text);
    let selection_end = selection_end.unwrap_or(text.len());

    let doc = data.naming_editor_data.doc();
    doc.reload(text, true);
    data.naming_editor_data
        .cursor()
        .update(|cursor| cursor.set_insert(Selection::region(0, selection_end)));

    data.naming
        .update(|naming| naming.set_editor_needs_reset(false));
}

/// Upstream `file_node_text_color`'s choice (the diff kind of a node).
fn node_diff_color(
    node: &FileNodeViewData,
    diffs: &indexmap::IndexMap<
        std::path::PathBuf,
        (lapce_rpc::source_control::FileDiff, bool),
    >,
) -> &'static str {
    let diff = (|| {
        let FileNodeViewKind::Path(path) = &node.kind else {
            return None;
        };
        if node.is_dir {
            diffs
                .keys()
                .find(|p| p.as_path().starts_with(path))
                .map(|_| FileDiffKind::Modified)
        } else {
            diffs.get(path).map(|(diff, _)| diff.kind())
        }
    })();
    match diff {
        Some(FileDiffKind::Modified | FileDiffKind::Renamed) => {
            LapceColor::SOURCE_CONTROL_MODIFIED
        }
        Some(FileDiffKind::Added) => LapceColor::SOURCE_CONTROL_ADDED,
        Some(FileDiffKind::Deleted) => LapceColor::SOURCE_CONTROL_REMOVED,
        None => LapceColor::PANEL_FOREGROUND,
    }
}

struct ChildInfo {
    scope: Scope,
    info: Memo<EditorTabChildViewInfo>,
}

pub struct FileExplorerView {
    tab: Rc<WindowTabData>,
    data: FileExplorerData,
    position: PanelPosition,
    naming_input: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    last_scroll_to: Option<f64>,
    /// The naming row was shown last frame (focus the input when it appears).
    naming_shown: bool,
    child_infos: HashMap<u64, ChildInfo>,
    tracker: ViewTracker,
}

/// What an Open Editors row shows (from `EditorTabChildViewInfo`, which isn't `Clone`).
#[derive(Clone)]
struct RowInfo {
    icon: String,
    color: Option<Color>,
    name: String,
    confirmed: Option<RwSignal<bool>>,
    is_pristine: bool,
}

struct OpenEditorRow {
    editor_tab: RwSignal<crate::editor_tab::EditorTabData>,
    editor_tab_id: EditorTabId,
    index: usize,
    child: EditorTabChild,
    info: Option<RowInfo>,
    is_active: bool,
}

struct Frame {
    config: Arc<LapceConfig>,
    root: FileNodeItem,
    naming: Naming,
    select: Option<FileNodeViewKind>,
    diffs: indexmap::IndexMap<
        std::path::PathBuf,
        (lapce_rpc::source_control::FileDiff, bool),
    >,
    line_height: f64,
    scroll_to_line: Option<f64>,
    open_editors_open: bool,
    explorer_open: bool,
    groups: Vec<Vec<OpenEditorRow>>,
}

impl FileExplorerView {
    pub fn new(
        tab: Rc<WindowTabData>,
        position: PanelPosition,
        cx: &mut Context<Self>,
    ) -> Self {
        let data = tab.file_explorer.clone();
        // upstream `file_node_input_view`
        let naming_input = {
            let data = data.clone();
            let focus = data.common.focus;
            cx.new(move |cx| {
                let lost = data.clone();
                TextInputBuilder::new()
                    .is_focused(move || {
                        focus.with_untracked(|focus| {
                            focus == &Focus::Panel(PanelKind::FileExplorer)
                        })
                    })
                    .key_focus(data.clone())
                    .build_editor(data.naming_editor_data.clone(), cx)
                    .on_focus_lost(move || {
                        lost.finish_naming();
                        lost.naming.set(Naming::None);
                    })
            })
        };
        Self {
            tab,
            data,
            position,
            naming_input,
            scroll: UniformListScrollHandle::new(),
            last_scroll_to: None,
            naming_shown: false,
            child_infos: HashMap::new(),
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn naming_input(&self) -> &Entity<TextInput> {
        &self.naming_input
    }

    /// Label memos for the open editors' children (created untracked).
    fn ensure_child_infos(&mut self) {
        let tab = self.tab.clone();
        let mut live = Vec::new();
        let children: Vec<EditorTabChild> =
            tab.main_split.editor_tabs.with_untracked(|tabs| {
                tabs.values()
                    .flat_map(|t| {
                        t.with_untracked(|t| {
                            t.children
                                .iter()
                                .map(|(_, _, c)| c.clone())
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect()
            });
        for child in children {
            let id = child.id();
            live.push(id);
            if self.child_infos.contains_key(&id) {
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
            self.child_infos.insert(id, ChildInfo { scope, info });
        }
        self.child_infos.retain(|id, i| {
            let keep = live.contains(id);
            if !keep {
                i.scope.dispose();
            }
            keep
        });
    }

    fn read_frame(&self) -> Frame {
        let tab = &self.tab;
        let data = &self.data;
        let infos: HashMap<u64, Memo<EditorTabChildViewInfo>> = self
            .child_infos
            .iter()
            .map(|(id, c)| (*id, c.info))
            .collect();
        let active_editor_tab = tab.main_split.active_editor_tab.get();
        let groups = tab
            .main_split
            .editor_tabs
            .get()
            .into_iter()
            .map(|(editor_tab_id, editor_tab)| {
                editor_tab.with(|t| {
                    t.children
                        .iter()
                        .enumerate()
                        .map(|(index, (_, _, child))| OpenEditorRow {
                            editor_tab,
                            editor_tab_id,
                            index,
                            child: child.clone(),
                            info: infos.get(&child.id()).map(|m| {
                                m.with(|i| RowInfo {
                                    icon: i.icon.clone(),
                                    color: i.color,
                                    name: i.name.clone(),
                                    confirmed: i.confirmed,
                                    is_pristine: i.is_pristine,
                                })
                            }),
                            is_active: active_editor_tab == Some(editor_tab_id)
                                && t.active == index,
                        })
                        .collect()
                })
            })
            .collect();
        tab.main_split.editors.0.track();
        Frame {
            config: data.common.config.get(),
            root: data.root.get(),
            naming: data.naming.get(),
            select: data.select.get(),
            diffs: tab.source_control.file_diffs.get(),
            line_height: data.common.ui_line_height.get(),
            scroll_to_line: data.scroll_to_line.get(),
            open_editors_open: tab
                .panel
                .section_open(PanelSection::OpenEditor)
                .get(),
            explorer_open: tab.panel.section_open(PanelSection::FileExplorer).get(),
            groups,
        }
    }

    /// Upstream `file_explorer_view`.
    fn tree(
        &mut self,
        frame: &Frame,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let data = self.data.clone();
        let line_height = frame.line_height as f32;
        let mut list =
            FileNodeVirtualList::new(frame.root.clone(), frame.naming.clone());
        let count = list.total_len();

        // the naming row: prefill when the editor needs it, focus the input when it appears
        let naming_err: Option<Option<String>> = {
            let nodes: Vec<FileNodeViewData> = list.slice(0..count).collect();
            nodes.iter().find_map(|node| match &node.kind {
                FileNodeViewKind::Renaming { path, err } => {
                    if data.naming.with_untracked(Naming::editor_needs_reset) {
                        initialize_naming_editor_with_path(&data, path);
                    }
                    Some(err.clone())
                }
                FileNodeViewKind::Naming { err } => {
                    if data.naming.with_untracked(Naming::editor_needs_reset) {
                        initialize_naming_editor(&data, "", None);
                    }
                    Some(err.clone())
                }
                FileNodeViewKind::Duplicating { source, err } => {
                    if data.naming.with_untracked(Naming::editor_needs_reset) {
                        initialize_naming_editor_with_path(&data, source);
                    }
                    Some(err.clone())
                }
                FileNodeViewKind::Path(_) => None,
            })
        };
        let naming_now = naming_err.is_some();
        if naming_now && !self.naming_shown {
            // upstream `text_input_id.request_focus()`
            data.common.focus.set(Focus::Panel(PanelKind::FileExplorer));
            self.naming_input
                .update(cx, |input, cx| input.focus_keyboard(window, cx));
        }
        self.naming_shown = naming_now;

        // upstream `scroll_to(scroll_to_line)`: center that line
        if frame.scroll_to_line != self.last_scroll_to {
            self.last_scroll_to = frame.scroll_to_line;
            if let Some(line) = frame.scroll_to_line {
                self.scroll
                    .scroll_to_item(line.max(0.) as usize, ScrollStrategy::Center);
            }
        }

        let config = frame.config.clone();
        let theme = t.clone();
        let root = frame.root.clone();
        let naming = frame.naming.clone();
        let select = frame.select.clone();
        let diffs = frame.diffs.clone();
        let naming_input = self.naming_input.clone();
        let err_colors = (
            t.c(LapceColor::ERROR_LENS_ERROR_FOREGROUND),
            crate::ui::to_hsla(blend_colors(
                config.color(LapceColor::PANEL_CURRENT_BACKGROUND),
                config.color(LapceColor::ERROR_LENS_ERROR_BACKGROUND),
            )),
        );
        let list = uniform_list("file-explorer-items", count, move |range, _, _| {
            let mut list = FileNodeVirtualList::new(root.clone(), naming.clone());
            let start = range.start;
            list.slice(range)
                .enumerate()
                .map(|(offset, node)| {
                    let i = start + offset;
                    file_row(
                        i,
                        node,
                        &data,
                        &config,
                        &theme,
                        &select,
                        &diffs,
                        line_height,
                        &naming_input,
                        err_colors,
                    )
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .size_full();

        let secondary = self.data.clone();
        div()
            .id("file-explorer")
            .debug_selector(|| "file-explorer".into())
            .relative()
            .size_full()
            .line_height(gpui::relative(1.8))
            // right-click on empty space: the workspace root's menu
            .on_mouse_up(MouseButton::Right, move |_, _, _| {
                if let Naming::None = secondary.naming.get_untracked() {
                    if let Some(path) = &secondary.common.workspace.path {
                        secondary.secondary_click(path);
                    }
                }
            })
            .child(list)
            .into_any_element()
    }

    /// Upstream `open_editors_view`.
    fn open_editors(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let internal_command = self.tab.common.internal_command;
        let active_editor_tab = self.tab.main_split.active_editor_tab;
        let current = t.c(LapceColor::PANEL_CURRENT_BACKGROUND);
        let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
        let groups = frame.groups.iter().enumerate().map(|(g, rows)| {
            let rows = rows.iter().filter_map(|row| {
                let info = row.info.clone()?;
                let (editor_tab, editor_tab_id, index) =
                    (row.editor_tab, row.editor_tab_id, row.index);
                let close_child = row.child.clone();
                let italic = info.confirmed.is_some_and(|c| !c.get_untracked());
                Some(
                    div()
                        .id(("open-editor", row.child.id() as usize))
                        .debug_selector({
                            let name = info.name.clone();
                            move || format!("open-editor-{name}")
                        })
                        .flex()
                        .w_full()
                        .items_center()
                        .cursor_pointer()
                        .when(row.is_active, |d| d.bg(current))
                        .hover(move |s| s.bg(hover))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            editor_tab.update(|editor_tab| {
                                editor_tab.active = index;
                            });
                            active_editor_tab.set(Some(editor_tab_id));
                        })
                        .child(
                            div()
                                .ml(sz(10.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .child(clickable_icon(
                                    ("open-editor-close", row.child.id() as usize),
                                    t,
                                    if info.is_pristine {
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
                                )),
                        )
                        .child(div().px(sz(6.)).child(lapce_icon(
                            &info.icon,
                            info.color.map(crate::ui::to_hsla),
                            t.icon_size(),
                        )))
                        .child(
                            div()
                                .whitespace_nowrap()
                                .when(italic, |d| d.italic())
                                .child(info.name.clone()),
                        ),
                )
            });
            div()
                .flex()
                .flex_col()
                .child(div().ml(sz(10.)).child(format!("Group {}", g + 1)))
                .child(div().flex().flex_col().w_full().children(rows))
        });
        div()
            .id("open-editors")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .line_height(gpui::relative(1.8))
            .overflow_y_scroll()
            .children(groups)
            .into_any_element()
    }
}

/// One tree row (upstream `virtual_stack`'s view fn).
#[allow(clippy::too_many_arguments)]
fn file_row(
    i: usize,
    node: FileNodeViewData,
    data: &FileExplorerData,
    config: &LapceConfig,
    t: &Theme,
    select: &Option<FileNodeViewKind>,
    diffs: &indexmap::IndexMap<
        std::path::PathBuf,
        (lapce_rpc::source_control::FileDiff, bool),
    >,
    line_height: f32,
    naming_input: &Entity<TextInput>,
    (err_fg, err_bg): (gpui::Hsla, gpui::Hsla),
) -> AnyElement {
    let (open, is_dir, level) = (node.open, node.is_dir, node.level);
    let icon_active = t.c(LapceColor::LAPCE_ICON_ACTIVE);
    let chevron = div().flex_none().ml(sz(10.)).child(lapce_icon(
        &config.ui_svg(if open {
            LapceIcons::ITEM_OPENED
        } else {
            LapceIcons::ITEM_CLOSED
        }),
        Some(if is_dir {
            icon_active
        } else {
            gpui::transparent_black()
        }),
        t.icon_size(),
    ));
    let icon = {
        let (svg, color) = if is_dir {
            (
                config.ui_svg(if open {
                    LapceIcons::DIRECTORY_OPENED
                } else {
                    LapceIcons::DIRECTORY_CLOSED
                }),
                Some(icon_active),
            )
        } else if let Some(path) = node.kind.path() {
            let (svg, color) = config.file_svg(path);
            (svg, color.map(crate::ui::to_hsla))
        } else {
            (config.ui_svg(LapceIcons::FILE), None)
        };
        div()
            .flex_none()
            .mx(sz(6.))
            .child(lapce_icon(&svg, color, t.icon_size()))
    };
    // upstream `file_node_text_view`
    let text: AnyElement = match &node.kind {
        FileNodeViewKind::Path(path) => {
            let color = t.c(node_diff_color(&node, diffs));
            let name = path
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_default();
            if node.is_root {
                div()
                    .flex()
                    .child(
                        div()
                            .h(sz(line_height))
                            .pr(sz(5.))
                            .text_color(color)
                            .child(name),
                    )
                    .child(
                        div()
                            .h(sz(line_height))
                            .text_color(t.c(LapceColor::PANEL_FOREGROUND_DIM))
                            .child(path.to_string_lossy().to_string()),
                    )
                    .into_any_element()
            } else {
                div()
                    .h(sz(line_height))
                    .whitespace_nowrap()
                    .text_color(color)
                    .child(name)
                    .into_any_element()
            }
        }
        FileNodeViewKind::Renaming { err, .. }
        | FileNodeViewKind::Naming { err }
        | FileNodeViewKind::Duplicating { err, .. } => {
            // upstream `file_node_input_view`
            div()
                .relative()
                .flex_grow(1.)
                .w_full()
                .child(
                    div()
                        .w_full()
                        .h(sz(line_height))
                        .rounded(sz(6.))
                        .border_1()
                        .border_color(t.c(LapceColor::LAPCE_BORDER))
                        .debug_selector(|| "file-explorer-naming".into())
                        .child(naming_input.clone()),
                )
                .when_some(err.clone(), |d, err| {
                    d.child(
                        div()
                            .absolute()
                            .top(sz(line_height))
                            .left_0()
                            .w_full()
                            .text_color(err_fg)
                            .bg(err_bg)
                            .child(err),
                    )
                })
                .into_any_element()
        }
    };

    let selected = select.as_ref() == Some(&node.kind);
    let row = div()
        .id(("file-node", i))
        .debug_selector(move || format!("file-node-{i}"))
        .flex()
        .items_center()
        .min_w_full()
        .h(sz(line_height))
        .pr(sz(15.))
        .pl(sz((level * 10) as f32))
        .cursor_pointer()
        .hover(|s| s.bg(t.c(LapceColor::PANEL_HOVERED_BACKGROUND)))
        .when(selected, |d| {
            d.bg(t.c(LapceColor::PANEL_CURRENT_BACKGROUND))
        })
        .child(chevron)
        .child(icon)
        .child(text);
    // only rows that are paths take clicks (not the naming row)
    let FileNodeViewKind::Path(path) = node.kind.clone() else {
        return row.into_any_element();
    };
    let (click, secondary, middle) = (data.clone(), data.clone(), data.clone());
    let config_signal = data.common.config;
    let focus = data.common.focus;
    let select = data.select;
    let kind = node.kind.clone();
    let (p1, p2, p3) = (path.clone(), path.clone(), path);
    row.on_click(move |e, _, cx| {
        cx.stop_propagation();
        if e.click_count() >= 2 {
            click.double_click(&p1, config_signal);
        } else {
            click.click(&p1, config_signal);
            select.update(|x| *x = Some(kind.clone()));
            focus.set(Focus::Panel(PanelKind::FileExplorer));
        }
    })
    .on_mouse_up(MouseButton::Right, move |_, _, cx| {
        cx.stop_propagation();
        secondary.secondary_click(&p2);
    })
    .on_mouse_down(MouseButton::Middle, move |_, _, cx| {
        cx.stop_propagation();
        middle.middle_click(&p3);
    })
    .into_any_element()
}

impl Drop for FileExplorerView {
    fn drop(&mut self) {
        for (_, c) in self.child_infos.drain() {
            c.scope.dispose();
        }
    }
}

impl Render for FileExplorerView {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_child_infos();
        let frame = {
            let this = &*self;
            self.tracker.track(|| this.read_frame())
        };
        let t = Theme(frame.config.clone());
        let panel = self.tab.panel.clone();
        let mut parts = Vec::new();
        if frame.config.ui.open_editors_visible {
            parts.push(
                foldable_section(
                    &t,
                    "open-editors",
                    "Open Editors",
                    panel.section_open(PanelSection::OpenEditor),
                    SectionHeight::Px(150.),
                    self.position,
                    if frame.open_editors_open {
                        self.open_editors(&frame, &t)
                    } else {
                        div().into_any_element()
                    },
                )
                .into_any_element(),
            );
        }
        let tree = if frame.explorer_open {
            self.tree(&frame, &t, window, cx)
        } else {
            div().into_any_element()
        };
        parts.push(
            foldable_section(
                &t,
                "file-explorer",
                "File Explorer",
                panel.section_open(PanelSection::FileExplorer),
                SectionHeight::Flex,
                self.position,
                tree,
            )
            .into_any_element(),
        );
        sections(self.position, parts)
            .text_color(t.c(LapceColor::PANEL_FOREGROUND))
            .into_any_element()
    }
}
