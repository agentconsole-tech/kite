//! Phase 9.3: the settings editor and the theme color editor. Writes go to the fake HOME's
//! `settings.toml` (`LapceConfig::update_file`), which each test starts empty; the 500ms debounce
//! runs on the test clock.

mod common;

use std::time::Duration;

use common::*;
use gpui::{Modifiers, VisualTestContext};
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

fn settings_toml() -> String {
    std::fs::read_to_string(LapceConfig::settings_file().unwrap())
        .unwrap_or_default()
}

/// Past the 500ms debounce.
fn settle(vcx: &mut VisualTestContext) {
    vcx.executor().advance_clock(Duration::from_millis(600));
    frame(vcx);
}

fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    std::fs::write(LapceConfig::settings_file().unwrap(), "").unwrap();
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    frame(vcx);
    (dir, tab, vcx)
}

#[gpui::test]
fn settings_search_toggle_dropdown_and_switcher(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);
    tab.main_split.open_settings();
    frame(vcx);
    frame(vcx);
    assert!(bounds(vcx, "settings").is_some(), "settings rendered");
    assert!(bounds(vcx, "settings-header-Core").is_some());
    assert!(bounds(vcx, "settings-item-core-modal").is_some());

    // a bool: a click on the description writes the toggled value
    click(vcx, "settings-item-core-modal-check-false");
    assert!(bounds(vcx, "settings-item-core-modal-check-true").is_some());
    assert!(
        settings_toml().contains("modal = true"),
        "{}",
        settings_toml()
    );

    // a dropdown: opens, a pick writes it and closes
    click(vcx, "settings-item-core-color-theme-dropdown");
    assert!(bounds(vcx, "settings-item-core-color-theme-option-0").is_some());
    click(vcx, "settings-item-core-color-theme-option-0");
    assert!(bounds(vcx, "settings-item-core-color-theme-option-0").is_none());
    assert!(
        settings_toml().contains("color-theme = "),
        "{}",
        settings_toml()
    );

    // the switcher scrolls a section's header to the top of the list
    let list_top = bounds(vcx, "settings-header-Core").unwrap().top();
    click(vcx, "settings-kind-UI");
    frame(vcx);
    let header = bounds(vcx, "settings-header-UI").unwrap();
    assert!(
        (header.top() - list_top).abs() < gpui::px(2.),
        "UI header at {:?}, list top {list_top:?}",
        header.top()
    );
    click(vcx, "settings-kind-Core");
    frame(vcx);
    assert_eq!(bounds(vcx, "settings-header-Core").unwrap().top(), list_top);

    // the search box filters items; headers stay (clicked: the clicks above took focus)
    click(vcx, "settings-search");
    vcx.simulate_input("modal");
    frame(vcx);
    assert!(bounds(vcx, "settings-item-core-modal").is_some());
    assert!(bounds(vcx, "settings-item-editor-font-size").is_none());
    assert!(bounds(vcx, "settings-header-Editor").is_some());
}

#[gpui::test]
fn settings_text_input_writes_after_debounce(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);
    tab.main_split.open_settings();
    frame(vcx);
    frame(vcx);
    vcx.simulate_input("font size");
    frame(vcx);
    click(vcx, "settings-item-editor-font-size-input");
    vcx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    vcx.simulate_input("17");
    frame(vcx);
    assert!(!settings_toml().contains("font-size = 17"), "debounced");
    settle(vcx);
    assert!(
        settings_toml().contains("font-size = 17"),
        "{}",
        settings_toml()
    );
}

#[gpui::test]
fn theme_colors_edit_and_reset(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);
    tab.main_split.open_theme_color_settings();
    frame(vcx);
    frame(vcx);
    assert!(bounds(vcx, "theme-color-settings").is_some());
    vcx.simulate_input("blue");
    frame(vcx);
    assert!(bounds(vcx, "theme-color-base-blue").is_some());
    assert!(bounds(vcx, "theme-color-base-black").is_none(), "filtered");
    assert!(
        bounds(vcx, "theme-color-reset-base-blue").is_none(),
        "default value: no Reset"
    );

    // edit the value: written to [color-theme.base] after the debounce
    let row = bounds(vcx, "theme-color-base-blue").unwrap();
    let input = gpui::point(row.left() + gpui::px(400.), row.center().y);
    vcx.simulate_click(input, Modifiers::none());
    vcx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    vcx.simulate_input("#123456");
    settle(vcx);
    let toml = settings_toml();
    assert!(toml.contains("#123456"), "{toml}");
    assert!(
        bounds(vcx, "theme-color-reset-base-blue").is_some(),
        "Reset shows"
    );

    // Reset removes it
    click(vcx, "theme-color-reset-base-blue");
    assert!(!settings_toml().contains("#123456"), "{}", settings_toml());
}
