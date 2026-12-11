//! Phase 6.4: the editor tab header (`ui::editor_tab`) on real data: drag a tab onto another
//! tab's half to reorder, onto the content's outer quarter to split, middle-click to close, and
//! the Split / Close All buttons. Real GPUI mouse events throughout.

mod common;

use std::{path::PathBuf, time::Duration};

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, MouseButton, VisualTestContext, point};
use lapce_app::{
    command::InternalCommand, editor::location::EditorLocation,
    editor_tab::EditorTabChild, window_tab::WindowTabData,
};

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn bounds(
    vcx: &mut VisualTestContext,
    selector: String,
) -> gpui::Bounds<gpui::Pixels> {
    let s: &'static str = Box::leak(selector.clone().into_boxed_str());
    vcx.debug_bounds(s)
        .unwrap_or_else(|| panic!("{selector} rendered"))
}

/// File names per editor tab, in split order.
fn layout(tab: &WindowTabData) -> Vec<Vec<String>> {
    let mut tabs: Vec<_> = tab.main_split.editor_tabs.with_untracked(|t| {
        t.values()
            .map(|t| {
                t.with_untracked(|t| {
                    (
                        t.layout_rect.x0,
                        t.layout_rect.y0,
                        t.children
                            .iter()
                            .filter_map(|(_, _, c)| match c {
                                EditorTabChild::Editor(id) => tab
                                    .main_split
                                    .editors
                                    .editor_untracked(*id)
                                    .and_then(|e| {
                                        e.doc().content.with_untracked(|c| {
                                            c.path().and_then(|p| {
                                                p.file_name().map(|n| {
                                                    n.to_string_lossy().to_string()
                                                })
                                            })
                                        })
                                    }),
                                _ => None,
                            })
                            .collect::<Vec<_>>(),
                    )
                })
            })
            .collect()
    });
    tabs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    tabs.into_iter().map(|(_, _, c)| c).collect()
}

fn open_file(tab: &WindowTabData, vcx: &mut VisualTestContext, path: PathBuf) {
    tab.common
        .internal_command
        .send(InternalCommand::GoToLocation {
            location: EditorLocation {
                path: path.clone(),
                position: None,
                scroll_offset: None,
                ignore_unconfirmed: false,
                same_editor_tab: false,
            },
        });
    let ok = wait_until(vcx, Duration::from_secs(10), |_| {
        tab.main_split
            .active_editor
            .get_untracked()
            .is_some_and(|e| {
                e.doc().content.with_untracked(|c| c.path() == Some(&path))
            })
    });
    assert!(ok, "opened {path:?}");
    // confirm it (a double-click on the tab), so the next open doesn't replace it
    if let Some(e) = tab.main_split.active_editor.get_untracked() {
        e.confirmed.set(true);
    }
    frame(vcx);
}

fn drag(
    vcx: &mut VisualTestContext,
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
) {
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    frame(vcx);
    for i in 1..=5 {
        let t = i as f32 / 5.0;
        let p = point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        vcx.simulate_mouse_move(p, Some(MouseButton::Left), Modifiers::none());
        frame(vcx);
    }
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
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
    for n in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(dir.path().join(n), format!("{n}\n")).unwrap();
    }
    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    // the default panels take space; hide them so the editor area is wide
    tab.panel.toggle_container_visual(
        &lapce_app::panel::position::PanelContainerPosition::Left,
    );
    for n in ["a.txt", "b.txt", "c.txt"] {
        open_file(&tab, vcx, dir.path().join(n));
    }
    (dir, tab, vcx)
}

#[gpui::test]
fn drag_reorders_tabs(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);
    assert_eq!(layout(&tab), vec![vec!["a.txt", "b.txt", "c.txt"]]);

    // a.txt onto the right half of c.txt → b, c, a
    let from = bounds(vcx, "editor-tab-0".into()).center();
    let to = bounds(vcx, "editor-tab-drop-2-right".into()).center();
    drag(vcx, from, to);
    assert_eq!(layout(&tab), vec![vec!["b.txt", "c.txt", "a.txt"]]);
}

#[gpui::test]
fn drag_to_content_edge_splits(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);
    let editor_tab_id = tab.main_split.active_editor_tab.get_untracked().unwrap();

    // c.txt onto the right quarter of the content → a new split on the right
    let from = bounds(vcx, "editor-tab-2".into()).center();
    let content = bounds(vcx, format!("editor-tab-drop-{}", editor_tab_id.to_raw()));
    let to = point(
        content.origin.x + content.size.width * 0.9,
        content.origin.y + content.size.height * 0.5,
    );
    drag(vcx, from, to);
    frame(vcx);
    assert_eq!(
        layout(&tab),
        vec![vec!["a.txt", "b.txt"], vec!["c.txt"]],
        "c.txt moved into a new split to the right"
    );
}

#[gpui::test]
fn middle_click_split_and_close_all(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);

    // middle click closes that tab
    let b = bounds(vcx, "editor-tab-1".into()).center();
    vcx.simulate_mouse_down(b, MouseButton::Middle, Modifiers::none());
    vcx.simulate_mouse_up(b, MouseButton::Middle, Modifiers::none());
    frame(vcx);
    assert_eq!(layout(&tab), vec![vec!["a.txt", "c.txt"]]);

    // Split Horizontally: the active editor opens in a second editor tab
    let split = bounds(vcx, "editor-tab-split".into()).center();
    vcx.simulate_click(split, Modifiers::none());
    frame(vcx);
    assert_eq!(layout(&tab).len(), 2);

    // Close All (one of the two editor tabs' buttons; both carry the same selector)
    let close_all = bounds(vcx, "editor-tab-close-all".into()).center();
    vcx.simulate_click(close_all, Modifiers::none());
    frame(vcx);
    assert_eq!(layout(&tab).len(), 1, "one editor tab closed");
}
