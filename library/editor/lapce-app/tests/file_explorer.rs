//! Phase 8.1: the file explorer panel (`ui::file_explorer`) over Lapce's `FileExplorerData` and
//! the proxy's real directory reads: the tree renders, a click expands a folder and selects, a
//! double-click opens a file, renaming through the inline input renames on disk, and the Open
//! Editors section lists open files.

mod common;

use std::time::Duration;

use common::*;
use floem::{
    reactive::{SignalGet, SignalUpdate, SignalWith},
    views::VirtualVector,
};
use gpui::{Modifiers, MouseButton, VisualTestContext};
use lapce_app::{
    file_explorer::node::FileNodeVirtualList,
    panel::kind::PanelKind,
    ui::text_input,
    window_tab::{Focus, WindowTabData},
};
use lapce_rpc::file::FileNodeViewKind;

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

/// The rows as the view shows them: (index, file name, is_dir).
fn rows(tab: &WindowTabData) -> Vec<(usize, String, bool)> {
    let fe = &tab.file_explorer;
    let mut list =
        FileNodeVirtualList::new(fe.root.get_untracked(), fe.naming.get_untracked());
    let n = list.total_len();
    list.slice(0..n)
        .enumerate()
        .map(|(i, node)| {
            let name = match &node.kind {
                FileNodeViewKind::Path(p) => p
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_default(),
                _ => "<naming>".to_string(),
            };
            (i, name, node.is_dir)
        })
        .collect()
}

fn row_index(tab: &WindowTabData, name: &str) -> usize {
    rows(tab)
        .into_iter()
        .find(|(_, n, _)| n == name)
        .unwrap_or_else(|| panic!("{name} in {:?}", rows(tab)))
        .0
}

fn row_point(vcx: &mut VisualTestContext, i: usize) -> gpui::Point<gpui::Pixels> {
    let s: &'static str = Box::leak(format!("file-node-{i}").into_boxed_str());
    vcx.debug_bounds(s)
        .unwrap_or_else(|| panic!("row {i} rendered"))
        .center()
}

fn click_count(vcx: &mut VisualTestContext, p: gpui::Point<gpui::Pixels>, n: usize) {
    for count in 1..=n {
        vcx.simulate_event(gpui::MouseDownEvent {
            position: p,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: count,
            first_mouse: false,
        });
        vcx.simulate_event(gpui::MouseUpEvent {
            position: p,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: count,
        });
    }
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
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/lib.rs"), "lib\n").unwrap();
    std::fs::write(dir.path().join("alpha.txt"), "a\n").unwrap();
    std::fs::write(dir.path().join("beta.txt"), "b\n").unwrap();
    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    // the proxy reads the workspace root
    assert!(wait_until(vcx, Duration::from_secs(20), |_| {
        rows(&tab).iter().any(|(_, n, _)| n == "beta.txt")
    }));
    frame(vcx);
    frame(vcx);
    (dir, tab, vcx)
}

#[gpui::test]
fn tree_expands_selects_and_opens(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);
    assert!(
        vcx.debug_bounds("file-explorer").is_some(),
        "panel rendered"
    );
    let names: Vec<_> = rows(&tab).into_iter().map(|(_, n, _)| n).collect();
    assert!(
        names.contains(&"src".to_string())
            && names.contains(&"alpha.txt".to_string())
    );
    assert!(
        !names.contains(&"lib.rs".to_string()),
        "src starts collapsed"
    );

    // click a folder: it opens (the proxy reads it) and is selected
    let src = row_index(&tab, "src");
    let p = row_point(vcx, src);
    click_count(vcx, p, 1);
    assert!(wait_until(vcx, Duration::from_secs(10), |_| {
        rows(&tab).iter().any(|(_, n, _)| n == "lib.rs")
    }));
    frame(vcx);
    assert!(vcx.debug_bounds("file-node-0").is_some());
    assert_eq!(
        tab.common.focus.get_untracked(),
        Focus::Panel(PanelKind::FileExplorer)
    );
    assert!(matches!(
        tab.file_explorer.select.get_untracked(),
        Some(FileNodeViewKind::Path(p)) if p.ends_with("src")
    ));

    // double-click a file: it opens in the editor
    let beta = row_index(&tab, "beta.txt");
    let p = row_point(vcx, beta);
    click_count(vcx, p, 2);
    assert!(wait_until(vcx, Duration::from_secs(10), |_| {
        tab.main_split
            .active_editor
            .get_untracked()
            .is_some_and(|e| {
                e.doc().content.with_untracked(|c| {
                    c.path().is_some_and(|p| p.ends_with("beta.txt"))
                })
            })
    }));

    // the Open Editors section lists it
    frame(vcx);
    assert!(vcx.debug_bounds("open-editor-beta.txt").is_some());
}

#[gpui::test]
fn rename_through_the_inline_input(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, tab, vcx) = setup(cx);
    // select it without opening it: a click opens a preview tab, and renaming an *open* file
    // makes upstream lapce-proxy panic (`GetInlayHints` unwraps the old buffer,
    // lapce-proxy/src/dispatch.rs), which is not this port's to change
    tab.file_explorer
        .select
        .set(Some(FileNodeViewKind::Path(dir.path().join("alpha.txt"))));
    tab.common.focus.set(Focus::Panel(PanelKind::FileExplorer));
    frame(vcx);

    // Lapce's rename on the selected node (the `rename` command / context menu)
    tab.file_explorer.rename_selected();
    frame(vcx);
    frame(vcx);
    assert!(
        vcx.debug_bounds("file-explorer-naming").is_some(),
        "input shown"
    );
    assert!(
        vcx.update(|window, _| text_input::claims_focus(window)),
        "input focused"
    );
    // prefilled with the name, the part before the extension selected
    let naming = &tab.file_explorer.naming_editor_data;
    assert_eq!(
        naming.doc().buffer.with_untracked(|b| b.to_string()),
        "alpha.txt"
    );
    let sel = naming.cursor().with_untracked(|c| match &c.mode {
        lapce_core::cursor::CursorMode::Insert(s) => {
            let r = s.regions()[0];
            (r.start.min(r.end), r.start.max(r.end))
        }
        _ => (0, 0),
    });
    assert_eq!(sel, (0, 5), "\"alpha\" selected");

    vcx.simulate_input("gamma");
    frame(vcx);
    vcx.simulate_keystrokes("enter");
    let renamed = wait_until(vcx, Duration::from_secs(10), |_| {
        dir.path().join("gamma.txt").exists()
            && !dir.path().join("alpha.txt").exists()
    });
    assert!(renamed, "renamed on disk");
    assert!(wait_until(vcx, Duration::from_secs(10), |_| {
        rows(&tab).iter().any(|(_, n, _)| n == "gamma.txt")
    }));
}
