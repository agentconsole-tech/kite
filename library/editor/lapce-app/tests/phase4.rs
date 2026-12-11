//! Phase 4 exit checks: Lapce's keymap engine inside the app, fed by GPUI's real key dispatch.
//!
//! HOME is redirected to a temp dir before anything touches `Directory::*`, so zoom/modal
//! commands (which write `settings.toml`) and user keymaps never touch the developer's Lapce.

use std::{cell::RefCell, collections::HashSet, rc::Rc};

use floem::keyboard::{Modifiers, ShiftMap};
use floem::reactive::{SignalGet, SignalUpdate};
use gpui::{
    Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Keystroke, Render,
    TestAppContext, VisualTestContext, Window, div, prelude::*,
};
use lapce_core::{
    mode::{Mode, VisualMode},
    register::Clipboard,
};
use lapce_app::{
    clipboard::SystemClipboard,
    command::{CommandExecuted, LapceCommand},
    config::LapceConfig,
    keypress::{KeyPressData, KeyPressFocus, condition::Condition},
    ui::{app::AppState, menu::RunLapceCommand, window::LapceWindow},
    window_tab::{Focus, WindowTabData},
};

mod common;
use common::*;

// ---------------------------------------------------------------------------------------------
// Default keymaps → GPUI keystrokes → the engine (exit criterion)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Press {
    name: String,
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
}

#[derive(Debug, Clone)]
struct Binding {
    key: String,
    presses: Vec<Press>,
    command: String,
    when: Option<String>,
    mode: Option<String>,
}

fn parse_presses(key: &str) -> Vec<Press> {
    key.split(' ')
        .filter(|s| !s.is_empty())
        .map(|k| {
            let (mods, name) = if k == "+" {
                ("", "+")
            } else if let Some(r) = k.strip_suffix("++") {
                (r, "+")
            } else {
                k.rsplit_once('+').unwrap_or(("", k))
            };
            let m = mods.to_lowercase();
            let has = |x: &str| m.split('+').any(|p| p == x);
            Press {
                name: name.to_string(),
                ctrl: has("ctrl"),
                alt: has("alt"),
                shift: has("shift"),
                meta: has("meta"),
            }
        })
        .collect()
}

fn default_bindings() -> Vec<Binding> {
    let os = if cfg!(target_os = "macos") {
        include_str!("../../defaults/keymaps-macos.toml")
    } else {
        include_str!("../../defaults/keymaps-nonmacos.toml")
    };
    [include_str!("../../defaults/keymaps-common.toml"), os]
        .iter()
        .flat_map(|src| {
            let doc: toml_edit::Document = src.parse().unwrap();
            doc["keymaps"]
                .as_array_of_tables()
                .unwrap()
                .iter()
                .map(|t| {
                    let s = |k: &str| {
                        t.get(k).and_then(|v| v.as_str()).map(str::to_string)
                    };
                    let key = s("key").unwrap();
                    Binding {
                        presses: parse_presses(&key),
                        key,
                        command: s("command").unwrap(),
                        when: s("when"),
                        mode: s("mode"),
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Truth assignment satisfying Lapce's `when` grammar (left operand of `||`, negations false).
fn satisfy(when: &str) -> HashSet<String> {
    when.split("||")
        .next()
        .unwrap()
        .split("&&")
        .map(str::trim)
        .filter(|a| !a.starts_with('!'))
        .map(|a| {
            a.parse::<Condition>()
                .map(|c| format!("{c:?}"))
                .unwrap_or_default()
        })
        .collect()
}

/// What GPUI on macOS delivers for a press (gpui-pre-macos `parse_keystroke`; Shift is folded
/// into non-letter symbols). None = the key doesn't exist on a Mac keyboard / in GPUI.
fn gpui_keystroke(p: &Press, map: &ShiftMap) -> Option<Keystroke> {
    let mut modifiers = gpui::Modifiers {
        control: p.ctrl,
        alt: p.alt,
        shift: p.shift,
        platform: p.meta,
        function: false,
    };
    let n = p.name.to_lowercase();
    let named = match n.as_str() {
        "esc" | "escape" => Some("escape"),
        "enter" => Some("enter"),
        "tab" => Some("tab"),
        "space" => Some("space"),
        "bs" | "backspace" => Some("backspace"),
        "up" | "arrowup" => Some("up"),
        "down" | "arrowdown" => Some("down"),
        "left" | "arrowleft" => Some("left"),
        "right" | "arrowright" => Some("right"),
        "pageup" => Some("pageup"),
        "pagedown" => Some("pagedown"),
        "home" => Some("home"),
        "end" => Some("end"),
        "del" | "delete" => Some("delete"),
        "insert" => Some("insert"),
        _ => None,
    };
    let (key, key_char) = if let Some(k) = named {
        let kc = match k {
            "space" => Some(" ".to_string()),
            "tab" => Some("\t".to_string()),
            "enter" => Some("\n".to_string()),
            _ => None,
        };
        (k.to_string(), kc)
    } else if n.len() <= 3 && n.starts_with('f') && n[1..].parse::<u8>().is_ok() {
        (n.clone(), None)
    } else if n.chars().count() > 1 {
        return None; // media / lock / other named keys GPUI-macOS never produces
    } else {
        let plain = !p.ctrl && !p.meta;
        if n.chars().all(|c| c.is_ascii_lowercase()) {
            let kc =
                plain.then(|| if p.shift { n.to_uppercase() } else { n.clone() });
            (n.clone(), if p.alt { None } else { kc })
        } else if p.shift {
            let shifted = map.base_to_shifted.get(&n)?.clone();
            modifiers.shift = false;
            (shifted.clone(), plain.then_some(shifted))
        } else {
            (n.clone(), plain.then_some(n.clone()))
        }
    };
    Some(Keystroke {
        modifiers,
        key,
        key_char,
    })
}

fn config_has<V>(registry: &indexmap::IndexMap<String, V>, id: &str) -> bool {
    registry.contains_key(id)
}

#[derive(Debug)]
struct Recorder {
    mode: Mode,
    conds: HashSet<String>,
    ran: RefCell<Vec<String>>,
}

impl KeyPressFocus for Recorder {
    fn get_mode(&self) -> Mode {
        self.mode
    }
    fn check_condition(&self, c: Condition) -> bool {
        self.conds.contains(&format!("{c:?}"))
    }
    fn run_command(
        &self,
        cmd: &LapceCommand,
        _: Option<usize>,
        _: Modifiers,
    ) -> CommandExecuted {
        self.ran.borrow_mut().push(cmd.kind.str().to_string());
        CommandExecuted::Yes
    }
    fn receive_char(&self, _: &str) {}
}

struct KeyHarness {
    keys: Rc<KeyPressData>,
    focus: Rc<RefCell<Recorder>>,
    handle: FocusHandle,
}

impl Render for KeyHarness {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.handle)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, _| {
                let focus = this.focus.borrow();
                this.keys.key_down(e, &*focus);
            }))
    }
}

#[gpui::test]
fn every_default_keymap_resolves_through_gpui_dispatch(cx: &mut TestAppContext) {
    let map = ShiftMap::current();
    let bindings = default_bindings();
    let mut report = Vec::new();
    let (mut own, mut shadowed, mut not_on_platform, mut failures) =
        (0, 0, 0, Vec::new());
    let (mut modal_only, mut dead) = (0, HashSet::new());
    // Lapce's command registry (verbatim from upstream): unknown ids are upstream behavior (G34)
    let upstream = lapce_app::command::lapce_internal_commands();
    for modal in [true, false] {
        let (_d, ws) = workspace(&format!("[core]\nmodal = {modal}\n"));
        let config = LapceConfig::load(&ws, &[], &[]);
        assert_eq!(config.core.modal, modal);
        let focus = Rc::new(RefCell::new(Recorder {
            mode: Mode::Normal,
            conds: HashSet::new(),
            ran: RefCell::default(),
        }));
        let f = focus.clone();
        let (harness, vcx) = cx.add_window_view(move |_, cx| KeyHarness {
            keys: Rc::new(KeyPressData::new(floem::reactive::Scope::new(), &config)),
            focus: f,
            handle: cx.focus_handle(),
        });
        vcx.update(|window, cx| {
            let h = harness.read(cx).handle.clone();
            window.focus(&h, cx);
        });
        let config = LapceConfig::load(&ws, &[], &[]);
        for b in bindings.iter().filter(|b| !b.command.starts_with('-')) {
            let Some(strokes) = b
                .presses
                .iter()
                .map(|p| gpui_keystroke(p, &map))
                .collect::<Option<Vec<_>>>()
            else {
                not_on_platform += 1;
                continue;
            };
            // Lapce loader: without modal editing, keymaps whose modes exclude insert/terminal
            // are dropped (keypress/loader.rs)
            if !modal
                && b.mode
                    .as_deref()
                    .is_some_and(|m| !m.contains('i') && !m.contains('t'))
            {
                modal_only += 1;
                continue;
            }
            // default keymaps naming commands that don't exist are ignored by Lapce too
            if !config_has(&upstream, &b.command) {
                dead.insert(b.command.clone());
                continue;
            }
            let mode = match b.mode.as_deref().and_then(|m| m.chars().next()) {
                Some('i') => Mode::Insert,
                Some('n') => Mode::Normal,
                Some('v') => Mode::Visual(VisualMode::Normal),
                Some('t') => Mode::Terminal,
                _ if !modal => Mode::Insert,
                _ => Mode::Normal,
            };
            // fresh engine per binding: no pending chord or count leaks between bindings
            vcx.update(|_, cx| {
                harness.update(cx, |h, _| {
                    h.keys = Rc::new(KeyPressData::new(
                        floem::reactive::Scope::new(),
                        &config,
                    ))
                })
            });
            *focus.borrow_mut() = Recorder {
                mode,
                conds: b.when.as_deref().map(satisfy).unwrap_or_default(),
                ran: RefCell::default(),
            };
            let window = vcx.window_handle();
            for ks in strokes {
                vcx.dispatch_keystroke(window, ks);
            }
            let ran = focus.borrow().ran.borrow().clone();
            if ran.contains(&b.command) {
                own += 1;
            } else if let Some(other) = ran.last() {
                // legitimate only if another default binding on the same key maps to it
                let same_key = bindings.iter().any(|o| {
                    o.key.eq_ignore_ascii_case(&b.key) && o.command == *other
                });
                if same_key {
                    shadowed += 1;
                    report.push(format!(
                        "modal={modal} [{}] {} → {other} (same key)",
                        b.key, b.command
                    ));
                } else {
                    failures.push(format!(
                        "modal={modal} [{}] {} → {other}",
                        b.key, b.command
                    ));
                }
            } else {
                failures.push(format!(
                    "modal={modal} [{}] {} mode={:?} when={:?} → nothing",
                    b.key, b.command, b.mode, b.when
                ));
            }
        }
    }
    println!(
        "fired own command: {own} · same-key overlaps: {shadowed} · keys absent on this platform: {not_on_platform} · modal-only dropped when non-modal: {modal_only}"
    );
    println!(
        "default keymaps naming commands Lapce doesn't have (ignored by both): {dead:?}"
    );
    for r in &report {
        println!("  {r}");
    }
    for f in failures.iter().take(60) {
        println!("FAIL {f}");
    }
    assert!(
        failures.is_empty(),
        "{} bindings did not resolve",
        failures.len()
    );
    assert!(own > 300, "{own}");
}

// ---------------------------------------------------------------------------------------------
// The real window: keys and menu actions → Lapce's `WindowTabData` (verbatim)
// ---------------------------------------------------------------------------------------------

fn open_tab(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<LapceWindow>,
    Rc<WindowTabData>,
    &mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    let (view, vcx) = open_window(cx, ws, Vec::new());
    vcx.update(|window, cx| {
        let h = view.read(cx).focus_handle.clone();
        window.focus(&h, cx);
    });
    vcx.run_until_parked();
    let tab = tab(&view, vcx);
    (dir, view, tab, vcx)
}

const ZOOM_IN: &str = if cfg!(target_os = "macos") {
    "cmd-="
} else {
    "ctrl-="
};

#[gpui::test]
fn keyboard_and_menu_reach_workbench_commands(cx: &mut TestAppContext) {
    let _settings = settings_lock();
    let (_d, _view, tab, vcx) = open_tab(cx);
    let start = scale(vcx);

    // meta+= (macOS) / ctrl+= (others) → zoom_in: on_key_down → WindowData::key_down → engine
    // → Lapce's run_workbench_command
    vcx.simulate_keystrokes(ZOOM_IN);
    assert!(
        (scale(vcx) - (start + 0.1)).abs() < 1e-9,
        "zoom_in by key: {}",
        scale(vcx)
    );

    // the menu path (RunLapceCommand action, D13)
    vcx.dispatch_action(RunLapceCommand::new("zoom_out"));
    assert!((scale(vcx) - start).abs() < 1e-9, "zoom_out by menu");

    vcx.dispatch_action(RunLapceCommand::new("zoom_reset"));
    assert_eq!(scale(vcx), 1.0);

    // persisted like Lapce (`LapceConfig::update_file("ui", "scale", ..)`) — in the fake HOME
    let settings =
        std::fs::read_to_string(LapceConfig::settings_file().unwrap()).unwrap();
    assert!(settings.contains("scale = 1.0"), "{settings}");

    // a command whose view isn't ported yet still runs Lapce's logic: the palette opens (its
    // data) and takes focus; unknown ids don't panic
    vcx.dispatch_action(RunLapceCommand::new("palette.command"));
    vcx.dispatch_action(RunLapceCommand::new("no_such_command"));
    vcx.run_until_parked();
    assert_eq!(tab.common.focus.get_untracked(), Focus::Palette);
}

#[gpui::test]
fn modal_commands_write_settings_and_reload_keymaps(cx: &mut TestAppContext) {
    let _settings = settings_lock();
    let (_d, _view, tab, vcx) = open_tab(cx);
    vcx.dispatch_action(RunLapceCommand::new("enable_modal_editing"));
    let settings =
        std::fs::read_to_string(LapceConfig::settings_file().unwrap()).unwrap();
    assert!(settings.contains("modal = true"), "{settings}");
    // the watcher isn't running against the fake HOME in tests: reload explicitly
    vcx.update(|_, cx| AppState::reload_config(cx));
    assert!(tab.common.config.get_untracked().core.modal);
    vcx.dispatch_action(RunLapceCommand::new("disable_modal_editing"));
    let settings =
        std::fs::read_to_string(LapceConfig::settings_file().unwrap()).unwrap();
    assert!(settings.contains("modal = false"), "{settings}");
}

#[gpui::test]
fn system_clipboard_adapter_round_trips(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let mut clip = SystemClipboard(cx);
        clip.put_string("lapce ✓");
        assert_eq!(clip.get_string().as_deref(), Some("lapce ✓"));
    });
}

#[gpui::test]
fn alert_blocks_workbench_keys(cx: &mut TestAppContext) {
    let _settings = settings_lock();
    let (_d, _view, tab, vcx) = open_tab(cx);
    let start = scale(vcx);
    tab.alert_data.title.set("t".to_string());
    tab.alert_data.active.set(true);
    vcx.run_until_parked();
    vcx.simulate_keystrokes(ZOOM_IN);
    assert_eq!(
        scale(vcx),
        start,
        "Lapce ignores keys while an alert is open"
    );
    tab.alert_data.active.set(false);
    vcx.run_until_parked();
    vcx.simulate_keystrokes(ZOOM_IN);
    assert!((scale(vcx) - (start + 0.1)).abs() < 1e-9);
    vcx.dispatch_action(RunLapceCommand::new("zoom_reset"));
}

/// Gap G34 (pre-existing Lapce bug, kept for parity): `KeyMapKey` *displays* mouse buttons
/// ("MouseForward") but `KeyMapPress::parse` has no case for them, so a mouse binding in
/// keymaps.toml becomes the character "mouseforward" and never fires — in Lapce and in the port.
#[test]
fn mouse_key_names_parse_like_upstream() {
    let parsed = format!(
        "{:?}",
        lapce_app::keypress::keymap::KeyMapPress::parse("MouseForward")
    );
    assert!(parsed.contains("Character(\"mouseforward\")"), "{parsed}");
}

/// Lapce routes every PointerDown at the window root through `key_down`; with no mouse binding
/// possible (G34) it must change nothing — and must not swallow or break later key bindings.
#[gpui::test]
fn mouse_down_at_root_goes_through_the_engine_harmlessly(cx: &mut TestAppContext) {
    let _settings = settings_lock();
    let (_d, _view, tab, vcx) = open_tab(cx);
    let start = scale(vcx);
    for button in [
        gpui::MouseButton::Left,
        gpui::MouseButton::Right,
        gpui::MouseButton::Middle,
        gpui::MouseButton::Navigate(gpui::NavigationDirection::Forward),
    ] {
        // an empty spot of the status bar (nothing there handles clicks)
        vcx.simulate_mouse_down(
            gpui::point(gpui::px(300.), gpui::px(590.)),
            button,
            gpui::Modifiers::none(),
        );
        vcx.simulate_mouse_up(
            gpui::point(gpui::px(300.), gpui::px(590.)),
            button,
            gpui::Modifiers::none(),
        );
    }
    assert_eq!(scale(vcx), start);
    assert_eq!(tab.common.focus.get_untracked(), Focus::Workbench);
    vcx.simulate_keystrokes(ZOOM_IN);
    assert!((scale(vcx) - (start + 0.1)).abs() < 1e-9);
    vcx.dispatch_action(RunLapceCommand::new("zoom_reset"));
}
