//! Phase 6.6: the panel containers (`ui::panel`) around the main split, on Lapce's real
//! `PanelData`: default layout, picker toggles, resize handles (upstream clamps), and dragging a
//! picker icon onto another container to move the panel. Everything goes through GPUI dispatch.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use gpui::{Modifiers, MouseButton, VisualTestContext, point, px};
use lapce_app::{
    panel::{
        kind::PanelKind,
        position::{PanelContainerPosition, PanelPosition},
    },
    window_tab::WindowTabData,
};
use lapce_rpc::file::PathObject;

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn editor_tab_x(tab: &WindowTabData) -> f64 {
    let id = tab.main_split.active_editor_tab.get_untracked().unwrap();
    tab.main_split
        .editor_tabs
        .with_untracked(|t| t.get(&id).copied())
        .unwrap()
        .with_untracked(|t| t.window_origin.x)
}

fn bounds(
    vcx: &mut VisualTestContext,
    selector: &'static str,
) -> gpui::Bounds<gpui::Pixels> {
    vcx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} rendered"))
}

fn open<'a>(
    cx: &'a mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    let file = dir.path().join("p.txt");
    std::fs::write(&file, "panels\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let loaded = wait_until(vcx, Duration::from_secs(20), |_| {
        tab.main_split.active_editor_tab.get_untracked().is_some()
    });
    assert!(loaded);
    frame(vcx);
    frame(vcx);
    (dir, tab, vcx)
}

fn drag(
    vcx: &mut VisualTestContext,
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
) {
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    frame(vcx);
    // a few steps, so GPUI starts the drag and the views re-render in between
    for i in 1..=4 {
        let t = i as f32 / 4.0;
        let p = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        vcx.simulate_mouse_move(p, Some(MouseButton::Left), Modifiers::none());
        frame(vcx);
    }
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    frame(vcx);
}

#[gpui::test]
fn containers_follow_lapce_panel_state(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = open(cx);
    let panel = tab.panel.clone();

    // Lapce's default panel layout: whatever `PanelData` says is shown is rendered
    for pos in [
        PanelContainerPosition::Left,
        PanelContainerPosition::Bottom,
        PanelContainerPosition::Right,
    ] {
        let selector: &'static str = match pos {
            PanelContainerPosition::Left => "panel-container-Left",
            PanelContainerPosition::Bottom => "panel-container-Bottom",
            PanelContainerPosition::Right => "panel-container-Right",
        };
        assert_eq!(
            vcx.debug_bounds(selector).is_some(),
            panel.is_container_shown(&pos, false),
            "{selector}"
        );
    }
    assert!(panel.is_container_shown(&PanelContainerPosition::Left, false));
    let left = bounds(vcx, "panel-container-Left");
    let size_left = panel.size.with_untracked(|s| s.left);
    assert!(
        (f32::from(left.size.width) as f64 - size_left).abs() < 1.5,
        "left container is `size.left` wide"
    );
    assert!(
        (editor_tab_x(&tab) - f32::from(left.size.width) as f64).abs() < 1.5,
        "the editor starts after it"
    );

    // the status bar toggle hides it and the editor takes the space
    let toggle = bounds(vcx, "status-toggle-left").center();
    vcx.simulate_click(toggle, Modifiers::none());
    frame(vcx);
    assert!(vcx.debug_bounds("panel-container-Left").is_none());
    assert!(editor_tab_x(&tab).abs() < 1.0);
    vcx.simulate_click(toggle, Modifiers::none());
    frame(vcx);
    assert!(vcx.debug_bounds("panel-container-Left").is_some());

    // clicking the active panel's picker icon hides that panel; again shows it
    let active = panel
        .active_panel_at_position(&PanelPosition::LeftTop, false)
        .map(|(k, _)| k)
        .unwrap();
    let sel: &'static str =
        Box::leak(format!("panel-picker-{active:?}").into_boxed_str());
    let icon = bounds(vcx, sel).center();
    vcx.simulate_click(icon, Modifiers::none());
    frame(vcx);
    assert!(!panel.is_panel_visible(&active));
    vcx.simulate_click(icon, Modifiers::none());
    frame(vcx);
    assert!(panel.is_panel_visible(&active));
}

#[gpui::test]
fn resize_handles_use_lapce_clamps(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = open(cx);
    let panel = tab.panel.clone();

    // left: drag the right edge 60px right
    let before = panel.size.with_untracked(|s| s.left);
    let h = bounds(vcx, "panel-resize-Left").center();
    drag(vcx, h, point(h.x + px(60.), h.y));
    let after = panel.size.with_untracked(|s| s.left);
    assert!((after - (before + 60.0)).abs() < 1.5, "{before} → {after}");

    // and far left: clamped at 150
    let h = bounds(vcx, "panel-resize-Left").center();
    drag(vcx, h, point(px(5.), h.y));
    assert_eq!(panel.size.with_untracked(|s| s.left), 150.0);

    // bottom: drag the top edge 50px up
    if panel.is_container_shown(&PanelContainerPosition::Bottom, false) {
        let before = panel.size.with_untracked(|s| s.bottom);
        let h = bounds(vcx, "panel-resize-Bottom").center();
        drag(vcx, h, point(h.x, h.y - px(50.)));
        let after = panel.size.with_untracked(|s| s.bottom);
        assert!((after - (before + 50.0)).abs() < 1.5, "{before} → {after}");
    }
}

#[gpui::test]
fn dragging_a_picker_icon_moves_the_panel(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = open(cx);
    let panel = tab.panel.clone();
    let kind = PanelKind::Problem;
    assert_ne!(
        panel.panel_position(&kind).map(|(_, p)| p),
        Some(PanelPosition::LeftBottom)
    );

    let from = bounds(vcx, "panel-picker-Problem").center();
    // the left container's lower half is `LeftBottom`
    let left = bounds(vcx, "panel-container-Left");
    let to = point(
        left.origin.x + left.size.width / 2.0,
        left.origin.y + left.size.height * 0.75,
    );
    drag(vcx, from, to);

    assert_eq!(
        panel.panel_position(&kind).map(|(_, p)| p),
        Some(PanelPosition::LeftBottom),
        "moved to the left container's bottom half"
    );
    assert!(
        tab.common.dragging.with_untracked(|d| d.is_none()),
        "drag ended"
    );
    assert!(vcx.debug_bounds("panel-picker-Problem").is_some());
}
