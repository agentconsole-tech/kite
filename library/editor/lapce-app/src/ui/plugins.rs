//! The plugins panel and the plugin page (Phase 8.6): GPUI counterparts of Lapce's
//! `plugin_panel` / `installed_view` / `available_view` (lapce-app/src/panel/plugin_view.rs) and
//! `plugin_info_view` (lapce-app/src/plugin.rs), over the verbatim `PluginData`.
//!
//! - **Installed** (foldable): one row per installed volt, `ui_line_height * 3 + 10` tall: the
//!   icon (50 × 50 box, 5 padding, 5 top / 10 right margin), the bold name, the description,
//!   then the author and the state ("Disabled" when disabled globally or for the workspace,
//!   "Upgrade" when the latest version differs, else "v{version}") and the settings icon, whose
//!   click opens `plugin_controls` (upgrade / reload / enable / disable / uninstall). A click on
//!   the row opens the plugin page (`OpenVoltView`).
//! - **Available** (foldable): the "Search extensions" `TextInput` on `available.query_editor`
//!   (focused while `Focus::Panel(Plugin)`, a press gives it that focus; `PluginData` reloads
//!   the list as the query changes), then the same rows with author and an Install button
//!   ("Installed" / "Installing" / "Install", disabled for the first two). Reaching the end of
//!   the list loads the next page (`load_more_available`, upstream's 30px-from-the-end rule
//!   becomes "the last row is laid out").
//! - **Plugin page** ([`VoltView`], an editor tab child): a 150 × 150 icon, the name at 1.6 ×
//!   the UI font size, the description, "Repository: " + a web link, the dim author, then the
//!   version and the control button ("Installed ▼" / "Upgrade ▼" open `plugin_controls`,
//!   "Install" installs, "Installing" is disabled); a border, then the README (downloaded on a
//!   thread, parsed with Lapce's markdown, re-fetched when the config changes; "Loading README"
//!   until then). Images in the README are skipped, as upstream.
//! - Icons: an SVG string is rasterized at the exact size (full color), image bytes go through
//!   GPUI's image decoder, and no icon shows Lapce's `extra/images/volt.png`.
//!
//! Difference: upstream lays the page header out absolutely and widens the page to fit it; here
//! the header is a row whose text column wraps inside the page (max 800 − 2 × 60 padding).

use std::{
    rc::Rc,
    sync::{Arc, OnceLock},
};

use floem::{
    action::show_context_menu,
    ext_event::create_ext_action,
    reactive::{RwSignal, Scope, SignalGet, SignalUpdate, SignalWith, ViewTracker},
};
use gpui::{
    AnyElement, Context, Entity, FontWeight, Hsla, Image, ImageFormat, IntoElement,
    MouseButton, Render, Window, div, img, prelude::*, px, uniform_list,
};
use lapce_rpc::plugin::{VoltID, VoltInfo, VoltMetadata};

use crate::{
    command::InternalCommand,
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    markdown::{MarkdownContent, parse_markdown},
    panel::{data::PanelSection, kind::PanelKind, position::PanelPosition},
    plugin::{PluginData, PluginInfo, VoltIcon},
    ui::{
        components::{
            button::not_clickable_icon, icon::lapce_icon, rich_text::rich_text,
            web_link::web_link,
        },
        panel_section::{SectionHeight, foldable_section, sections},
        popups::measure,
        text_input::{TextInput, TextInputBuilder},
        theme::{Theme, sz},
    },
    window_tab::{Focus, WindowTabData},
};

pub const VOLT_DEFAULT_PNG: &[u8] = include_bytes!("../../../extra/images/volt.png");

/// GPUI's decoder needs the format: sniff the magic bytes (PNG is the fallback).
fn image_format(buf: &[u8]) -> ImageFormat {
    if buf.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ImageFormat::Jpeg
    } else if buf.starts_with(b"GIF8") {
        ImageFormat::Gif
    } else if buf.len() > 12 && &buf[0..4] == b"RIFF" && &buf[8..12] == b"WEBP" {
        ImageFormat::Webp
    } else if buf.starts_with(b"BM") {
        ImageFormat::Bmp
    } else {
        ImageFormat::Png
    }
}

/// Upstream's icon `dyn_container`: `size` is the inner size (the box minus its padding).
pub fn volt_icon(icon: &Option<VoltIcon>, size: f32) -> AnyElement {
    static DEFAULT: OnceLock<Arc<Image>> = OnceLock::new();
    match icon {
        None => img(DEFAULT
            .get_or_init(|| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    VOLT_DEFAULT_PNG.to_vec(),
                ))
            })
            .clone())
        .size(sz(size))
        .flex_none()
        .into_any_element(),
        Some(VoltIcon::Svg(svg)) => lapce_icon(svg, None, sz(size)),
        Some(VoltIcon::Img(buf)) => {
            img(Arc::new(Image::from_bytes(image_format(buf), buf.clone())))
                .size(sz(size))
                .flex_none()
                .into_any_element()
        }
    }
}

/// Lapce's primary button (`LAPCE_BUTTON_PRIMARY_*`, hover 0.8 / active 0.6 alpha, disabled
/// `EDITOR_DIM`).
fn primary_button(
    id: impl Into<gpui::ElementId>,
    t: &Theme,
    label: &'static str,
    padding_horiz: f32,
    disabled: bool,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let bg = t.c(LapceColor::LAPCE_BUTTON_PRIMARY_BACKGROUND);
    div()
        .id(id)
        .flex_none()
        .px(sz(padding_horiz))
        .rounded(sz(6.))
        .text_color(t.c(LapceColor::LAPCE_BUTTON_PRIMARY_FOREGROUND))
        .when(disabled, |d| d.bg(t.c(LapceColor::EDITOR_DIM)))
        .when(!disabled, move |d| {
            d.bg(bg)
                .cursor_pointer()
                .hover(move |s| s.bg(bg.opacity(0.8)))
                .active(move |s| s.bg(bg.opacity(0.6)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_click(window, cx);
                })
        })
        .child(label)
        .into_any_element()
}

/// One row's text block: bold name, description, then `bottom`.
fn row_text(name: String, description: String, bottom: AnyElement) -> AnyElement {
    let ellipsis = |s: String| {
        div()
            .w_full()
            .min_w_0()
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .child(s)
    };
    div()
        .flex()
        .flex_col()
        .flex_grow(1.)
        .flex_basis(px(0.))
        .min_w_0()
        .child(ellipsis(name).font_weight(FontWeight::BOLD))
        .child(ellipsis(description))
        .child(bottom)
        .into_any_element()
}

#[derive(Clone)]
struct InstalledRow {
    id: VoltID,
    meta: VoltMetadata,
    latest: VoltInfo,
    icon: Option<VoltIcon>,
    disabled: bool,
}

#[derive(Clone)]
struct AvailableRow {
    id: VoltID,
    info: VoltInfo,
    icon: Option<VoltIcon>,
    installing: bool,
    installed: bool,
}

struct Frame {
    config: Arc<LapceConfig>,
    line_height: f32,
    installed: Vec<InstalledRow>,
    available: Vec<AvailableRow>,
    installed_open: bool,
    available_open: bool,
}

pub struct PluginPanelView {
    tab: Rc<WindowTabData>,
    position: PanelPosition,
    input: Entity<TextInput>,
    tracker: ViewTracker,
}

impl PluginPanelView {
    pub fn new(
        tab: Rc<WindowTabData>,
        position: PanelPosition,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = tab.common.focus;
        let editor = tab.plugin.available.query_editor.clone();
        let input = cx.new(move |cx| {
            TextInputBuilder::new()
                .is_focused(move || focus.get() == Focus::Panel(PanelKind::Plugin))
                .build_editor(editor, cx)
                .placeholder(|| "Search extensions".to_string())
                .padding(10., 4.)
        });
        Self {
            tab,
            position,
            input,
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    fn read_frame(&self) -> Frame {
        let plugin = &self.tab.plugin;
        let disabled = plugin.disabled.get();
        let ws_disabled = plugin.workspace_disabled.get();
        let installed_ids = plugin.installed.get();
        let installed = installed_ids
            .iter()
            .map(|(id, v)| InstalledRow {
                id: id.clone(),
                meta: v.meta.get(),
                latest: v.latest.get(),
                icon: v.icon.get(),
                disabled: disabled.contains(id) || ws_disabled.contains(id),
            })
            .collect();
        let available = plugin
            .available
            .volts
            .get()
            .iter()
            .map(|(id, v)| AvailableRow {
                id: id.clone(),
                info: v.info.get(),
                icon: v.icon.get(),
                installing: v.installing.get(),
                installed: installed_ids.contains_key(id),
            })
            .collect();
        Frame {
            config: plugin.common.config.get(),
            line_height: plugin.common.ui_line_height.get() as f32,
            installed,
            available,
            installed_open: self
                .tab
                .panel
                .section_open(PanelSection::Installed)
                .get(),
            available_open: self
                .tab
                .panel
                .section_open(PanelSection::Available)
                .get(),
        }
    }

    /// Upstream `installed_view`.
    fn installed_list(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let rows = frame.installed.clone();
        let theme = t.clone();
        let plugin = self.tab.plugin.clone();
        let row_height = frame.line_height * 3. + 10.;
        let internal_command = self.tab.common.internal_command;
        uniform_list("plugins-installed", rows.len(), move |range, _, _| {
            let t = &theme;
            let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
            range
                .map(|i| {
                    let row = rows[i].clone();
                    let state = if row.disabled {
                        "Disabled".to_string()
                    } else if row.latest.version != row.meta.version {
                        "Upgrade".to_string()
                    } else {
                        format!("v{}", row.meta.version)
                    };
                    let (meta, latest) = (row.meta.clone(), row.latest.clone());
                    let plugin = plugin.clone();
                    let bottom = div()
                        .flex()
                        .w_full()
                        .items_center()
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .flex_grow(1.)
                                .flex_basis(px(0.))
                                .min_w_0()
                                .child(
                                    div()
                                        .min_w_0()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(row.meta.author.clone()),
                                )
                                .child(
                                    div()
                                        .debug_selector({
                                            let state = state.clone();
                                            move || {
                                                format!(
                                                    "plugin-installed-state-{i}-{state}"
                                                )
                                            }
                                        })
                                        .flex_none()
                                        .whitespace_nowrap()
                                        .child(state),
                                ),
                        )
                        .child(
                            div()
                                .id(("plugin-options", i))
                                .debug_selector(move || {
                                    format!("plugin-installed-options-{i}")
                                })
                                .pl(sz(6.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let menu = plugin
                                        .plugin_controls(meta.clone(), latest.clone());
                                    show_context_menu(menu, None);
                                })
                                .child(not_clickable_icon(
                                    ("plugin-options-icon", i),
                                    t,
                                    LapceIcons::SETTINGS,
                                    false,
                                    false,
                                    "Options",
                                )),
                        )
                        .into_any_element();
                    let volt_id = row.id.clone();
                    volt_row(
                        ("plugin-installed", i),
                        format!("plugin-installed-{i}"),
                        row_height,
                        hover,
                        &row.icon,
                        row_text(
                            row.meta.display_name.clone(),
                            row.meta.description.clone(),
                            bottom,
                        ),
                        move || {
                            internal_command.send(InternalCommand::OpenVoltView {
                                volt_id: volt_id.clone(),
                            })
                        },
                    )
                })
                .collect::<Vec<_>>()
        })
        .size_full()
        .into_any_element()
    }

    /// Upstream `available_view`.
    fn available_list(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let rows = frame.available.clone();
        let theme = t.clone();
        let plugin = self.tab.plugin.clone();
        let core_rpc = self.tab.proxy.core_rpc.clone();
        let row_height = frame.line_height * 3. + 10.;
        let internal_command = self.tab.common.internal_command;
        let focus = self.tab.common.focus;
        let count = rows.len();
        let list = uniform_list("plugins-available", count, move |range, _, app| {
            // upstream `on_scroll`: near the end, load the next page
            if count > 0 && range.end >= count {
                let (plugin, core_rpc) = (plugin.clone(), core_rpc.clone());
                app.defer(move |_| plugin.load_more_available(core_rpc));
            }
            let t = &theme;
            let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
            range
                .map(|i| {
                    let row = rows[i].clone();
                    let label = if row.installed {
                        "Installed"
                    } else if row.installing {
                        "Installing"
                    } else {
                        "Install"
                    };
                    let plugin = plugin.clone();
                    let info = row.info.clone();
                    let bottom = div()
                        .flex()
                        .w_full()
                        .items_center()
                        .child(
                            div()
                                .flex_grow(1.)
                                .flex_basis(px(0.))
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(row.info.author.clone()),
                        )
                        .child(
                            div()
                                .ml(sz(6.))
                                .debug_selector(move || {
                                    format!("plugin-install-{i}-{label}")
                                })
                                .child(primary_button(
                                    ("plugin-install", i),
                                    t,
                                    label,
                                    6.,
                                    row.installed || row.installing,
                                    move |_, _| plugin.install_volt(info.clone()),
                                )),
                        )
                        .into_any_element();
                    let volt_id = row.id.clone();
                    volt_row(
                        ("plugin-available", i),
                        format!("plugin-available-{i}"),
                        row_height,
                        hover,
                        &row.icon,
                        row_text(
                            row.info.display_name.clone(),
                            row.info.description.clone(),
                            bottom,
                        ),
                        move || {
                            internal_command.send(InternalCommand::OpenVoltView {
                                volt_id: volt_id.clone(),
                            })
                        },
                    )
                })
                .collect::<Vec<_>>()
        })
        .size_full();

        let search_box = div().w_full().p(sz(10.)).child(
            div()
                .id("plugin-search-box")
                .debug_selector(|| "plugin-search-box".into())
                .w_full()
                .cursor_text()
                .items_center()
                .overflow_hidden()
                .bg(t.c(LapceColor::EDITOR_BACKGROUND))
                .border_1()
                .rounded(sz(6.))
                .border_color(t.c(LapceColor::LAPCE_BORDER))
                .on_any_mouse_down(move |_, _, _| {
                    focus.set(Focus::Panel(PanelKind::Plugin));
                })
                .child(self.input.clone()),
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(search_box)
            .child(div().relative().flex_1().min_h_0().child(list))
            .into_any_element()
    }
}

/// The row frame shared by both lists: icon box, then the text block; a click opens the page.
fn volt_row(
    id: (&'static str, usize),
    selector: String,
    height: f32,
    hover: Hsla,
    icon: &Option<VoltIcon>,
    text: AnyElement,
    on_click: impl Fn() + 'static,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .flex()
        .w_full()
        .h(sz(height))
        .px(sz(10.))
        .py(sz(5.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on_click();
        })
        .child(
            div()
                .flex_none()
                .size(sz(50.))
                .mt(sz(5.))
                .mr(sz(10.))
                .p(sz(5.))
                .child(volt_icon(icon, 40.)),
        )
        .child(text)
        .into_any_element()
}

impl Render for PluginPanelView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let this = &*self;
            self.tracker.track(|| this.read_frame())
        };
        let t = Theme(frame.config.clone());
        let panel = self.tab.panel.clone();
        let installed = if frame.installed_open {
            self.installed_list(&frame, &t)
        } else {
            div().into_any_element()
        };
        let available = if frame.available_open {
            self.available_list(&frame, &t)
        } else {
            div().into_any_element()
        };
        let focus = self.tab.common.focus;
        sections(
            self.position,
            vec![
                foldable_section(
                    &t,
                    "installed",
                    "Installed",
                    panel.section_open(PanelSection::Installed),
                    SectionHeight::Flex,
                    self.position,
                    installed,
                )
                .into_any_element(),
                foldable_section(
                    &t,
                    "available",
                    "Available",
                    panel.section_open(PanelSection::Available),
                    SectionHeight::Flex,
                    self.position,
                    available,
                )
                .into_any_element(),
            ],
        )
        .debug_selector(|| "plugins".into())
        .line_height(gpui::relative(1.6))
        .text_color(t.c(LapceColor::PANEL_FOREGROUND))
        .on_any_mouse_down(move |_, _, _| {
            // upstream: the plugin panel's `KeyPressFocus` takes the keys once pressed
            if focus.get_untracked() != Focus::Panel(PanelKind::Plugin) {
                focus.set(Focus::Panel(PanelKind::Plugin));
            }
        })
    }
}

// ---------------------------------------------------------------------------------------------
// The plugin page
// ---------------------------------------------------------------------------------------------

/// Upstream `plugin_info` memo: (installed meta, info, icon, latest, installing).
fn plugin_info(plugin: &PluginData, volt: &VoltID) -> PluginInfo {
    plugin
        .installed
        .with(|volts| {
            volts.get(volt).map(|v| {
                (
                    Some(v.meta.get()),
                    v.meta.get().info(),
                    v.icon.get(),
                    Some(v.latest.get()),
                    None,
                )
            })
        })
        .or_else(|| {
            plugin.all.with(|volts| {
                volts.get(volt).map(|v| {
                    (None, v.info.get(), v.icon.get(), None, Some(v.installing))
                })
            })
        })
}

struct PageFrame {
    config: Arc<LapceConfig>,
    info: PluginInfo,
    installing: bool,
    readme: Option<Vec<MarkdownContent>>,
    width: f64,
}

/// Upstream `plugin_info_view`: an editor tab child.
pub struct VoltView {
    plugin: PluginData,
    volt: VoltID,
    scope: Scope,
    readme: RwSignal<Option<Vec<MarkdownContent>>>,
    /// What the README was last fetched for (upstream's effect reruns on config / info).
    fetched: Option<(usize, String)>,
    /// The page's content width (Lapce px), for the README text layouts.
    width: RwSignal<f64>,
    tracker: ViewTracker,
}

impl VoltView {
    pub fn new(tab: &WindowTabData, volt: VoltID, cx: &mut Context<Self>) -> Self {
        let scope = tab.scope.create_child();
        Self {
            plugin: tab.plugin.clone(),
            volt,
            readme: scope.create_rw_signal(None),
            width: scope.create_rw_signal(0.),
            scope,
            fetched: None,
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn volt(&self) -> &VoltID {
        &self.volt
    }

    /// Upstream's README effect: download on a thread, parse with the current config.
    fn fetch_readme(&mut self, config: &Arc<LapceConfig>, info: &VoltInfo) {
        let key = (Arc::as_ptr(config) as usize, info.version.clone());
        if self.fetched.as_ref() == Some(&key) {
            return;
        }
        self.fetched = Some(key);
        let readme = self.readme;
        let send = create_ext_action(self.scope, move |result| {
            if let Ok(md) = result {
                readme.set(Some(md));
            }
        });
        let (info, config) = (info.clone(), config.clone());
        std::thread::spawn(move || {
            send(PluginData::download_readme(&info, &config));
        });
    }
}

impl Drop for VoltView {
    fn drop(&mut self) {
        self.scope.dispose();
    }
}

impl Render for VoltView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let frame = {
            let (plugin, volt, readme, width) =
                (&self.plugin, &self.volt, self.readme, self.width);
            self.tracker.track(|| {
                let info = plugin_info(plugin, volt);
                let installing = info
                    .as_ref()
                    .and_then(|(_, _, _, _, i)| i.map(|i| i.get()))
                    .unwrap_or(false);
                PageFrame {
                    config: plugin.common.config.get(),
                    info,
                    installing,
                    readme: readme.get(),
                    width: width.get(),
                }
            })
        };
        let t = Theme(frame.config.clone());
        if let Some((_, info, ..)) = &frame.info {
            self.fetch_readme(&frame.config, info);
        }
        let Some((meta, info, icon, latest, _)) = frame.info.clone() else {
            return div()
                .debug_selector(|| "volt-view".into())
                .size_full()
                .into_any_element();
        };
        let config = &frame.config;
        let internal_command = self.plugin.common.internal_command;

        // upstream `version_view`
        let control = match &latest {
            Some(l) if l.version == info.version => "Installed ▼",
            Some(_) => "Upgrade ▼",
            None if frame.installing => "Installing",
            None => "Install",
        };
        let plugin = self.plugin.clone();
        let version = div()
            .flex()
            .items_center()
            .child(format!("v{}", info.version))
            .child(
                div()
                    .ml(sz(10.))
                    .debug_selector(move || format!("volt-view-control-{control}"))
                    .child(primary_button(
                        "volt-view-control",
                        &t,
                        control,
                        10.,
                        frame.installing,
                        {
                            let info = info.clone();
                            move |_, _| match &meta {
                                Some(meta) => {
                                    let menu = plugin.plugin_controls(
                                        meta.clone(),
                                        latest
                                            .clone()
                                            .unwrap_or_else(|| info.clone()),
                                    );
                                    show_context_menu(menu, None);
                                }
                                None => plugin.install_volt(info.clone()),
                            }
                        },
                    )),
            );

        let repo = info.repository.clone().unwrap_or_default();
        let header = div()
            .flex()
            .w_full()
            .child(
                div()
                    .flex_none()
                    .size(sz(150.))
                    .p(sz(20.))
                    .child(volt_icon(&icon, 110.)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .line_height(gpui::relative(1.6))
                    .child(
                        div()
                            .debug_selector(|| "volt-view-name".into())
                            .font_weight(FontWeight::BOLD)
                            .text_size(sz(
                                (config.ui.font_size() as f32 * 1.6).round()
                            ))
                            .child(info.display_name.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(|| "volt-view-description".into())
                            .child(info.description.clone()),
                    )
                    .child(div().flex().child("Repository: ").child(web_link(
                        "volt-view-repo",
                        repo.clone(),
                        repo,
                        t.c(LapceColor::EDITOR_LINK),
                        internal_command,
                    )))
                    .child(
                        div()
                            .text_color(t.c(LapceColor::EDITOR_DIM))
                            .child(info.author.clone()),
                    )
                    .child(version),
            );

        let border = t.c(LapceColor::LAPCE_BORDER);
        let readme = frame
            .readme
            .clone()
            .unwrap_or_else(|| parse_markdown("Loading README", 2.0, config));
        let width = (frame.width as f32).max(100.);
        let blocks = readme.into_iter().map(|content| match content {
            MarkdownContent::Text(layout) => div()
                .w_full()
                .child(rich_text(&layout, width))
                .into_any_element(),
            MarkdownContent::Image { .. } => div().into_any_element(),
            MarkdownContent::Separator => div()
                .w_full()
                .my(sz(5.))
                .h(px(1.))
                .bg(border)
                .into_any_element(),
        });
        let width_signal = self.width;
        div()
            .id("volt-view")
            .debug_selector(|| "volt-view".into())
            .size_full()
            .overflow_y_scroll()
            .flex()
            .justify_center()
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(sz(800.))
                    .p(sz(60.))
                    .h_auto()
                    .child(header)
                    .child(div().my(sz(6.)).h(px(1.)).w_full().bg(border))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .w_full()
                            .debug_selector(|| "volt-view-readme".into())
                            .child(measure(move |rect| {
                                if width_signal.get_untracked() != rect.width() {
                                    width_signal.set(rect.width());
                                }
                            }))
                            .children(blocks),
                    ),
            )
            .into_any_element()
    }
}
