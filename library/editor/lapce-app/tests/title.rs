//! Phase 6.1: the title bar (`ui::title`) on real data: height reported to Lapce
//! (`title_height`, which feeds the panels' `available_size`), the search box opens the
//! help-and-file palette (workspace palette without a folder), Run and Debug, and the jump
//! buttons follow Lapce's location history.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use gpui::{Modifiers, VisualTestContext};
use lapce_app::{
    palette::{PaletteStatus, kind::PaletteKind},
    ui::title::TITLE_HEIGHT,
    window_tab::WindowTabData,
};
use lapce_rpc::file::PathObject;

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let p = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} rendered"))
        .center();
    vcx.simulate_click(p, Modifiers::none());
    frame(vcx);
}

fn palette_kind(tab: &WindowTabData) -> Option<PaletteKind> {
    (!matches!(tab.palette.status.get_untracked(), PaletteStatus::Inactive))
        .then(|| tab.palette.input.with_untracked(|i| i.kind))
}

#[gpui::test]
fn title_bar_layout_and_actions(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "a\n").unwrap();
    std::fs::write(&b, "b\n").unwrap();
    std::fs::write(
        dir.path().join(".lapce/run.toml"),
        "[[configs]]\nname = \"hello\"\nprogram = \"echo\"\nargs = [\"hi\"]\n",
    )
    .unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(a.clone(), false)]);
    let tab = tab(&view, vcx);
    let loaded = wait_until(vcx, Duration::from_secs(20), |_| {
        tab.main_split.active_editor_tab.get_untracked().is_some()
    });
    assert!(loaded);
    frame(vcx);

    // the bar sits on top, 37px, and Lapce knows its height
    let title = vcx.debug_bounds("title").expect("title rendered");
    assert_eq!(f32::from(title.origin.y), 0.0);
    assert!((f32::from(title.size.height) - TITLE_HEIGHT).abs() < 1.0);
    assert_eq!(tab.title_height.get_untracked(), TITLE_HEIGHT as f64);
    let window_h = tab.common.window_common.size.get_untracked().height;
    let available = tab.panel.available_size.get_untracked().height;
    assert_eq!(
        available,
        window_h - TITLE_HEIGHT as f64 - tab.status_height.get_untracked(),
        "panels' available height excludes title and status"
    );

    // nothing to jump to yet
    assert!(!tab.main_split.can_jump_location_backward(false));

    // the search box: a folder is open → help-and-file palette
    click(vcx, "title-search");
    assert_eq!(palette_kind(&tab), Some(PaletteKind::HelpAndFile));
    vcx.simulate_keystrokes("escape");
    frame(vcx);
    assert_eq!(palette_kind(&tab), None);

    // Run and Debug: lists `.lapce/run.toml`'s configs (without one, Lapce opens a run.toml
    // template in the editor instead, which closes the palette)
    click(vcx, "title-run");
    assert_eq!(palette_kind(&tab), Some(PaletteKind::RunAndDebug));
    assert!(wait_until(vcx, Duration::from_secs(10), |_| {
        tab.palette
            .filtered_items
            .with_untracked(|i| i.iter().any(|i| i.filter_text.contains("hello")))
    }));
    assert_eq!(palette_kind(&tab), Some(PaletteKind::RunAndDebug));
    vcx.simulate_keystrokes("escape");
    frame(vcx);

    // jump to a second file (what go-to-definition does): Jump Backward goes back
    tab.common.internal_command.send(
        lapce_app::command::InternalCommand::JumpToLocation {
            location: lapce_app::editor::location::EditorLocation {
                path: b.clone(),
                position: None,
                scroll_offset: None,
                ignore_unconfirmed: false,
                same_editor_tab: false,
            },
        },
    );
    let opened = wait_until(vcx, Duration::from_secs(10), |_| {
        tab.main_split
            .active_editor
            .get_untracked()
            .is_some_and(|e| {
                e.doc().content.with_untracked(|c| c.path() == Some(&b))
            })
    });
    assert!(opened);
    frame(vcx);
    assert!(tab.main_split.can_jump_location_backward(false));
    click(vcx, "title-jump-backward");
    let back = wait_until(vcx, Duration::from_secs(10), |_| {
        tab.main_split
            .active_editor
            .get_untracked()
            .is_some_and(|e| {
                e.doc().content.with_untracked(|c| c.path() == Some(&a))
            })
    });
    assert!(back, "jumped back to a.txt");
    assert!(tab.main_split.can_jump_location_forward(false));
}

#[gpui::test]
fn no_folder_search_box_opens_recent_workspaces(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    fake_home();
    let ws = lapce_app::workspace::LapceWorkspace::default();
    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    frame(vcx);
    click(vcx, "title-search");
    assert_eq!(palette_kind(&tab), Some(PaletteKind::Workspace));
}
