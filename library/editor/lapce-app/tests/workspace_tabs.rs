//! Phase 6.2: workspace tabs (`ui::workspace_tabs`) over Lapce's `WindowData`: the header shows
//! from two tabs, click switches the rendered tab, dragging reorders (`move_tab`), × closes, and
//! the header height feeds the panels' available size.

mod common;

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use gpui::{Entity, Modifiers, MouseButton, VisualTestContext, point};
use lapce_app::{command::WindowCommand, ui::window::LapceWindow};

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn bounds(
    vcx: &mut VisualTestContext,
    selector: &str,
) -> gpui::Bounds<gpui::Pixels> {
    let s: &'static str = Box::leak(selector.to_string().into_boxed_str());
    vcx.debug_bounds(s)
        .unwrap_or_else(|| panic!("{selector} rendered"))
}

fn titles(
    view: &Entity<LapceWindow>,
    vcx: &mut VisualTestContext,
) -> Vec<Option<String>> {
    vcx.update(|_, cx| {
        view.read(cx).data.window_tabs.with_untracked(|tabs| {
            tabs.iter()
                .map(|(_, t)| {
                    lapce_app::ui::workspace_tabs::workspace_title(&t.workspace)
                })
                .collect()
        })
    })
}

fn active(view: &Entity<LapceWindow>, vcx: &mut VisualTestContext) -> usize {
    vcx.update(|_, cx| view.read(cx).data.active.get_untracked())
}

#[gpui::test]
fn workspace_tabs_open_switch_reorder_close(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir_a, ws_a) = workspace("");
    let (dir_b, ws_b) = workspace("");
    let (view, vcx) = open_window(cx, ws_a, vec![]);
    frame(vcx);
    let name = |d: &tempfile::TempDir| {
        Some(d.path().file_name().unwrap().to_string_lossy().to_string())
    };

    // one tab: no header, the title bar is on top
    assert!(vcx.debug_bounds("workspace-tab-header").is_none());
    assert_eq!(f32::from(bounds(vcx, "title").origin.y), 0.0);

    // a second workspace tab (what "Open Folder in new tab" / the + button run)
    let data = vcx.update(|_, cx| view.read(cx).data.clone());
    data.run_window_command(WindowCommand::NewWorkspaceTab {
        workspace: ws_b,
        end: true,
    });
    frame(vcx);
    assert_eq!(titles(&view, vcx), vec![name(&dir_a), name(&dir_b)]);
    assert_eq!(active(&view, vcx), 1, "the new tab is active");
    let header = bounds(vcx, "workspace-tab-header");
    assert_eq!(f32::from(header.origin.y), 0.0);
    let title_y = f32::from(bounds(vcx, "title").origin.y);
    assert!(
        (title_y - f32::from(header.size.height)).abs() < 1.5,
        "title below the header"
    );
    let tab1 = tab(&view, vcx);
    assert_eq!(
        tab1.common
            .window_common
            .window_tab_header_height
            .get_untracked(),
        37.0
    );

    // click the first tab: it becomes active and is the one rendered
    let first = bounds(vcx, "workspace-tab-0");
    vcx.simulate_click(
        point(first.origin.x + gpui::px(20.), first.center().y),
        Modifiers::none(),
    );
    frame(vcx);
    assert_eq!(active(&view, vcx), 0);
    assert_eq!(
        tab(&view, vcx).workspace.path.as_deref(),
        Some(dir_a.path()),
        "tab 0 is rendered"
    );

    // drag tab 0 onto the right half of tab 1: order becomes b, a
    let from = point(first.origin.x + gpui::px(20.), first.center().y);
    let to = bounds(vcx, "workspace-tab-drop-1-right").center();
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    frame(vcx);
    for i in 1..=4 {
        let t = i as f32 / 4.0;
        let p = point(from.x + (to.x - from.x) * t, from.y);
        vcx.simulate_mouse_move(p, Some(MouseButton::Left), Modifiers::none());
        frame(vcx);
    }
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    frame(vcx);
    assert_eq!(
        titles(&view, vcx),
        vec![name(&dir_b), name(&dir_a)],
        "reordered"
    );

    // × on tab 0 closes it; one tab left, header hidden again
    let close = bounds(vcx, "workspace-tab-0");
    let close_at = point(
        close.origin.x + close.size.width - gpui::px(14.),
        close.center().y,
    );
    vcx.simulate_click(close_at, Modifiers::none());
    frame(vcx);
    assert_eq!(titles(&view, vcx), vec![name(&dir_a)]);
    assert!(vcx.debug_bounds("workspace-tab-header").is_none());
    assert_eq!(
        tab(&view, vcx)
            .common
            .window_common
            .window_tab_header_height
            .get_untracked(),
        0.0
    );
}
