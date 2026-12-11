//! The keymap editor (Phase 9.4): GPUI counterpart of Lapce's `keymap_view` and
//! `keyboard_picker_view` (lapce-app/src/keymap.rs). An editor tab child.
//!
//! - top: the "Search Key Bindings" input (focused on open). The pattern (lowercased) matches the
//!   command name (`_` → space), its description, a key's label or the `when` condition; commands
//!   without a keymap match by name or description and come after those with one.
//! - the bold header row ("Command", "Key Binding", "Modes", "When"), then one
//!   `ui_line_height * 1.2` row per item (odd rows on `EDITOR_CURRENT_LINE`): the description (or
//!   the name), the key chips, the mode chips (Modes column only with modal editing on) and the
//!   `when` text.
//! - a click on a row opens the picker over the list: the command, the recorded keys (at most
//!   two; a third press starts over; a lone modifier is replaced by the next key while held), and
//!   Save (`KeyPressData::update_file`) / Cancel. Both close it.
//!
//! GPUI sends no key-down for bare modifier keys: the picker turns `ModifiersChangedEvent`s into
//! upstream's modifier presses (a newly held modifier is a key down, a released one a key up), so
//! a modifier-only binding records like upstream.

use std::{rc::Rc, sync::Arc};

use floem::{
    keyboard::{Key, Modifiers, NamedKey},
    reactive::{Scope, SignalGet, SignalWith, ViewTracker},
};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    KeyUpEvent, ModifiersChangedEvent, MouseButton, Render, Window, div, prelude::*,
    uniform_list,
};
use lapce_core::mode::Modes;

use crate::{
    command::LapceCommand,
    config::{LapceConfig, color::LapceColor},
    keypress::{
        KeyPressData,
        keymap::{KeyMap, KeyMapKey, KeyMapPress},
    },
    ui::{
        text_input::{TextInput, TextInputBuilder},
        theme::{Theme, sz},
    },
    window_tab::{CommonData, WindowTabData},
};

/// Upstream `KeymapPicker` (open while `Some`).
struct Picker {
    cmd: LapceCommand,
    keymap: KeyMap,
    keys: Vec<(KeyMapPress, bool)>,
}

type Item = (LapceCommand, Option<KeyMap>);

struct Frame {
    config: Arc<LapceConfig>,
    items: Rc<Vec<Item>>,
    line_height: f32,
}

pub struct KeymapView {
    scope: Scope,
    common: Rc<CommonData>,
    search: Entity<TextInput>,
    picker: Option<Picker>,
    picker_focus: FocusHandle,
    /// Focus the picker on the next frame (upstream's `request_focus` effect).
    focus_picker: bool,
    /// The modifiers last seen by the picker (to tell presses from releases).
    mods: gpui::Modifiers,
    tracker: ViewTracker,
}

/// The items for a search pattern (upstream's `items` closure).
pub fn filter_items(keypress: &KeyPressData, pattern: &str) -> Vec<Item> {
    let pattern = pattern.to_lowercase();
    let mut items: Vec<Item> = keypress
        .commands_with_keymap
        .iter()
        .filter_map(|keymap| {
            let cmd = keypress.commands.get(&keymap.command).cloned()?;

            let cmd_name_contains_pattern =
                cmd.kind.str().replace('_', " ").contains(&pattern);
            let cmd_desc_contains_pattern = cmd
                .kind
                .desc()
                .map(|desc| desc.to_lowercase().contains(&pattern))
                .unwrap_or(false);
            let shortcut_contains_pattern = keymap
                .key
                .iter()
                .any(|k| k.label().trim().to_lowercase().contains(&pattern));
            let when_contains_pattern = keymap
                .when
                .as_ref()
                .map(|when| when.to_lowercase().contains(&pattern))
                .unwrap_or(false);

            if cmd_name_contains_pattern
                || cmd_desc_contains_pattern
                || shortcut_contains_pattern
                || when_contains_pattern
            {
                Some((cmd, Some(keymap.clone())))
            } else {
                None
            }
        })
        .collect();
    items.extend(keypress.commands_without_keymap.iter().filter_map(|cmd| {
        let match_pattern = cmd.kind.str().replace('_', " ").contains(&pattern)
            || cmd
                .kind
                .desc()
                .map(|desc| desc.to_lowercase().contains(&pattern))
                .unwrap_or(false);
        if !match_pattern {
            return None;
        }
        Some((cmd.clone(), None))
    }));
    items
}

fn cmd_label(cmd: &LapceCommand) -> String {
    cmd.kind
        .desc()
        .map(|desc| desc.to_string())
        .unwrap_or_else(|| cmd.kind.str().replace('_', " "))
}

fn mode_labels(keymap: &KeyMap) -> Vec<&'static str> {
    [
        (Modes::INSERT, "Insert"),
        (Modes::NORMAL, "Normal"),
        (Modes::VISUAL, "Visual"),
        (Modes::TERMINAL, "Terminal"),
    ]
    .into_iter()
    .filter(|(bit, _)| keymap.modes.contains(*bit))
    .map(|(_, mode)| mode)
    .collect()
}

fn chip(label: impl Into<gpui::SharedString>, t: &Theme, radius: f32) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .px(sz(5.))
        .py(sz(1.))
        .mr(sz(5.))
        .border_1()
        .rounded(sz(radius))
        .border_color(t.c(LapceColor::LAPCE_BORDER))
        .whitespace_nowrap()
        .child(label.into())
}

/// A column cell whose text is cut with an ellipsis (upstream: absolute `text_ellipsis` text).
fn grow_cell(text: String) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .h_full()
        .min_w_0()
        .flex_1()
        .flex_basis(gpui::px(0.))
        .overflow_hidden()
        .child(
            div()
                .px(sz(10.))
                .min_w_0()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(text),
        )
}

fn to_mods(m: gpui::Modifiers) -> Modifiers {
    let mut mods = Modifiers::empty();
    mods.set(Modifiers::CONTROL, m.control);
    mods.set(Modifiers::ALT, m.alt);
    mods.set(Modifiers::SHIFT, m.shift);
    mods.set(Modifiers::META, m.platform);
    mods
}

impl KeymapView {
    pub fn new(tab: &WindowTabData, cx: &mut Context<Self>) -> Self {
        let scope = tab.scope.create_child();
        let common = tab.common.clone();
        let editors = tab.main_split.editors;
        let search = cx.new(|cx| {
            TextInputBuilder::new()
                .build(scope, editors, common.clone(), cx)
                .placeholder(|| "Search Key Bindings".to_string())
                .keyboard_navigable()
                .request_focus()
        });
        Self {
            scope,
            common,
            search,
            picker: None,
            picker_focus: cx.focus_handle(),
            focus_picker: false,
            mods: gpui::Modifiers::default(),
            tracker: ViewTracker::new(cx),
        }
    }

    pub fn search(&self) -> &Entity<TextInput> {
        &self.search
    }

    /// The picker's recorded key labels, if it is open (tests).
    pub fn picker_keys(&self) -> Option<Vec<String>> {
        self.picker
            .as_ref()
            .map(|p| p.keys.iter().map(|(k, _)| k.label()).collect())
    }

    /// Upstream's row `on_click_stop`.
    fn open_picker(&mut self, cmd: LapceCommand, keymap: Option<KeyMap>) {
        let keymap = keymap.unwrap_or_else(|| KeyMap {
            command: cmd.kind.str().to_string(),
            key: Vec::new(),
            modes: Modes::empty(),
            when: None,
        });
        self.picker = Some(Picker {
            cmd,
            keymap,
            keys: Vec::new(),
        });
        self.focus_picker = true;
    }

    /// Upstream's picker `KeyDown`.
    fn press(&mut self, keypress: KeyMapPress) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        let keys = &mut picker.keys;
        if let Some((last_key, last_key_confirmed)) = keys.last() {
            if !*last_key_confirmed && last_key.is_modifiers() {
                keys.pop();
            }
        }
        if keys.len() == 2 {
            keys.clear();
        }
        keys.push((keypress, false));
    }

    /// Upstream's picker `KeyUp`.
    fn release(&mut self) {
        if let Some((_, last_key_confirmed)) =
            self.picker.as_mut().and_then(|p| p.keys.last_mut())
        {
            *last_key_confirmed = true;
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let keypress = self.common.keypress.get_untracked();
        if let Some(press) = keypress.keypress(e).and_then(|k| k.keymap_press()) {
            self.press(press);
            cx.notify();
        }
    }

    /// Bare modifier keys (see the module docs).
    fn modifiers_changed(&mut self, e: &ModifiersChangedEvent, cx: &mut Context<Self>) {
        let (prev, new) = (self.mods, e.modifiers);
        self.mods = new;
        let flags = [
            (prev.control, new.control, NamedKey::Control, Modifiers::CONTROL),
            (prev.alt, new.alt, NamedKey::Alt, Modifiers::ALT),
            (prev.shift, new.shift, NamedKey::Shift, Modifiers::SHIFT),
            (prev.platform, new.platform, NamedKey::Meta, Modifiers::META),
        ];
        for (was, is, key, flag) in flags {
            if is && !was {
                // upstream `get_key_modifiers`: the key's own flag is cleared
                let mut mods = to_mods(new);
                mods.set(flag, false);
                self.press(KeyMapPress {
                    key: KeyMapKey::Logical(Key::Named(key)),
                    mods,
                });
            } else if was && !is {
                self.release();
            }
        }
        cx.notify();
    }

    fn save(&mut self) {
        if let Some(picker) = self.picker.take() {
            let keys: Vec<KeyMapPress> =
                picker.keys.into_iter().map(|(key, _)| key).collect();
            KeyPressData::update_file(&picker.keymap, &keys);
        }
    }

    fn row(
        i: usize,
        (cmd, keymap): &Item,
        modal: bool,
        line_height: f32,
        t: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let border = t.c(LapceColor::LAPCE_BORDER);
        let keys: Vec<String> = keymap
            .as_ref()
            .map(|keymap| {
                keymap
                    .key
                    .iter()
                    .map(|key| key.label())
                    .filter(|l| !l.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let modes = keymap.as_ref().map(mode_labels).unwrap_or_default();
        let when = keymap
            .as_ref()
            .and_then(|keymap| keymap.when.clone())
            .unwrap_or_default();
        div()
            .id(("keymap-row", i))
            .debug_selector(move || format!("keymap-row-{i}"))
            .flex()
            .items_center()
            .h(sz(line_height))
            .w_full()
            .when(i % 2 > 0, |d| d.bg(t.c(LapceColor::EDITOR_CURRENT_LINE)))
            .border_b_1()
            .border_color(border)
            .child(grow_cell(cmd_label(cmd)).border_r_1().border_color(border))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .px(sz(10.))
                    .min_w(sz(200.))
                    .h_full()
                    .border_r_1()
                    .border_color(border)
                    .children(keys.into_iter().map(|k| chip(k, t, 3.))),
            )
            .when(modal, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .px(sz(10.))
                        .min_w(sz(200.))
                        .h_full()
                        .border_r_1()
                        .border_color(border)
                        .children(modes.into_iter().map(|m| chip(m, t, 3.))),
                )
            })
            .child(grow_cell(when))
    }

    fn header(modal: bool, line_height: f32, t: &Theme) -> AnyElement {
        let border = t.c(LapceColor::LAPCE_BORDER);
        let fixed = |text: &'static str| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .w(sz(200.))
                .px(sz(10.))
                .h_full()
                .border_r_1()
                .border_color(border)
                .child(text)
        };
        div()
            .flex()
            .flex_none()
            .font_weight(FontWeight::BOLD)
            .h(sz(line_height))
            .w_full()
            .border_t_1()
            .border_b_1()
            .border_color(border)
            .bg(t.c(LapceColor::EDITOR_CURRENT_LINE))
            .child(grow_cell("Command".into()).border_r_1().border_color(border))
            .child(fixed("Key Binding"))
            .when(modal, |d| d.child(fixed("Modes")))
            .child(grow_cell("When".into()))
            .into_any_element()
    }

    fn button(
        id: &'static str,
        label: &'static str,
        t: &Theme,
    ) -> gpui::Stateful<gpui::Div> {
        let (hover, active) = (
            t.c(LapceColor::PANEL_HOVERED_BACKGROUND),
            t.c(LapceColor::PANEL_HOVERED_ACTIVE_BACKGROUND),
        );
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex()
            .justify_center()
            .w(sz(100.))
            .py(sz(8.))
            .border_1()
            .rounded(sz(6.))
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .hover(move |s| s.cursor_pointer().bg(hover))
            .active(move |s| s.bg(active))
            .child(label)
    }

    /// Upstream `keyboard_picker_view`.
    fn picker_view(
        &self,
        picker: &Picker,
        line_height: f32,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let border = t.c(LapceColor::LAPCE_BORDER);
        let keys = picker
            .keys
            .iter()
            .map(|(key, _)| key.label())
            .filter(|l| !l.is_empty())
            .enumerate()
            .map(|(i, k)| {
                let sel = format!("keymap-picker-key-{i}-{k}");
                chip(k, t, 6.)
                    .h(sz(line_height))
                    .debug_selector(move || sel.clone())
            });
        div()
            .id("keymap-picker")
            .debug_selector(|| "keymap-picker".into())
            .track_focus(&self.picker_focus)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.key_down(e, cx)))
            .on_key_up(cx.listener(|this, _: &KeyUpEvent, _, cx| {
                cx.stop_propagation();
                this.release();
                cx.notify();
            }))
            .on_modifiers_changed(cx.listener(
                |this, e: &ModifiersChangedEvent, window, cx| {
                    if this.picker_focus.is_focused(window) {
                        this.modifiers_changed(e, cx);
                    }
                },
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .p(sz(20.))
                    .w(sz(400.))
                    .border_1()
                    .rounded(sz(6.))
                    .border_color(border)
                    .bg(t.c(LapceColor::PANEL_BACKGROUND))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(cmd_label(&picker.cmd))
                    .child(
                        div()
                            .debug_selector(|| "keymap-picker-keys".into())
                            .flex()
                            .items_center()
                            .justify_center()
                            .w_full()
                            .mt(sz(20.))
                            .h(sz(line_height * 1.2))
                            .border_1()
                            .rounded(sz(6.))
                            .border_color(border)
                            .bg(t.c(LapceColor::EDITOR_BACKGROUND))
                            .children(keys),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w_full()
                            .mt(sz(20.))
                            .child(Self::button("keymap-picker-save", "Save", t).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.save();
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Self::button("keymap-picker-cancel", "Cancel", t)
                                    .ml(sz(20.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.picker = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Drop for KeymapView {
    fn drop(&mut self) {
        self.scope.dispose();
    }
}

impl Render for KeymapView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let doc = self.search.read(cx).doc_signal();
        let common = self.common.clone();
        let frame = self.tracker.track(|| {
            let pattern = doc.get().buffer.with(|b| b.to_string());
            let keypress = common.keypress.get();
            Frame {
                config: common.config.get(),
                items: Rc::new(filter_items(&keypress, &pattern)),
                line_height: (common.ui_line_height.get() * 1.2) as f32,
            }
        });
        if std::mem::take(&mut self.focus_picker) && self.picker.is_some() {
            self.mods = window.modifiers();
            window.focus(&self.picker_focus, cx);
        }
        let t = Theme(frame.config.clone());
        let modal = frame.config.core.modal;
        let line_height = frame.line_height;
        let border = t.c(LapceColor::LAPCE_BORDER);

        let items = frame.items.clone();
        let theme = t.clone();
        let view = cx.entity().downgrade();
        let list = uniform_list("keymap-list", items.len(), move |range, _, _| {
            range
                .map(|i| {
                    let (cmd, keymap) = items[i].clone();
                    let view = view.clone();
                    Self::row(i, &items[i], modal, line_height, &theme)
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let (cmd, keymap) = (cmd.clone(), keymap.clone());
                            view.update(cx, |this, cx| {
                                this.open_picker(cmd, keymap);
                                cx.notify();
                            })
                            .ok();
                        })
                })
                .collect::<Vec<_>>()
        })
        .flex_1()
        .min_h_0()
        .w_full();

        let picker = self
            .picker
            .as_ref()
            .map(|p| self.picker_view(p, line_height, &t, cx));

        div()
            .id("keymap")
            .debug_selector(|| "keymap".into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .pt(sz(20.))
            .px(sz(20.))
            .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
            .child(
                div().flex_none().pb(sz(10.)).w_full().child(
                    div()
                        .w_full()
                        .rounded(sz(6.))
                        .border_1()
                        .border_color(border)
                        .debug_selector(|| "keymap-search".into())
                        .child(self.search.clone()),
                ),
            )
            .child(Self::header(modal, line_height, &t))
            .child(list)
            .children(picker)
    }
}
