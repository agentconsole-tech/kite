//! Phase 9.1 / 9.2: the terminal panel and terminal view on real PTYs (the proxy spawns them).
//! Terminals here run `cat -v`, so what the panel sends to the PTY comes back visibly: the tty
//! echoes it with control characters as `^[`.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, MouseButton, VisualTestContext};
use lapce_app::{
    panel::kind::PanelKind,
    terminal::data::TerminalData,
    window_tab::{Focus, WindowTabData},
};
use lapce_rpc::terminal::TerminalProfile;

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

/// The visible screen as text.
fn screen(t: &TerminalData) -> String {
    use alacritty_terminal::{
        grid::Dimensions,
        index::{Column, Line, Point},
    };
    let raw = t.raw.get_untracked();
    let raw = raw.read();
    let term = &raw.term;
    term.bounds_to_string(
        Point::new(Line(0), Column(0)),
        Point::new(Line(term.screen_lines() as i32 - 1), term.last_column()),
    )
}

fn active_terminal(tab: &WindowTabData) -> TerminalData {
    tab.terminal
        .active_tab(false)
        .unwrap()
        .active_terminal(false)
        .unwrap()
}

fn wait_screen(vcx: &mut VisualTestContext, t: &TerminalData, needle: &str) -> bool {
    wait_until(vcx, Duration::from_secs(10), |vcx| {
        frame(vcx);
        screen(t).contains(needle)
    })
}

/// A window with the terminal panel focused on a fresh `cat -v` terminal tab.
fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    TerminalData,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    assert!(wait_until(vcx, Duration::from_secs(20), |_| {
        proxy_connected(&tab)
    }));
    tab.terminal.new_tab(Some(TerminalProfile {
        name: "cat".into(),
        command: Some("cat".into()),
        arguments: Some(vec!["-v".into()]),
        ..Default::default()
    }));
    tab.panel.show_panel(&PanelKind::Terminal);
    tab.common.focus.set(Focus::Panel(PanelKind::Terminal));
    frame(vcx);
    frame(vcx);
    let t = active_terminal(&tab);
    (dir, tab, t, vcx)
}

fn terminal_bounds(
    vcx: &mut VisualTestContext,
    t: &TerminalData,
) -> gpui::Bounds<gpui::Pixels> {
    bounds(vcx, &format!("terminal-{}", t.term_id.0)).expect("terminal rendered")
}

#[gpui::test]
fn terminal_types_and_shows_output(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, t, vcx) = setup(cx);
    assert!(bounds(vcx, "terminal-panel").is_some());
    assert!(bounds(vcx, "terminal-header").is_some());
    // the startup terminal and ours
    assert!(bounds(vcx, "terminal-tab-1").is_some(), "two tabs");
    terminal_bounds(vcx, &t);

    // text goes through the input handler, Enter through Lapce's keymaps
    vcx.simulate_input("hello");
    vcx.simulate_keystrokes("enter");
    assert!(wait_screen(vcx, &t, "hello\nhello"), "{}", screen(&t));

    // the grid is sized from the view (columns > the 50 the raw terminal starts with)
    use alacritty_terminal::grid::Dimensions;
    let cols = t.raw.get_untracked().read().term.columns();
    assert!(cols > 50, "resized to the panel: {cols}");

    // New Terminal adds a tab, Close removes ours
    let tabs = || tab.terminal.tab_info.with_untracked(|i| i.tabs.len());
    let before = tabs();
    let add = bounds(vcx, "terminal-new").unwrap();
    vcx.simulate_click(add.center(), Modifiers::none());
    assert!(wait_until(vcx, Duration::from_secs(5), |_| tabs() == before + 1));
    frame(vcx);
    let close = bounds(vcx, "terminal-tab-close-0").unwrap();
    vcx.simulate_click(close.center(), Modifiers::none());
    assert!(wait_until(vcx, Duration::from_secs(5), |_| tabs() == before));
}

#[gpui::test]
fn terminal_new_app_cursor_keys(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, _tab, t, vcx) = setup(cx);
    terminal_bounds(vcx, &t);

    // normal mode: CSI arrows (Lapce's)
    vcx.simulate_keystrokes("up enter");
    assert!(wait_screen(vcx, &t, "^[[A"), "{}", screen(&t));

    // DECCKM on (what vim/less send): SS3 arrows
    t.raw
        .get_untracked()
        .write()
        .update_content(b"\x1b[?1h".to_vec());
    vcx.simulate_keystrokes("up enter");
    assert!(wait_screen(vcx, &t, "^[OA"), "{}", screen(&t));
}

#[gpui::test]
fn terminal_mouse_selection_and_reporting(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, _tab, t, vcx) = setup(cx);
    vcx.simulate_input("select me");
    vcx.simulate_keystrokes("enter");
    assert!(wait_screen(vcx, &t, "select me"), "{}", screen(&t));
    let b = terminal_bounds(vcx, &t);
    let at = |col: f32, row: f32| {
        // cells are ~8px wide; rows from the view's line height
        b.origin + gpui::point(gpui::px(col), gpui::px(row))
    };

    // press-move-release selects (upstream: selection set on release)
    vcx.simulate_mouse_down(at(2., 5.), MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(at(40., 5.), MouseButton::Left, Modifiers::none());
    frame(vcx);
    let selected = t
        .raw
        .get_untracked()
        .read()
        .term
        .selection_to_string()
        .unwrap_or_default();
    assert!(selected.starts_with("sel"), "selected {selected:?}");

    // a plain click clears it
    vcx.simulate_click(at(2., 5.), Modifiers::none());
    frame(vcx);
    assert!(t.raw.get_untracked().read().term.selection.is_none());

    // NEW: with mouse reporting on (htop, tmux), presses go to the program as SGR reports
    t.raw
        .get_untracked()
        .write()
        .update_content(b"\x1b[?1000h\x1b[?1006h".to_vec());
    vcx.simulate_click(at(2., 5.), Modifiers::none());
    vcx.simulate_keystrokes("enter");
    assert!(
        wait_screen(vcx, &t, "^[[<0;1;1M^[[<0;1;1m"),
        "{}",
        screen(&t)
    );
    assert!(
        t.raw.get_untracked().read().term.selection.is_none(),
        "no selection while reporting"
    );
}
