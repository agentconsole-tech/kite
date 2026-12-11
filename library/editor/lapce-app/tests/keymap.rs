//! Phase 9.4: the keymap editor. Saves go to the fake HOME's `keymaps.toml`
//! (`KeyPressData::update_file`), which each test starts empty.

mod common;

use common::*;
use gpui::{KeyUpEvent, Keystroke, Modifiers, VisualTestContext};
use lapce_app::{config::LapceConfig, window_tab::WindowTabData};

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn bounds(
    vcx: &mut VisualTestContext,
    s: &str,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    let s: &'static str = Box::leak(s.to_string().into_boxed_str());
    vcx.debug_bounds(s)
}

fn click(vcx: &mut VisualTestContext, s: &str) {
    let b = bounds(vcx, s).unwrap_or_else(|| panic!("{s} not rendered"));
    vcx.simulate_click(b.center(), Modifiers::none());
    frame(vcx);
}

fn keymaps_toml() -> String {
    std::fs::read_to_string(LapceConfig::keymaps_file().unwrap()).unwrap_or_default()
}

fn key_up(vcx: &mut VisualTestContext, key: &'static str) {
    vcx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).unwrap(),
    });
    frame(vcx);
}

fn ctrl() -> Modifiers {
    Modifiers {
        control: true,
        ..Default::default()
    }
}

fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    std::fs::write(LapceConfig::keymaps_file().unwrap(), "").unwrap();
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    frame(vcx);
    tab.main_split.open_keymap();
    frame(vcx);
    frame(vcx);
    assert!(bounds(vcx, "keymap").is_some(), "keymap editor rendered");
    (dir, tab, vcx)
}

#[gpui::test]
fn keymap_search_record_and_save(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, _tab, vcx) = setup(cx);
    assert!(bounds(vcx, "keymap-row-0").is_some());

    // the search input has focus: it filters by name
    vcx.simulate_input("toggle line comment");
    frame(vcx);
    assert!(bounds(vcx, "keymap-row-0").is_some());
    assert!(bounds(vcx, "keymap-row-1").is_none(), "one match");

    // a click opens the picker
    assert!(bounds(vcx, "keymap-picker").is_none());
    click(vcx, "keymap-row-0");
    assert!(bounds(vcx, "keymap-picker").is_some());

    // a held modifier shows alone, then the next key replaces it
    vcx.simulate_modifiers_change(ctrl());
    frame(vcx);
    assert!(bounds(vcx, "keymap-picker-key-0-Ctrl").is_some());
    vcx.simulate_keystrokes("ctrl-k");
    frame(vcx);
    assert!(bounds(vcx, "keymap-picker-key-0-Ctrl").is_none());
    assert!(bounds(vcx, "keymap-picker-key-0-Ctrl+k").is_some());
    key_up(vcx, "ctrl-k");
    vcx.simulate_keystrokes("ctrl-j");
    key_up(vcx, "ctrl-j");
    vcx.simulate_modifiers_change(Modifiers::none());
    frame(vcx);
    assert!(bounds(vcx, "keymap-picker-key-1-Ctrl+j").is_some());
    assert!(keymaps_toml().is_empty(), "nothing written before Save");

    // Save writes the new keys and unbinds the old one, and closes the picker
    click(vcx, "keymap-picker-save");
    assert!(bounds(vcx, "keymap-picker").is_none());
    let toml = keymaps_toml();
    assert!(toml.contains("command = \"toggle_line_comment\""), "{toml}");
    assert!(toml.contains("key = \"Ctrl+k Ctrl+j\""), "{toml}");
    assert!(toml.contains("command = \"-toggle_line_comment\""), "{toml}");
}

#[gpui::test]
fn keymap_picker_cancel_restart_and_modifier_only(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, _tab, vcx) = setup(cx);
    vcx.simulate_input("toggle line comment");
    frame(vcx);

    // a third press starts over; Cancel writes nothing
    click(vcx, "keymap-row-0");
    for k in ["a", "b", "c"] {
        vcx.simulate_keystrokes(k);
        key_up(vcx, k);
    }
    assert!(bounds(vcx, "keymap-picker-key-0-c").is_some());
    assert!(bounds(vcx, "keymap-picker-key-1-b").is_none());
    click(vcx, "keymap-picker-cancel");
    assert!(bounds(vcx, "keymap-picker").is_none());
    assert!(keymaps_toml().is_empty(), "{}", keymaps_toml());

    // a modifier pressed and released alone is a key
    click(vcx, "keymap-row-0");
    assert!(bounds(vcx, "keymap-picker-key-0-c").is_none(), "keys cleared");
    vcx.simulate_modifiers_change(ctrl());
    vcx.simulate_modifiers_change(Modifiers::none());
    frame(vcx);
    assert!(bounds(vcx, "keymap-picker-key-0-Ctrl").is_some());
    click(vcx, "keymap-picker-save");
    let toml = keymaps_toml();
    assert!(toml.contains("key = \"Ctrl\""), "{toml}");

    // no match: no rows
    click(vcx, "keymap-search");
    vcx.simulate_input("zzzz-no-such-command");
    frame(vcx);
    assert!(bounds(vcx, "keymap-row-0").is_none());
}
