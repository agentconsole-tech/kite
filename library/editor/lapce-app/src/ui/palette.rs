//! The palette (Phase 7.1): GPUI counterpart of Lapce's `palette`, `palette_input`,
//! `palette_content`, `palette_item` and `palette_preview` (lapce-app/src/app.rs), over the
//! verbatim `PaletteData` (every `PaletteKind`'s items, filtering, preview and run logic).
//!
//! - A layer over the window tab, shown unless `status` is `Inactive`: a box `ui.palette-width`
//!   wide, 4px from the top, `PALETTE_BACKGROUND`, 1px border, radius 6. Presses inside don't
//!   reach the workbench (upstream `on_event_stop(PointerDown)`); a press elsewhere moves focus
//!   away, and `PaletteData`'s focus effect cancels it.
//! - Input: the 7.6 `TextInput` on `input_editor`, focused while `Focus::Palette`, with
//!   `placeholder_text`. Keys reach `PaletteData` through the window's `Focus` routing.
//! - List: a virtual list of 25px rows (`uniform_list`, upstream `virtual_stack`) up to
//!   `layout_rect.height * 0.45 - 36`, the selected row (`index`) kept visible and drawn with
//!   `PALETTE_CURRENT_BACKGROUND`; a click sets `clicked_index` (PaletteData runs it). Rows are
//!   upstream's per-kind `palette_item`: file icon + name + dim folder, symbol icon + name +
//!   container/path, run/debug icon, command + its keybinding chips, chooser entries, and plain
//!   text, all with `focus_text` match highlights. "No matching results" when empty.
//! - Preview: Lapce's editor container on `preview_editor` (always active) below the list while
//!   `has_preview`; the box then fills the window tab's height.

use std::{rc::Rc, sync::Arc};

use floem::reactive::{SignalGet, SignalUpdate, ViewTracker};
use gpui::{
    AnyElement, Context, Entity, IntoElement, MouseButton, Render, ScrollStrategy,
    UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};
use indexmap::IndexMap;

use crate::{
    command::{CommandKind, LapceCommand},
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    debug::RunDebugMode,
    keypress::keymap::KeyMap,
    palette::{
        PaletteStatus,
        item::{PaletteItem, PaletteItemContent},
    },
    ui::{
        breadcrumbs::BreadcrumbsView,
        components::{focus_text::focus_text, icon::lapce_icon},
        editor_view::EditorView,
        find::FindView,
        gutter::GutterView,
        text_input::{TextInput, TextInputBuilder},
        theme::{Theme, sz},
    },
    window_tab::{Focus, WindowTabData},
    workspace::LapceWorkspace,
};

/// Upstream `palette_item_height`.
pub const ITEM_HEIGHT: f32 = 25.0;

struct Preview {
    breadcrumbs: Entity<BreadcrumbsView>,
    view: Entity<EditorView>,
    gutter: Entity<GutterView>,
    find: Entity<FindView>,
}

pub struct PaletteView {
    tab: Rc<WindowTabData>,
    input: Entity<TextInput>,
    preview: Preview,
    scroll: UniformListScrollHandle,
    last_index: Option<usize>,
    tracker: ViewTracker,
}

struct Frame {
    config: Arc<LapceConfig>,
    active: bool,
    items: im::Vector<PaletteItem>,
    index: usize,
    has_preview: bool,
    layout_height: f64,
}

fn read_frame(tab: &WindowTabData) -> Frame {
    let palette = &tab.palette;
    Frame {
        config: tab.common.config.get(),
        active: palette.status.get() != PaletteStatus::Inactive,
        items: palette.filtered_items.get(),
        index: palette.index.get(),
        has_preview: palette.has_preview.get(),
        layout_height: tab.layout_rect.get().height(),
    }
}

impl PaletteView {
    pub fn new(tab: Rc<WindowTabData>, cx: &mut Context<Self>) -> Self {
        // upstream `palette_input`
        let input = {
            let tab = tab.clone();
            let focus = tab.common.focus;
            let editor = tab.palette.input_editor.clone();
            cx.new(move |cx| {
                let placeholder_tab = tab.clone();
                TextInputBuilder::new()
                    .is_focused(move || focus.get() == Focus::Palette)
                    .build_editor(editor, cx)
                    .placeholder(move || {
                        placeholder_tab.palette.placeholder_text().to_owned()
                    })
            })
        };
        // upstream `palette_preview`: the editor container, always active
        let preview = {
            let data = tab.palette.preview_editor.clone();
            let keypress = Rc::new(tab.common.keypress.get_untracked());
            let always = |_tracked: bool| true;
            let view = cx.new(|cx| {
                EditorView::for_data_with(data.clone(), keypress, &tab, always, cx)
            });
            let find = cx.new(|cx| FindView::with_active(&data, &tab, always, cx));
            let breadcrumbs = cx.new(|cx| {
                BreadcrumbsView::new(data.clone(), tab.workspace.clone(), cx)
            });
            let gutter = cx.new(|cx| GutterView::new(data, tab.clone(), cx));
            Preview {
                breadcrumbs,
                view,
                gutter,
                find,
            }
        };
        Self {
            tab,
            input,
            preview,
            scroll: UniformListScrollHandle::new(),
            last_index: None,
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }
}

/// The keybinding shown next to a command (upstream: the first keymap of the command).
fn command_keys(
    item: &PaletteItem,
    keymaps: &IndexMap<String, Vec<KeyMap>>,
) -> Vec<String> {
    let cmd_kind = match &item.content {
        PaletteItemContent::PaletteHelp { cmd } => {
            Some(CommandKind::Workbench(cmd.clone()))
        }
        PaletteItemContent::Command {
            cmd: LapceCommand { kind, .. },
        } => Some(kind.clone()),
        _ => None,
    };
    cmd_kind
        .and_then(|kind| keymaps.get(kind.str()))
        .and_then(|maps| maps.first())
        .map(|keymap| {
            keymap
                .key
                .iter()
                .map(|key| key.label().trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Indices split between the main text and the hint after it (upstream's `text_indices` /
/// `hint_indices`).
fn split_indices(indices: &[usize], text_len: usize) -> (Vec<usize>, Vec<usize>) {
    let text = indices.iter().copied().filter(|&i| i < text_len).collect();
    let hint = indices
        .iter()
        .copied()
        .filter(|&i| i >= text_len)
        .map(|i| i - text_len)
        .collect();
    (text, hint)
}

/// Upstream `palette_item`: the row content for one item.
fn item_content(
    item: &PaletteItem,
    workspace: &LapceWorkspace,
    config: &LapceConfig,
    t: &Theme,
    keys: Vec<String>,
) -> AnyElement {
    let focus = t.c(LapceColor::EDITOR_FOCUS);
    let dim = t.c(LapceColor::EDITOR_DIM);
    let icon_active = t.c(LapceColor::LAPCE_ICON_ACTIVE);
    let icon = |svg: &str, color: Option<gpui::Hsla>| {
        div()
            .flex_none()
            .mr(sz(5.))
            .child(lapce_icon(svg, color, t.icon_size()))
    };
    // icon + text + dim hint, the shape most kinds share
    let with_hint = |svg: String,
                     color: Option<gpui::Hsla>,
                     text: String,
                     hint: String,
                     indices: &[usize]| {
        let (text_indices, hint_indices) = split_indices(indices, text.len());
        div()
            .flex()
            .items_center()
            .max_w_full()
            .child(icon(&svg, color))
            .child(div().mr(sz(6.)).max_w_full().child(focus_text(
                text,
                &text_indices,
                focus,
            )))
            .child(
                div()
                    .min_w_0()
                    .flex_basis(gpui::px(0.))
                    .flex_grow(1.)
                    .text_color(dim)
                    .child(focus_text(hint, &hint_indices, focus)),
            )
            .into_any_element()
    };
    let plain = |text: String, indices: &[usize]| {
        div()
            .flex()
            .items_center()
            .max_w_full()
            .child(focus_text(text, indices, focus))
            .into_any_element()
    };

    match &item.content {
        PaletteItemContent::File { path, .. }
        | PaletteItemContent::Reference { path, .. } => {
            let file_name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let folder = path
                .parent()
                .unwrap_or("".as_ref())
                .to_string_lossy()
                .into_owned();
            let folder_len = folder.len();
            // upstream's index split: the name after "folder/", the folder before it
            let file_name_indices = item
                .indices
                .iter()
                .filter_map(|&i| {
                    if folder_len > 0 {
                        if i > folder_len {
                            Some(i - folder_len - 1)
                        } else {
                            None
                        }
                    } else {
                        Some(i)
                    }
                })
                .collect::<Vec<_>>();
            let folder_indices = item
                .indices
                .iter()
                .filter_map(|&i| if i < folder_len { Some(i) } else { None })
                .collect::<Vec<_>>();
            let (svg, color) = config.file_svg(path);
            div()
                .flex()
                .items_center()
                .max_w_full()
                .child(icon(&svg, color.map(crate::ui::to_hsla)))
                .child(div().mr(sz(6.)).max_w_full().child(focus_text(
                    file_name,
                    &file_name_indices,
                    focus,
                )))
                .child(
                    div()
                        .min_w_0()
                        .flex_basis(gpui::px(0.))
                        .flex_grow(1.)
                        .text_color(dim)
                        .child(focus_text(folder, &folder_indices, focus)),
                )
                .into_any_element()
        }
        PaletteItemContent::DocumentSymbol {
            kind,
            name,
            container_name,
            ..
        } => with_hint(
            config
                .symbol_svg(kind)
                .unwrap_or_else(|| config.ui_svg(LapceIcons::FILE)),
            Some(
                config
                    .symbol_color(kind)
                    .map(crate::ui::to_hsla)
                    .unwrap_or(icon_active),
            ),
            name.to_string(),
            container_name.clone().unwrap_or_default(),
            &item.indices,
        ),
        PaletteItemContent::WorkspaceSymbol {
            kind,
            name,
            location,
            ..
        } => {
            let full_path = location.path.clone();
            let path = if let Some(workspace_path) = workspace.path.as_ref() {
                full_path
                    .strip_prefix(workspace_path)
                    .unwrap_or(&full_path)
                    .to_path_buf()
            } else {
                full_path
            };
            with_hint(
                config
                    .symbol_svg(kind)
                    .unwrap_or_else(|| config.ui_svg(LapceIcons::FILE)),
                Some(icon_active),
                name.to_string(),
                path.to_string_lossy().to_string(),
                &item.indices,
            )
        }
        PaletteItemContent::RunAndDebug {
            mode,
            config: run_config,
        } => with_hint(
            config.ui_svg(match mode {
                RunDebugMode::Run => LapceIcons::START,
                RunDebugMode::Debug => LapceIcons::DEBUG,
            }),
            Some(icon_active),
            format!("{mode} {}", run_config.name),
            format!(
                "{} {}",
                run_config.program,
                run_config.args.clone().unwrap_or_default().join(" ")
            ),
            &item.indices,
        ),
        PaletteItemContent::PaletteHelp { .. }
        | PaletteItemContent::Command { .. } => {
            let border = t.c(LapceColor::LAPCE_BORDER);
            div()
                .flex()
                .w_full()
                .items_center()
                .child(div().flex().flex_grow(1.).items_center().child(focus_text(
                    item.filter_text.clone(),
                    &item.indices,
                    focus,
                )))
                .child(div().flex().children(keys.into_iter().map(|key| {
                    div()
                        .px(sz(5.))
                        .py(sz(1.))
                        .mr(sz(5.))
                        .border_1()
                        .rounded(sz(3.))
                        .border_color(border)
                        .child(key)
                })))
                .into_any_element()
        }
        PaletteItemContent::FileChooserEntry { is_dir, .. } => div()
            .flex()
            .items_center()
            .max_w_full()
            .child(icon(
                &config.ui_svg(if *is_dir {
                    LapceIcons::DIRECTORY_CLOSED
                } else {
                    LapceIcons::FILE
                }),
                Some(icon_active),
            ))
            .child(div().mr(sz(6.)).max_w_full().child(focus_text(
                item.filter_text.clone(),
                &item.indices,
                focus,
            )))
            .into_any_element(),
        PaletteItemContent::ConfirmFileChooserEntry { .. } => div()
            .flex()
            .items_center()
            .max_w_full()
            .child(icon(&config.ui_svg(LapceIcons::ADD), Some(icon_active)))
            .child(div().mr(sz(6.)).max_w_full().child(focus_text(
                format!("Open {}", item.filter_text),
                &item.indices,
                focus,
            )))
            .into_any_element(),
        PaletteItemContent::Line { .. }
        | PaletteItemContent::Workspace { .. }
        | PaletteItemContent::SshHost { .. }
        | PaletteItemContent::Language { .. }
        | PaletteItemContent::LineEnding { .. }
        | PaletteItemContent::ColorTheme { .. }
        | PaletteItemContent::SCMReference { .. }
        | PaletteItemContent::TerminalProfile { .. }
        | PaletteItemContent::IconTheme { .. } => {
            plain(item.filter_text.clone(), &item.indices)
        }
        #[cfg(windows)]
        PaletteItemContent::WslHost { .. } => {
            plain(item.filter_text.clone(), &item.indices)
        }
    }
}

impl Render for PaletteView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let tab = self.tab.clone();
            self.tracker.track(move || read_frame(&tab))
        };
        if !frame.active {
            self.last_index = None;
            return div().into_any_element();
        }
        let config = frame.config.clone();
        let theme = Theme(config.clone());
        let t = &theme;
        let palette = &self.tab.palette;

        // upstream `ensure_visible(index)`
        if self.last_index != Some(frame.index) {
            self.last_index = Some(frame.index);
            self.scroll
                .scroll_to_item(frame.index, ScrollStrategy::Nearest);
        }

        // ---- input ----
        let input = div().pb(sz(5.)).child(
            div()
                .flex()
                .w_full()
                .h(sz(25.))
                .items_center()
                .border_b_1()
                .border_color(t.c(LapceColor::LAPCE_BORDER))
                .bg(t.c(LapceColor::EDITOR_BACKGROUND))
                .child(div().w_full().child(self.input.clone())),
        );

        // ---- list ----
        let max_list = ((frame.layout_height * 0.45 - 36.0).round() as f32).max(0.);
        let items = frame.items.clone();
        let count = items.len();
        let list = {
            let (items, index) = (items.clone(), frame.index);
            let keymaps = palette.keypress.get_untracked().command_keymaps.clone();
            let workspace = self.tab.workspace.clone();
            let (config, theme) = (config.clone(), theme.clone());
            let clicked_index = palette.clicked_index;
            let current = t.c(LapceColor::PALETTE_CURRENT_BACKGROUND);
            let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
            uniform_list("palette-items", count, move |range, _, _| {
                range
                    .map(|i| {
                        let item = &items[i];
                        let keys = command_keys(item, &keymaps);
                        div()
                            .id(("palette-item", i))
                            .debug_selector(move || format!("palette-item-{i}"))
                            .flex()
                            .w_full()
                            .h(sz(ITEM_HEIGHT))
                            .px(sz(10.))
                            .items_center()
                            .cursor_pointer()
                            .when(i == index, |d| d.bg(current))
                            .hover(move |s| s.bg(hover))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                clicked_index.set(Some(i));
                            })
                            .child(item_content(
                                item, &workspace, &config, &theme, keys,
                            ))
                    })
                    .collect::<Vec<_>>()
            })
            .track_scroll(&self.scroll)
            .w_full()
            // only the visible rows are laid out: the list is as tall as its rows, capped
            .h(sz((ITEM_HEIGHT * count as f32).min(max_list)))
        };
        let content = div()
            .flex()
            .flex_col()
            .w_full()
            .min_h_0()
            .max_h(sz(max_list))
            .pb(sz(5.))
            .child(list)
            .when(count == 0, |d| {
                d.child(
                    div()
                        .flex()
                        .px(sz(10.))
                        .items_center()
                        .h(sz(ITEM_HEIGHT))
                        .child("No matching results"),
                )
            });

        // ---- preview ----
        let preview = frame.has_preview.then(|| {
            let p = &self.preview;
            div().relative().flex_grow(1.).min_h_0().child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(t.c(LapceColor::LAPCE_BORDER))
                    .bg(t.c(LapceColor::EDITOR_BACKGROUND))
                    .child(p.breadcrumbs.clone())
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_grow(1.)
                            .min_h_0()
                            .child(p.gutter.clone())
                            .child(
                                div()
                                    .flex_grow(1.)
                                    .min_w_0()
                                    .h_full()
                                    .child(p.view.clone()),
                            )
                            .child(p.find.clone()),
                    ),
            )
        });

        let width = config.ui.palette_width() as f32;
        let palette_box = div()
            .id("palette")
            .debug_selector(|| "palette".into())
            .flex()
            .flex_col()
            .w(sz(width))
            .max_w_full()
            .when(!frame.has_preview, |d| d.max_h_full())
            .when(frame.has_preview, |d| {
                d.h(sz((frame.layout_height - 10.0) as f32))
            })
            .mt(sz(4.))
            .border_1()
            .rounded(sz(6.))
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .bg(t.c(LapceColor::PALETTE_BACKGROUND))
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .occlude()
            // upstream `on_event_stop(PointerDown)`
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(input)
            .child(content)
            .children(preview);

        // the palette layer: full size, centered column, transparent to the pointer elsewhere
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .child(palette_box)
            .into_any_element()
    }
}
