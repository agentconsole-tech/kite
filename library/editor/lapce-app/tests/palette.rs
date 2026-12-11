//! Phase 7.1: the palette (`ui::palette`) over Lapce's `PaletteData`, through GPUI dispatch:
//! open by command, typed filtering into the input, keyboard selection and Enter, clicking a row,
//! the command palette running a command, the line palette's preview editor, and closing by Esc
//! or by a press outside.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use gpui::{Modifiers, VisualTestContext};
use lapce_app::{
    palette::{PaletteStatus, kind::PaletteKind},
    ui::{menu::RunLapceCommand, text_input},
    window_tab::{Focus, WindowTabData},
};
use lapce_rpc::file::PathObject;

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn open_palette(vcx: &mut VisualTestContext, cmd: &str) {
    vcx.dispatch_action(RunLapceCommand::new(cmd));
    frame(vcx);
}

fn is_open(tab: &WindowTabData) -> bool {
    tab.palette.status.get_untracked() != PaletteStatus::Inactive
}

fn kind(tab: &WindowTabData) -> PaletteKind {
    tab.palette.input.with_untracked(|i| i.kind)
}

fn item_texts(tab: &WindowTabData) -> Vec<String> {
    tab.palette.filtered_items.with_untracked(|items| {
        items.iter().map(|i| i.filter_text.clone()).collect()
    })
}

fn active_file(tab: &WindowTabData) -> Option<String> {
    tab.main_split.active_editor.get_untracked().and_then(|e| {
        e.doc().content.with_untracked(|c| {
            c.path()?
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        })
    })
}

fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    std::fs::write(dir.path().join("alpha.txt"), "1\n2\n3\n4\n5\n").unwrap();
    std::fs::write(dir.path().join("beta.txt"), "b\n").unwrap();
    std::fs::write(dir.path().join("gamma.txt"), "g\n").unwrap();
    let (view, vcx) = open_window(
        cx,
        ws,
        vec![PathObject::from_path(dir.path().join("alpha.txt"), false)],
    );
    let tab = tab(&view, vcx);
    assert!(wait_until(vcx, Duration::from_secs(20), |_| {
        proxy_connected(&tab)
            && tab
                .main_split
                .active_editor
                .get_untracked()
                .is_some_and(|e| e.doc().loaded())
    }));
    vcx.update(|window, _| window.activate_window());
    frame(vcx);
    (dir, tab, vcx)
}

#[gpui::test]
fn file_palette_filters_selects_and_opens(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);

    open_palette(vcx, "palette");
    assert!(is_open(&tab));
    assert_eq!(kind(&tab), PaletteKind::File);
    assert_eq!(tab.common.focus.get_untracked(), Focus::Palette);
    assert!(vcx.debug_bounds("palette").is_some(), "palette rendered");
    assert!(
        vcx.update(|window, _| text_input::claims_focus(window)),
        "its input holds focus"
    );
    // the proxy lists the workspace files
    assert!(wait_until(vcx, Duration::from_secs(10), |_| item_texts(
        &tab
    )
    .len()
        >= 3));
    frame(vcx);
    assert!(
        vcx.debug_bounds("palette-item-0").is_some(),
        "rows rendered"
    );

    // typing filters (fuzzy, through PaletteData)
    vcx.simulate_input("gam");
    assert!(wait_until(vcx, Duration::from_secs(5), |_| {
        item_texts(&tab)
            .first()
            .is_some_and(|t| t.contains("gamma"))
    }));
    assert_eq!(
        tab.palette
            .input_editor
            .doc()
            .buffer
            .with_untracked(|b| b.to_string()),
        "gam"
    );

    // Enter opens the selected file and closes the palette
    vcx.simulate_keystrokes("enter");
    frame(vcx);
    assert!(wait_until(vcx, Duration::from_secs(10), |_| {
        active_file(&tab).as_deref() == Some("gamma.txt")
    }));
    assert!(!is_open(&tab));
    assert!(vcx.debug_bounds("palette").is_none());
    assert_eq!(tab.common.focus.get_untracked(), Focus::Workbench);
}

#[gpui::test]
fn keyboard_navigation_click_and_dismiss(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);

    open_palette(vcx, "palette");
    assert!(wait_until(vcx, Duration::from_secs(10), |_| item_texts(
        &tab
    )
    .len()
        >= 3));
    frame(vcx);
    assert_eq!(tab.palette.index.get_untracked(), 0);
    vcx.simulate_keystrokes("down down");
    frame(vcx);
    assert_eq!(tab.palette.index.get_untracked(), 2);
    vcx.simulate_keystrokes("up");
    assert_eq!(tab.palette.index.get_untracked(), 1);

    // Esc closes
    vcx.simulate_keystrokes("escape");
    frame(vcx);
    assert!(!is_open(&tab));

    // reopen; a click on a row opens that file
    open_palette(vcx, "palette");
    assert!(wait_until(vcx, Duration::from_secs(10), |_| item_texts(
        &tab
    )
    .len()
        >= 3));
    frame(vcx);
    let wanted = item_texts(&tab)[1].clone();
    let row = vcx.debug_bounds("palette-item-1").unwrap();
    vcx.simulate_click(row.center(), Modifiers::none());
    frame(vcx);
    assert!(wait_until(vcx, Duration::from_secs(10), |_| {
        active_file(&tab).is_some_and(|f| wanted.ends_with(&f))
    }));
    assert!(!is_open(&tab));

    // reopen; a press outside the box (the editor) dismisses it
    open_palette(vcx, "palette");
    assert!(is_open(&tab));
    let origin = tab
        .main_split
        .active_editor
        .get_untracked()
        .unwrap()
        .editor
        .window_origin
        .get_untracked();
    let p = gpui::point(
        gpui::px(origin.x as f32 + 20.),
        gpui::px(origin.y as f32 + 300.),
    );
    vcx.simulate_click(p, Modifiers::none());
    frame(vcx);
    assert!(!is_open(&tab), "a press outside closes it");
}

#[gpui::test]
fn command_palette_runs_a_command(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);
    let tabs_before = tab.main_split.editor_tabs.with_untracked(|t| t.len());

    open_palette(vcx, "palette.command");
    assert_eq!(kind(&tab), PaletteKind::Command);
    assert!(wait_until(vcx, Duration::from_secs(5), |_| !item_texts(
        &tab
    )
    .is_empty()));
    vcx.simulate_input("Split Vertical");
    assert!(wait_until(vcx, Duration::from_secs(5), |_| {
        item_texts(&tab)
            .first()
            .is_some_and(|t| t == "Split Vertical")
    }));
    frame(vcx);
    vcx.simulate_keystrokes("enter");
    frame(vcx);
    assert_eq!(
        tab.main_split.editor_tabs.with_untracked(|t| t.len()),
        tabs_before + 1,
        "split_vertical ran"
    );
}

#[gpui::test]
fn line_palette_previews_and_jumps(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);

    open_palette(vcx, "palette.line");
    assert_eq!(kind(&tab), PaletteKind::Line);
    assert!(wait_until(vcx, Duration::from_secs(5), |_| item_texts(
        &tab
    )
    .len()
        == 5));
    frame(vcx);
    assert!(
        tab.palette.has_preview.get_untracked(),
        "line palette previews"
    );
    // the box fills the window tab's height while previewing
    let b = vcx.debug_bounds("palette").unwrap();
    let h = tab.layout_rect.get_untracked().height();
    assert!((f32::from(b.size.height) as f64 - (h - 10.0)).abs() < 2.0);

    vcx.simulate_input("4");
    assert!(wait_until(vcx, Duration::from_secs(5), |_| {
        item_texts(&tab).first().is_some_and(|t| t.starts_with('4'))
    }));
    vcx.simulate_keystrokes("enter");
    frame(vcx);
    let line = tab
        .main_split
        .active_editor
        .get_untracked()
        .unwrap()
        .cursor()
        .with_untracked(|c| c.offset());
    assert_eq!(line, 6, "cursor at the start of line 4");
}
