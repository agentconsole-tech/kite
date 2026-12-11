//! Phase 6.8: layout persistence through Lapce's own `LapceDb` (verbatim `db.rs`). A window's
//! splits, open files, panel sizes and an editor's scroll offset are saved (`save_window_tab`, as
//! when a workspace tab closes), and a new window on the same workspace restores them through
//! `WindowTabData::new` → `WorkspaceInfo::split.to_data`, rendered by the GPUI views.

mod common;

use std::{sync::Arc, time::Duration};

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith, use_context};
use gpui::VisualTestContext;
use lapce_app::{
    command::InternalCommand,
    db::LapceDb,
    editor::location::EditorLocation,
    editor_tab::EditorTabChild,
    main_split::SplitContent,
    ui::{menu::RunLapceCommand, window::LapceWindow},
    window::{TabsInfo, WindowInfo},
    window_tab::WindowTabData,
};
use lapce_rpc::file::PathObject;

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

/// (file name, scroll y) of each editor tab's active editor, left to right.
fn editors(tab: &WindowTabData) -> Vec<(String, f64)> {
    let mut tabs: Vec<_> = tab.main_split.editor_tabs.with_untracked(|t| {
        t.values()
            .filter_map(|t| {
                t.with_untracked(|t| {
                    let (_, _, child) = t.children.get(t.active)?;
                    let EditorTabChild::Editor(id) = child else {
                        return None;
                    };
                    let e = tab.main_split.editors.editor_untracked(*id)?;
                    let name = e.doc().content.with_untracked(|c| {
                        c.path()?
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                    })?;
                    Some((
                        t.layout_rect.x0,
                        name,
                        e.editor.viewport.get_untracked().y0,
                    ))
                })
            })
            .collect()
    });
    tabs.sort_by(|a, b| a.0.total_cmp(&b.0));
    tabs.into_iter().map(|(_, n, y)| (n, y)).collect()
}

#[gpui::test]
fn splits_files_panels_and_scroll_are_restored(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let long: String = (0..300).map(|i| format!("line {i}\n")).collect();
    let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
    std::fs::write(&a, &long).unwrap();
    std::fs::write(&b, &long).unwrap();

    // ---- session 1: a | b, left panel 300 wide, b scrolled ----
    let (view, vcx) = open_window(
        cx,
        ws.clone(),
        vec![PathObject::from_path(a.clone(), false)],
    );
    let tab1 = tab(&view, vcx);
    let tab_of = |v: &gpui::Entity<LapceWindow>, vcx: &mut VisualTestContext| {
        vcx.update(|_, cx| v.read(cx).active_tab().unwrap())
    };
    assert!(wait_until(vcx, Duration::from_secs(20), |_| {
        tab1.main_split
            .active_editor
            .get_untracked()
            .is_some_and(|e| e.doc().loaded())
    }));
    vcx.dispatch_action(RunLapceCommand::new("split_vertical"));
    frame(vcx);
    tab1.common
        .internal_command
        .send(InternalCommand::GoToLocation {
            location: EditorLocation {
                path: b.clone(),
                position: None,
                scroll_offset: None,
                ignore_unconfirmed: false,
                same_editor_tab: false,
            },
        });
    assert!(wait_until(vcx, Duration::from_secs(10), |_| {
        editors(&tab1).iter().any(|(n, _)| n == "b.txt")
    }));
    let b_editor = tab1.main_split.active_editor.get_untracked().unwrap();
    // the doc must be loaded (tall enough) before it can scroll
    assert!(wait_until(vcx, Duration::from_secs(10), |_| b_editor
        .doc()
        .loaded()));
    frame(vcx);
    b_editor.confirmed.set(true);
    b_editor
        .editor
        .scroll_to
        .set(Some(floem::kurbo::Vec2::new(0.0, 200.0)));
    tab1.panel.size.update(|s| s.left = 300.0);
    frame(vcx);
    frame(vcx);
    let before = editors(&tab1);
    assert_eq!(before.len(), 2, "{before:?}");
    let mut names: Vec<_> = before.iter().map(|(n, _)| n.clone()).collect();
    names.sort();
    assert_eq!(names, vec!["a.txt", "b.txt"]);
    assert!(
        before.contains(&("b.txt".to_string(), 200.0)),
        "b scrolled: {before:?}"
    );

    // Lapce saves a workspace tab when it closes
    let db: Arc<LapceDb> = vcx.update(|_, _| use_context().unwrap());
    db.save_window_tab(tab1.clone()).unwrap();
    let saved = wait_until(vcx, Duration::from_secs(10), |_| {
        db.get_workspace_info(&ws)
            .is_ok_and(|i| i.split.children.len() == 2)
    });
    assert!(saved, "workspace info written");

    // ---- session 2: a new window on the same workspace ----
    let info = WindowInfo {
        size: floem::kurbo::Size::new(800.0, 600.0),
        pos: floem::kurbo::Point::ZERO,
        maximised: false,
        tabs: TabsInfo {
            active_tab: 0,
            workspaces: vec![ws.clone()],
        },
    };
    let (view2, vcx2) = cx.add_window_view(move |window, cx| {
        LapceWindow::new(info, vec![], window, cx)
    });
    vcx2.run_until_parked();
    let tab2 = tab_of(&view2, vcx2);
    let restored = wait_until(vcx2, Duration::from_secs(20), |vcx| {
        frame(vcx);
        editors(&tab2) == before
    });
    let after = editors(&tab2);
    assert!(restored, "restored {after:?}, saved {before:?}");
    assert_eq!(
        tab2.panel.size.with_untracked(|s| s.left),
        300.0,
        "panel size"
    );
    let root = tab2.main_split.root_split;
    let kinds = tab2.main_split.splits.with_untracked(|s| {
        s.get(&root).unwrap().with_untracked(|s| {
            s.children
                .iter()
                .map(|(_, c)| matches!(c, SplitContent::EditorTab(_)))
                .collect::<Vec<_>>()
        })
    });
    assert_eq!(kinds, vec![true, true], "two editor tabs side by side");
}
