//! The settings editor and the theme color editor (Phase 9.3): GPUI counterparts of Lapce's
//! `settings_view` / `settings_item_view` / `dropdown_view` / `dropdown_scroll` and
//! `theme_color_settings_view` / `color_section_list` (lapce-app/src/settings.rs), over the
//! verbatim `SettingsData` (`crate::settings`). Both are editor tab children.
//!
//! **Settings** (`SettingsView`):
//! - left, 200px, bordered: the switcher. One row per kind (Core, Editor, UI, Terminal), then
//!   "Plugin Settings" and one indented row per plugin with settings (hidden without any). The
//!   row of the section at the top of the list (scroll + 30) is highlighted; a click scrolls its
//!   header to the top.
//! - right: the "Search Settings" input (focused on open), then the items (filtered by the
//!   search text, headers always shown). A header: the kind, bold, 2× line height,
//!   `PANEL_BACKGROUND`. An item: the bold name and the description, then its control:
//!   - text / number: a 300px `TextInput`; 500ms after the last edit the value is written to
//!     `settings.toml` (`LapceConfig::update_file`; numbers must parse)
//!   - bool: a checkbox before the description; a click on the description toggles and writes
//!   - dropdown: a 250px box with the current value and an arrow (a close icon while open); the
//!     list opens below it (above when there is no room), max 200px, and a pick writes it
//! - Config reloads rebuild the items (upstream's effect); inputs are kept per (kind, name,
//!   value), like upstream's `dyn_stack` keys.
//!
//! **Theme colors** (`ThemeColorSettingsView`): the "Search Settings" input, then "Base Colors",
//! "Syntax Colors" and "UI Colors": per key (filtered by the search text) the name (as wide as the
//! widest key), a 150px input with the theme's value (kept in sync with the config), a color
//! swatch and "Reset" while the value differs from the default theme. 500ms after an edit the
//! value is written to `color-theme.<kind>` (or reset when it equals the default).
//!
//! Differences: the theme color rows are one virtual list, so section headers take a row's
//! height; item max widths are left to the editor width.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc, time::Duration};

use floem::{
    action::{TimerToken, exec_after},
    peniko::kurbo::Point,
    reactive::{RwSignal, Scope, SignalGet, SignalUpdate, SignalWith, ViewTracker},
    text::{Attrs, AttrsList, FamilyOwned, TextLayout},
};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, MouseButton, Render,
    ScrollHandle, Window, anchored, canvas, deferred, div, point, prelude::*, px,
    uniform_list,
};
use lapce_core::buffer::rope_text::RopeText;
use lapce_xi_rope::Rope;

use crate::{
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    main_split::Editors,
    settings::{SettingsData, SettingsItem, SettingsValue},
    ui::{
        components::{checkbox::checkbox, icon::lapce_icon},
        text_input::{TextInput, TextInputBuilder},
        theme::{Theme, sz},
    },
    window_tab::{CommonData, WindowTabData},
};

/// Upstream's 500ms debounced write of an input's text (`settings_item_view`'s effect).
fn debounce_write(
    scope: Scope,
    input: &TextInput,
    on_settle: impl Fn(String) + 'static,
) {
    let doc = input.doc_signal();
    let timer = scope.create_rw_signal(TimerToken::INVALID);
    let on_settle = Rc::new(on_settle);
    scope.create_effect(move |last| {
        let doc = doc.get_untracked();
        let rev = doc.buffer.with(|b| b.rev());
        if last.is_none() || last == Some(rev) {
            return rev;
        }
        let buffer = doc.buffer;
        let on_settle = on_settle.clone();
        let token = exec_after(Duration::from_millis(500), move |token| {
            let Some(timer) = timer.try_get_untracked() else {
                return;
            };
            if timer != token {
                return;
            }
            on_settle(buffer.with_untracked(|b| b.to_string()));
        });
        timer.set(token);
        rev
    });
}

/// `toml_edit` value of a setting (upstream's per-type serialization).
fn toml_value(item_value: &SettingsValue, value: &str) -> Option<toml_edit::Value> {
    // FIXME (upstream): Figure out how to block certain keys in inputs
    let value = value.trim();
    match item_value {
        SettingsValue::Float(_) => value.parse::<f64>().ok().and_then(|v| {
            serde::Serialize::serialize(&v, toml_edit::ser::ValueSerializer::new())
                .ok()
        }),
        SettingsValue::Integer(_) => value.parse::<i64>().ok().and_then(|v| {
            serde::Serialize::serialize(&v, toml_edit::ser::ValueSerializer::new())
                .ok()
        }),
        _ => serde::Serialize::serialize(
            &value,
            toml_edit::ser::ValueSerializer::new(),
        )
        .ok(),
    }
}

/// Records an element's window y (px) into `set`, every frame.
fn measure_y(set: impl Fn(f32) + 'static) -> impl IntoElement {
    canvas(
        move |bounds, _, _| set(f32::from(bounds.origin.y)),
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

struct ItemInput {
    scope: Scope,
    input: Entity<TextInput>,
}

impl Drop for ItemInput {
    fn drop(&mut self) {
        self.scope.dispose();
    }
}

struct Frame {
    config: Arc<LapceConfig>,
    items: im::Vector<SettingsItem>,
    kinds: im::Vector<(String, RwSignal<Point>)>,
    plugin_kinds: im::Vector<(String, RwSignal<Point>)>,
}

type ItemKey = (String, String, String);

pub struct SettingsView {
    scope: Scope,
    data: SettingsData,
    editors: Editors,
    common: Rc<CommonData>,
    search: Entity<TextInput>,
    inputs: HashMap<ItemKey, ItemInput>,
    /// Bool items toggled here (upstream's `checked` signal), by (kind, field).
    checked: HashMap<(String, String), bool>,
    /// Dropdown values picked here (upstream's `current_value`), by (kind, field).
    picked: HashMap<(String, String), String>,
    /// The open dropdown (kind, field).
    expanded: Option<(String, String)>,
    scroll: ScrollHandle,
    /// The list's window y, for header positions relative to it.
    list_y: Rc<std::cell::Cell<f32>>,
    tracker: ViewTracker,
}

impl SettingsView {
    pub fn new(tab: &WindowTabData, cx: &mut Context<Self>) -> Self {
        let scope = tab.scope.create_child();
        let common = tab.common.clone();
        let editors = tab.main_split.editors;
        let data = SettingsData::new(scope, tab.plugin.installed, common.clone());
        let search = cx.new(|cx| {
            TextInputBuilder::new()
                .build(scope, editors, common.clone(), cx)
                .placeholder(|| "Search Settings".to_string())
                .keyboard_navigable()
                .request_focus()
        });

        // upstream's filter effect
        let doc = search.read(cx).doc_signal();
        let (items, plugin_items, filtered) =
            (data.items, data.plugin_items, data.filtered_items);
        scope.create_effect(move |_| {
            let doc = doc.get();
            let pattern = doc.buffer.with(|b| b.to_string().to_lowercase());
            let plugin_items = plugin_items.get();
            let mut items = items.get();
            if pattern.is_empty() {
                items.extend(plugin_items);
                filtered.set(items);
                return;
            }
            let mut filtered_items = im::Vector::new();
            for item in &items {
                if item.header || item.filter_text.contains(&pattern) {
                    filtered_items.push_back(item.clone());
                }
            }
            for item in plugin_items {
                if item.header || item.filter_text.contains(&pattern) {
                    filtered_items.push_back(item);
                }
            }
            filtered.set(filtered_items);
        });

        Self {
            scope,
            data,
            editors,
            common,
            search,
            inputs: HashMap::new(),
            checked: HashMap::new(),
            picked: HashMap::new(),
            expanded: None,
            scroll: ScrollHandle::new(),
            list_y: Rc::default(),
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn search(&self) -> &Entity<TextInput> {
        &self.search
    }

    /// The input of a text / number item (tests).
    pub fn input_for(&self, kind: &str, field: &str) -> Option<Entity<TextInput>> {
        let key = self.data.filtered_items.with_untracked(|items| {
            items
                .iter()
                .find(|i| i.kind == kind && i.field == field)
                .map(key_of)
        })?;
        self.inputs.get(&key).map(|i| i.input.clone())
    }

    fn input(
        &mut self,
        item: &SettingsItem,
        value: String,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let key = key_of(item);
        if let Some(i) = self.inputs.get(&key) {
            return i.input.clone();
        }
        let scope = self.scope.create_child();
        let (editors, common) = (self.editors, self.common.clone());
        let input = cx.new(|cx| {
            TextInputBuilder::new()
                .value(value)
                .build(scope, editors, common, cx)
                .keyboard_navigable()
        });
        let (kind, field, item_value) =
            (item.kind.clone(), item.field.clone(), item.value.clone());
        debounce_write(scope, input.read(cx), move |value| {
            if let Some(value) = toml_value(&item_value, &value) {
                LapceConfig::update_file(&kind, &field, value);
            }
        });
        self.inputs.insert(
            key,
            ItemInput {
                scope,
                input: input.clone(),
            },
        );
        input
    }

    /// Upstream `settings_item_view`.
    fn item(
        &mut self,
        i: usize,
        item: &SettingsItem,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let config = &t.0;
        let font_size = config.ui.font_size() as f32;
        if item.header {
            let pos = item.pos;
            let list_y = self.list_y.clone();
            return div()
                .relative()
                .w_full()
                .py(sz(10.))
                .debug_selector({
                    let kind = item.kind.clone();
                    move || format!("settings-header-{kind}")
                })
                .child(measure_y(move |y| {
                    let p = Point::new(0., (y - list_y.get()) as f64);
                    if pos.get_untracked() != p {
                        pos.set(p);
                    }
                }))
                .child(
                    div()
                        .w_full()
                        .px(sz(10.))
                        .line_height(gpui::relative(2.))
                        .font_weight(FontWeight::BOLD)
                        .text_size(sz(font_size + 2.))
                        .bg(t.c(LapceColor::PANEL_BACKGROUND))
                        .child(item.kind.clone()),
                )
                .into_any_element();
        }
        let key = (item.kind.clone(), item.field.clone());
        let selector = format!("settings-item-{}-{}", item.kind, item.field);
        let name = div()
            .w_full()
            .min_w_0()
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .font_weight(FontWeight::BOLD)
            .line_height(gpui::relative(1.8))
            .text_size(sz(font_size + 1.))
            .child(item.name.clone());
        let is_ticked = match &item.value {
            SettingsValue::Bool(b) => {
                Some(self.checked.get(&key).copied().unwrap_or(*b))
            }
            _ => None,
        };
        let description = div()
            .relative()
            .w_full()
            .child(
                div()
                    .line_height(gpui::relative(1.8))
                    .when(is_ticked.is_some(), |d| d.ml(sz(font_size + 8.)))
                    .child(item.description.clone()),
            )
            .when_some(is_ticked, |d, checked| {
                let (kind, field) = key.clone();
                d.child(
                    div()
                        .id(("settings-check", i))
                        .debug_selector({
                            let selector = selector.clone();
                            move || format!("{selector}-check-{checked}")
                        })
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let value = !checked;
                            this.checked
                                .insert((kind.clone(), field.clone()), value);
                            if let Ok(v) = serde::Serialize::serialize(
                                &value,
                                toml_edit::ser::ValueSerializer::new(),
                            ) {
                                LapceConfig::update_file(&kind, &field, v);
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .line_height(gpui::relative(1.8))
                                .child(checkbox(t, checked))
                                .child(" "),
                        ),
                )
            });

        let control: Option<AnyElement> = match &item.value {
            SettingsValue::Float(n) => Some(n.to_string()),
            SettingsValue::Integer(n) => Some(n.to_string()),
            SettingsValue::String(s) => Some(s.to_string()),
            _ => None,
        }
        .map(|value| {
            let input = self.input(item, value, cx);
            div()
                .w(sz(300.))
                .border_1()
                .rounded(sz(6.))
                .border_color(t.c(LapceColor::LAPCE_BORDER))
                .debug_selector({
                    let selector = selector.clone();
                    move || format!("{selector}-input")
                })
                .child(input)
                .into_any_element()
        })
        .or_else(|| match &item.value {
            SettingsValue::Dropdown(dropdown) => {
                Some(self.dropdown(i, item, dropdown, &selector, t, cx))
            }
            _ => None,
        });

        div()
            .flex()
            .flex_col()
            .w_full()
            .py(sz(10.))
            .debug_selector(move || selector.clone())
            .child(name)
            .child(description)
            .children(control.map(|c| div().mt(sz(6.)).child(c)))
            .into_any_element()
    }

    /// Upstream `dropdown_view` + `dropdown_scroll`.
    fn dropdown(
        &mut self,
        i: usize,
        item: &SettingsItem,
        dropdown: &crate::config::DropdownInfo,
        selector: &str,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let config = &t.0;
        let key = (item.kind.clone(), item.field.clone());
        let current = self.picked.get(&key).cloned().unwrap_or_else(|| {
            dropdown
                .items
                .get(dropdown.active_index)
                .or_else(|| dropdown.items.last())
                .map(|s| s.to_string())
                .unwrap_or_default()
        });
        let expanded = self.expanded.as_ref() == Some(&key);
        let toggle_key = key.clone();
        let button = div()
            .id(("settings-dropdown", i))
            .debug_selector({
                let selector = selector.to_string();
                move || format!("{selector}-dropdown")
            })
            .flex()
            .items_center()
            .w(sz(250.))
            .cursor_pointer()
            .border_1()
            .rounded(sz(6.))
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .line_height(gpui::relative(1.8))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.expanded = if this.expanded.as_ref() == Some(&toggle_key) {
                    None
                } else {
                    Some(toggle_key.clone())
                };
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(sz(10.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(current),
            )
            .child(div().pr(sz(4.)).child(lapce_icon(
                &config.ui_svg(if expanded {
                    LapceIcons::CLOSE
                } else {
                    LapceIcons::DROPDOWN_ARROW
                }),
                Some(t.c(LapceColor::LAPCE_ICON_ACTIVE)),
                t.icon_size(),
            )));
        if !expanded {
            return button.into_any_element();
        }
        let hover = t.c(LapceColor::PANEL_HOVERED_BACKGROUND);
        let rows = dropdown.items.iter().enumerate().map(|(n, value)| {
            let (kind, field) = key.clone();
            let value = value.to_string();
            div()
                .id(("settings-dropdown-item", n))
                .debug_selector({
                    let selector = selector.to_string();
                    move || format!("{selector}-option-{n}")
                })
                .px(sz(10.))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener({
                    let value = value.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.picked
                            .insert((kind.clone(), field.clone()), value.clone());
                        if let Ok(v) = serde::Serialize::serialize(
                            &value,
                            toml_edit::ser::ValueSerializer::new(),
                        ) {
                            LapceConfig::update_file(&kind, &field, v);
                        }
                        this.expanded = None;
                        cx.notify();
                    }
                }))
                .child(value)
        });
        let list = div()
            .id("settings-dropdown-list")
            .occlude()
            .w(sz(250.))
            .max_h(sz(200.))
            .overflow_y_scroll()
            .line_height(gpui::relative(1.8))
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .bg(t.c(LapceColor::EDITOR_BACKGROUND))
            .border_1()
            .rounded(sz(6.))
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .shadow(vec![gpui::BoxShadow {
                color: t.c(LapceColor::LAPCE_DROPDOWN_SHADOW),
                offset: point(px(0.), px(0.)),
                blur_radius: px(3.),
                spread_radius: px(0.),
                inset: false,
            }])
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                // upstream: losing focus closes the list
                this.expanded = None;
                cx.notify();
            }))
            .children(rows);
        div()
            .flex()
            .flex_col()
            .child(button)
            .child(deferred(
                anchored()
                    .snap_to_window_with_margin(px(5.))
                    .child(div().mt(px(-1.)).child(list)),
            ))
            .into_any_element()
    }

    /// Upstream `switcher`.
    fn switcher(&self, frame: &Frame, t: &Theme) -> AnyElement {
        let scroll_y = f32::from(-self.scroll.offset().y) as f64 + 30.0;
        let current = frame
            .plugin_kinds
            .iter()
            .rev()
            .chain(frame.kinds.iter().rev())
            .find(|(_, pos)| pos.get_untracked().y < scroll_y)
            .or(frame.kinds.front())
            .map(|(k, _)| k.clone())
            .unwrap_or_default();
        let (hover, pressed, current_bg) = (
            t.c(LapceColor::PANEL_HOVERED_BACKGROUND),
            t.c(LapceColor::PANEL_HOVERED_ACTIVE_BACKGROUND),
            t.c(LapceColor::PANEL_CURRENT_BACKGROUND),
        );
        let row = |k: String, pos: Option<RwSignal<Point>>, margin: f32| {
            let scroll = self.scroll.clone();
            let is_current = k == current;
            div()
                .id(gpui::SharedString::from(format!("settings-kind-{k}")))
                .debug_selector({
                    let k = k.clone();
                    move || format!("settings-kind-{k}")
                })
                .w_full()
                .px(sz(20.))
                .cursor_pointer()
                .when(is_current, |d| d.bg(current_bg))
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(pressed))
                .on_click(move |_, window, _| {
                    if let Some(pos) = pos {
                        let y = pos.get_untracked().y as f32;
                        scroll.set_offset(point(px(0.), px(-y)));
                        window.refresh();
                    }
                })
                .child(
                    div()
                        .pl(sz(margin))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(k),
                )
        };
        let kinds = frame
            .kinds
            .iter()
            .map(|(k, pos)| row(k.clone(), Some(*pos), 0.));
        let plugins = (!frame.plugin_kinds.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .w_full()
                .child(row(
                    "Plugin Settings".into(),
                    frame.plugin_kinds.front().map(|(_, p)| *p),
                    0.,
                ))
                .children(
                    frame
                        .plugin_kinds
                        .iter()
                        .map(|(k, pos)| row(k.clone(), Some(*pos), 10.)),
                )
        });
        div()
            .flex()
            .flex_col()
            .w_full()
            .py(sz(20.))
            .line_height(gpui::relative(1.8))
            .text_size(sz(t.0.ui.font_size() as f32 + 1.))
            .children(kinds)
            .children(plugins)
            .into_any_element()
    }
}

fn key_of(item: &SettingsItem) -> ItemKey {
    (
        item.kind.clone(),
        item.name.clone(),
        item.serde_value.to_string(),
    )
}

impl Drop for SettingsView {
    fn drop(&mut self) {
        self.inputs.clear();
        self.scope.dispose();
    }
}

impl Render for SettingsView {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let frame = {
            let data = &self.data;
            self.tracker.track(|| Frame {
                config: data.common.config.get(),
                items: data.filtered_items.get(),
                kinds: data.kinds.get(),
                plugin_kinds: data.plugin_kinds.get(),
            })
        };
        let t = Theme(frame.config.clone());
        // inputs whose (kind, name, value) is gone go (upstream: `dyn_stack` keys)
        let keys: Vec<ItemKey> = frame.items.iter().map(key_of).collect();
        self.inputs.retain(|k, _| keys.contains(k));

        let items: Vec<AnyElement> = frame
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| self.item(i, item, &t, cx))
            .collect();
        let list_y = self.list_y.clone();
        let border = t.c(LapceColor::LAPCE_BORDER);
        div()
            .id("settings")
            .debug_selector(|| "settings".into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .child(
                div()
                    .id("settings-switcher")
                    .flex_none()
                    .w(sz(200.))
                    .h_full()
                    .border_r_1()
                    .border_color(border)
                    .overflow_y_scroll()
                    .child(self.switcher(&frame, &t)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div().px(sz(50.)).py(sz(20.)).child(
                            div()
                                .w_full()
                                .rounded(sz(6.))
                                .border_1()
                                .border_color(border)
                                .debug_selector(|| "settings-search".into())
                                .child(self.search.clone()),
                        ),
                    )
                    .child(
                        div()
                            .id("settings-list")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .flex_col()
                                    .px(sz(50.))
                                    .child(measure_y(move |y| list_y.set(y)))
                                    .children(items),
                            ),
                    ),
            )
    }
}

// ---------------------------------------------------------------------------------------------
// Theme colors
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
enum ColorRow {
    Header(&'static str),
    Color { kind: &'static str, key: String },
}

struct ColorFrame {
    config: Arc<LapceConfig>,
    rows: Vec<ColorRow>,
    text_height: f32,
    max_width: f32,
}

type Inputs = Rc<RefCell<HashMap<(&'static str, String), ItemInput>>>;

pub struct ThemeColorSettingsView {
    scope: Scope,
    editors: Editors,
    common: Rc<CommonData>,
    search: Entity<TextInput>,
    inputs: Inputs,
    tracker: ViewTracker,
}

/// The theme's value of a color key (`color_theme.<kind>`).
fn theme_value(config: &LapceConfig, kind: &str, key: &str) -> Option<String> {
    match kind {
        "base" => config.color_theme.base.get(key),
        "ui" => config.color_theme.ui.get(key),
        "syntax" => config.color_theme.syntax.get(key),
        _ => None,
    }
    .cloned()
}

fn default_value(config: &LapceConfig, kind: &str, key: &str) -> Option<String> {
    let theme = config.default_color_theme();
    match kind {
        "base" => theme.base.get(key),
        "ui" => theme.ui.get(key),
        "syntax" => theme.syntax.get(key),
        _ => None,
    }
    .cloned()
}

impl ThemeColorSettingsView {
    pub fn new(tab: &WindowTabData, cx: &mut Context<Self>) -> Self {
        let scope = tab.scope.create_child();
        let (editors, common) = (tab.main_split.editors, tab.common.clone());
        let search = cx.new(|cx| {
            TextInputBuilder::new()
                .build(scope, editors, common.clone(), cx)
                .placeholder(|| "Search Settings".to_string())
                .keyboard_navigable()
                .request_focus()
        });
        Self {
            scope,
            editors,
            common,
            search,
            inputs: Rc::default(),
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn search(&self) -> &Entity<TextInput> {
        &self.search
    }

    /// The input of a color key, once its row was laid out (tests).
    pub fn input_for(&self, kind: &str, key: &str) -> Option<Entity<TextInput>> {
        self.inputs
            .borrow()
            .iter()
            .find(|((k, n), _)| *k == kind && n == key)
            .map(|(_, i)| i.input.clone())
    }

    fn read_frame(&self, search: &str) -> ColorFrame {
        let config = self.common.config.get();
        // upstream `text_height` / `max_width` memos, measured the same way
        let family: Vec<FamilyOwned> =
            FamilyOwned::parse_list(&config.ui.font_family).collect();
        let attrs = Attrs::new()
            .family(&family)
            .font_size(config.ui.font_size() as f32);
        let attrs_list = AttrsList::new(attrs);
        let mut layout = TextLayout::new();
        layout.set_text("W", attrs_list.clone(), None);
        let text_height = layout.size().height as f32;
        let mut max_width = 0.0f32;
        for key in config
            .color_theme
            .ui
            .keys()
            .chain(config.color_theme.syntax.keys())
        {
            layout.set_text(key, attrs_list.clone(), None);
            max_width = max_width.max(layout.size().width as f32);
        }
        let mut rows = Vec::new();
        for (kind, header) in [
            ("base", "Base Colors"),
            ("syntax", "Syntax Colors"),
            ("ui", "UI Colors"),
        ] {
            rows.push(ColorRow::Header(header));
            let mut keys: Vec<String> = match kind {
                "base" => config.color_theme.base.0.keys().cloned().collect(),
                "syntax" => config.color_theme.syntax.keys().cloned().collect(),
                _ => config.color_theme.ui.keys().cloned().collect(),
            };
            keys.sort();
            rows.extend(
                keys.into_iter()
                    .filter(|k| k.contains(search))
                    .map(|key| ColorRow::Color { kind, key }),
            );
        }
        ColorFrame {
            config,
            rows,
            text_height,
            max_width,
        }
    }
}

/// An input for a color key: kept in sync with the config, writes 500ms after an edit.
fn color_input(
    parent: Scope,
    editors: Editors,
    common: Rc<CommonData>,
    kind: &'static str,
    key: String,
    value: String,
    app: &mut App,
) -> ItemInput {
    let scope = parent.create_child();
    let config = common.config;
    let input = app.new(|cx| {
        TextInputBuilder::new()
            .value(value)
            .build(scope, editors, common, cx)
            .keyboard_navigable()
    });
    {
        let doc = input.read(app).doc_signal();
        let key = key.clone();
        scope.create_effect(move |_| {
            let doc = doc.get_untracked();
            let config = config.get();
            let current = doc.buffer.with_untracked(|b| b.to_string());
            if let Some(value) = theme_value(&config, kind, &key)
                && value != current
            {
                doc.reload(Rope::from(value), true);
            }
        });
    }
    debounce_write(scope, input.read(app), move |value| {
        let config = config.get_untracked();
        let parent = format!("color-theme.{kind}");
        if default_value(&config, kind, &key).as_ref() != Some(&value) {
            if let Ok(v) = serde::Serialize::serialize(
                &value,
                toml_edit::ser::ValueSerializer::new(),
            ) {
                LapceConfig::update_file(&parent, &key, v);
            }
        } else {
            LapceConfig::reset_setting(&parent, &key);
        }
    });
    ItemInput { scope, input }
}

impl Drop for ThemeColorSettingsView {
    fn drop(&mut self) {
        self.inputs.borrow_mut().clear();
        self.scope.dispose();
    }
}

impl Render for ThemeColorSettingsView {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let doc = self.search.read(cx).doc_signal();
        let frame = {
            let this = &*self;
            self.tracker.track(|| {
                let search = doc.get().buffer.with(|b| b.text().to_string());
                this.read_frame(&search)
            })
        };
        let t = Theme(frame.config.clone());
        let row_height = frame.text_height + 24.;
        let rows = frame.rows.clone();
        let (scope, editors, common, inputs) = (
            self.scope,
            self.editors,
            self.common.clone(),
            self.inputs.clone(),
        );
        // inputs for keys no longer listed go
        inputs.borrow_mut().retain(|(kind, key), _| {
            rows.iter().any(|r| {
                matches!(r, ColorRow::Color { kind: k, key: n } if k == kind && n == key)
            })
        });
        let theme = t.clone();
        let (max_width, text_height) = (frame.max_width, frame.text_height);
        let list = uniform_list("theme-colors", rows.len(), move |range, _, app| {
            let t = &theme;
            let config = &t.0;
            range
                .map(|i| match &rows[i] {
                    ColorRow::Header(name) => div()
                        .h(sz(row_height))
                        .flex()
                        .items_end()
                        .mx(sz(20.))
                        .font_weight(FontWeight::BOLD)
                        .line_height(gpui::relative(2.))
                        .child(*name)
                        .into_any_element(),
                    ColorRow::Color { kind, key } => {
                        let kind: &'static str = kind;
                        let input = {
                            let mut map = inputs.borrow_mut();
                            map.entry((kind, key.clone()))
                                .or_insert_with(|| {
                                    color_input(
                                        scope,
                                        editors,
                                        common.clone(),
                                        kind,
                                        key.clone(),
                                        theme_value(config, kind, key)
                                            .unwrap_or_default(),
                                        app,
                                    )
                                })
                                .input
                                .clone()
                        };
                        let content = input
                            .read(app)
                            .doc()
                            .buffer
                            .with_untracked(|b| b.to_string());
                        let same = default_value(config, kind, key).as_ref()
                            == Some(&content);
                        let swatch = match kind {
                            "base" => config.color.base.get(key),
                            "ui" => config.color.ui.get(key).copied(),
                            "syntax" => config.color.syntax.get(key).copied(),
                            _ => None,
                        }
                        .map(crate::ui::to_hsla)
                        .unwrap_or_else(|| t.c(LapceColor::EDITOR_FOREGROUND));
                        let reset_key = key.clone();
                        div()
                            .h(sz(row_height))
                            .flex()
                            .items_center()
                            .pr(sz(20.))
                            .debug_selector({
                                let key = key.clone();
                                move || format!("theme-color-{kind}-{key}")
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .w(sz(max_width))
                                    .ml(sz(20.))
                                    .mr(sz(10.))
                                    .whitespace_nowrap()
                                    .child(key.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w(sz(150.))
                                    .my(sz(6.))
                                    .border_1()
                                    .rounded(sz(6.))
                                    .border_color(t.c(LapceColor::LAPCE_BORDER))
                                    .child(input),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .size(sz(text_height + 12.))
                                    .ml(sz(10.))
                                    .border_1()
                                    .rounded(sz(6.))
                                    .border_color(t.c(LapceColor::LAPCE_BORDER))
                                    .bg(swatch),
                            )
                            .when(!same, |d| {
                                let pressed = t.c(LapceColor::PANEL_BACKGROUND);
                                d.child(
                                    div()
                                        .id(gpui::SharedString::from(format!(
                                            "theme-color-reset-{kind}-{reset_key}"
                                        )))
                                        .debug_selector({
                                            let key = reset_key.clone();
                                            move || {
                                                format!(
                                                    "theme-color-reset-{kind}-{key}"
                                                )
                                            }
                                        })
                                        .ml(sz(10.))
                                        .p(sz(6.))
                                        .cursor_pointer()
                                        .border_1()
                                        .rounded(sz(6.))
                                        .border_color(t.c(LapceColor::LAPCE_BORDER))
                                        .active(move |s| s.bg(pressed))
                                        .on_click(move |_, _, _| {
                                            LapceConfig::reset_setting(
                                                &format!("color-theme.{kind}"),
                                                &reset_key,
                                            );
                                        })
                                        .child("Reset"),
                                )
                            })
                            .into_any_element()
                    }
                })
                .collect::<Vec<_>>()
        })
        .flex_1();

        div()
            .id("theme-color-settings")
            .debug_selector(|| "theme-color-settings".into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .child(
                div().p(sz(20.)).child(
                    div()
                        .w_full()
                        .rounded(sz(6.))
                        .border_1()
                        .border_color(t.c(LapceColor::LAPCE_BORDER))
                        .child(self.search.clone()),
                ),
            )
            .child(list)
            .on_mouse_down(MouseButton::Left, |_, _, _| {})
    }
}
