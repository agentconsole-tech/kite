//! Phase 6.5: the diff editor tab child (`ui::diff_editor`) and the editors' breadcrumbs
//! (`ui::breadcrumbs`) on real data: Lapce's `OpenDiffFiles` shows both sides, a press picks the
//! focused side (`focus_right`), scrolling is mirrored, and "Expand All" opens folded lines.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, VisualTestContext};
use lapce_core::buffer::diff::DiffLines;
use lapce_app::{
    command::InternalCommand, editor::EditorViewKind, editor_tab::EditorTabChild,
    ui::breadcrumbs::sections, window_tab::WindowTabData,
};
use lapce_rpc::file::PathObject;

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn diff_data(
    tab: &WindowTabData,
) -> Option<lapce_app::editor::diff::DiffEditorData> {
    let id = tab.main_split.active_editor_tab.get_untracked()?;
    let child = tab
        .main_split
        .editor_tabs
        .with_untracked(|t| t.get(&id).copied())?
        .with_untracked(|t| t.children.get(t.active).map(|c| c.2.clone()))?;
    match child {
        EditorTabChild::DiffEditor(id) => tab
            .main_split
            .diff_editors
            .with_untracked(|d| d.get(&id).cloned()),
        _ => None,
    }
}

fn skipped(e: &lapce_app::editor::EditorData) -> usize {
    e.kind.with_untracked(|k| match k {
        EditorViewKind::Diff(info) => info
            .changes
            .iter()
            .filter_map(|c| match c {
                DiffLines::Both(b) => b.skip.as_ref().map(|s| s.len()),
                _ => None,
            })
            .sum(),
        _ => 0,
    })
}

#[gpui::test]
fn breadcrumbs_show_the_workspace_relative_path(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    std::fs::create_dir_all(dir.path().join("src/ui")).unwrap();
    let file = dir.path().join("src/ui/mod.rs");
    std::fs::write(&file, "x\n").unwrap();
    assert_eq!(
        sections(&ws, file.clone()),
        vec!["src".to_string(), "ui".to_string(), "mod.rs".to_string()]
    );
    let (_view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let shown = wait_until(vcx, Duration::from_secs(20), |vcx| {
        vcx.debug_bounds("editor-breadcrumbs").is_some()
    });
    assert!(shown, "the breadcrumbs row is rendered above the editor");
}

#[gpui::test]
fn diff_editor_sides_focus_scroll_and_expand(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    // 200 equal lines around one change: the unchanged runs fold into "Hidden Lines" bars
    let mut left = String::new();
    let mut right = String::new();
    for i in 0..200 {
        left.push_str(&format!("line {i}\n"));
        right.push_str(&if i == 100 {
            "changed\n".to_string()
        } else {
            format!("line {i}\n")
        });
    }
    let (l, r) = (dir.path().join("l.txt"), dir.path().join("r.txt"));
    std::fs::write(&l, &left).unwrap();
    std::fs::write(&r, &right).unwrap();
    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    tab.common
        .internal_command
        .send(InternalCommand::OpenDiffFiles {
            left_path: l.clone(),
            right_path: r.clone(),
        });
    let ready = wait_until(vcx, Duration::from_secs(20), |_| {
        diff_data(&tab).is_some_and(|d| skipped(&d.right) > 0)
    });
    assert!(ready, "diff computed with folded sections");
    frame(vcx);
    frame(vcx);
    let diff = diff_data(&tab).unwrap();

    // both sides laid out side by side
    let (lo, ro) = (
        diff.left.editor.window_origin.get_untracked(),
        diff.right.editor.window_origin.get_untracked(),
    );
    assert!(
        ro.x > lo.x + 50.0,
        "right side is to the right: {lo:?} {ro:?}"
    );

    // a press on the left side focuses it, on the right side the right one
    let p = |o: floem::kurbo::Point| {
        gpui::point(gpui::px(o.x as f32 + 40.), gpui::px(o.y as f32 + 10.))
    };
    vcx.simulate_click(p(lo), Modifiers::none());
    frame(vcx);
    assert!(!diff.focus_right.get_untracked());
    vcx.simulate_click(p(ro), Modifiers::none());
    frame(vcx);
    assert!(diff.focus_right.get_untracked());

    // scrolling one side scrolls the other (upstream's sync effects)
    diff.right
        .editor
        .scroll_to
        .set(Some(floem::kurbo::Vec2::new(0.0, 40.0)));
    frame(vcx);
    frame(vcx);
    let (lv, rv) = (
        diff.left.viewport().get_untracked(),
        diff.right.viewport().get_untracked(),
    );
    assert!(rv.y0 > 0.0, "right scrolled: {rv:?}");
    assert_eq!(lv.y0, rv.y0, "left follows");

    // "Expand All" on a bar unfolds that section on both sides
    diff.right
        .editor
        .scroll_to
        .set(Some(floem::kurbo::Vec2::new(0.0, 0.0)));
    frame(vcx);
    frame(vcx);
    let before = (skipped(&diff.left), skipped(&diff.right));
    let bar = vcx
        .debug_bounds("diff-expand-all-0")
        .expect("a Hidden Lines bar is shown");
    vcx.simulate_click(bar.center(), Modifiers::none());
    frame(vcx);
    let after = (skipped(&diff.left), skipped(&diff.right));
    assert!(
        after.0 < before.0 && after.1 < before.1,
        "{before:?} → {after:?}"
    );
}
