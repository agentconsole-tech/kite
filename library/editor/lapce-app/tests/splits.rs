//! Phase 6.3: Lapce's main split tree rendered by `SplitView`, on real data.
//! `split_vertical` (Lapce's own command) → two editor tabs side by side; their laid-out rects
//! are written back to `EditorTabData` (Floem `on_resize`); dragging the border resizes them.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use lapce_app::{
    main_split::SplitContent, ui::menu::RunLapceCommand, window_tab::WindowTabData,
};
use lapce_rpc::file::PathObject;

fn tab_rects(tab: &WindowTabData) -> Vec<floem::kurbo::Rect> {
    let root = tab.main_split.root_split;
    let split = tab
        .main_split
        .splits
        .with_untracked(|s| s.get(&root).copied())
        .unwrap();
    split.with_untracked(|s| {
        s.children
            .iter()
            .filter_map(|(_, c)| match c {
                SplitContent::EditorTab(id) => tab
                    .main_split
                    .editor_tabs
                    .with_untracked(|t| t.get(id).copied())
                    .map(|t| t.with_untracked(|t| t.layout_rect)),
                SplitContent::Split(_) => None,
            })
            .collect()
    })
}

#[gpui::test]
fn split_vertical_lays_out_and_resizes(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("s.txt");
    std::fs::write(&file, "split me\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let loaded = wait_until(vcx, Duration::from_secs(20), |_| {
        tab.main_split.active_editor_tab.get_untracked().is_some()
    });
    assert!(loaded);
    vcx.run_until_parked();
    assert_eq!(tab_rects(&tab).len(), 1);

    vcx.dispatch_action(RunLapceCommand::new("split_vertical"));
    vcx.run_until_parked();
    // a frame to lay out and record, another to settle
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();

    let rects = tab_rects(&tab);
    println!("after split: {rects:?}");
    assert_eq!(rects.len(), 2, "two editor tabs");
    let (a, b) = (rects[0], rects[1]);
    assert!(a.width() > 100.0 && b.width() > 100.0, "both laid out");
    assert!((a.width() - b.width()).abs() < 2.0, "equal halves");
    assert!((b.x0 - a.x1).abs() < 1.0, "side by side");

    // drag the boundary 100px right (window coords: split origin + border x)
    // the left tab's window origin is the split's origin (its x0 is 0)
    let origin = tab
        .main_split
        .editor_tabs
        .with_untracked(|t| {
            t.values()
                .find(|t| t.with_untracked(|t| t.layout_rect.x0 == 0.0))
                .copied()
        })
        .map(|t| t.with_untracked(|t| t.window_origin))
        .unwrap();
    let split_origin_x = origin.x;
    let y = (origin.y + a.height() / 2.0) as f32;
    let x0 = (split_origin_x + b.x0 + 2.0) as f32;
    let p = |x: f32| gpui::point(gpui::px(x), gpui::px(y));
    vcx.simulate_mouse_down(p(x0), gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_mouse_move(
        p(x0 + 50.0),
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    vcx.simulate_mouse_move(
        p(x0 + 100.0),
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    vcx.simulate_mouse_up(
        p(x0 + 100.0),
        gpui::MouseButton::Left,
        gpui::Modifiers::none(),
    );
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();

    let after = tab_rects(&tab);
    println!("after drag: {after:?}");
    assert!(
        (after[0].width() - (a.width() + 100.0)).abs() < 3.0,
        "left grew by the drag: {} -> {}",
        a.width(),
        after[0].width()
    );
    assert!((after[1].width() - (b.width() - 100.0)).abs() < 3.0);
}
