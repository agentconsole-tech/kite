//! Phase 8.2 / 8.3: the global search and source control panels on real data: the proxy's
//! workspace search (typed into the panel's input, results grouped by file, fold a file, click a
//! match to jump) and git through the proxy (changed files listed with their kind, a checkbox
//! toggles inclusion, the commit message editor takes typing, Commit commits).

mod common;

use std::{path::Path, process::Command, time::Duration};

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, VisualTestContext};
use lapce_app::{
    panel::kind::PanelKind,
    ui::text_input,
    window_tab::{Focus, WindowTabData},
};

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

fn show_panel(tab: &WindowTabData, vcx: &mut VisualTestContext, kind: PanelKind) {
    tab.panel.show_panel(&kind);
    tab.common.focus.set(Focus::Panel(kind));
    frame(vcx);
    frame(vcx);
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[gpui::test]
fn global_search_finds_folds_and_jumps(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    std::fs::write(dir.path().join("one.txt"), "hay\nneedle here\nhay\n").unwrap();
    std::fs::write(dir.path().join("two.txt"), "a needle\nand another needle\n")
        .unwrap();
    std::fs::write(dir.path().join("none.txt"), "nothing\n").unwrap();
    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    assert!(wait_until(vcx, Duration::from_secs(20), |_| {
        proxy_connected(&tab)
    }));

    show_panel(&tab, vcx, PanelKind::Search);
    assert!(bounds(vcx, "global-search").is_some(), "panel rendered");
    assert!(
        vcx.update(|window, _| text_input::claims_focus(window)),
        "its input has focus"
    );
    vcx.simulate_input("needle");
    let found = wait_until(vcx, Duration::from_secs(20), |_| {
        tab.global_search
            .search_result
            .with_untracked(|r| r.len() == 2)
    });
    assert!(found, "two files match");
    frame(vcx);
    // 2 headers + 1 + 2 matches
    assert!(bounds(vcx, "global-search-row-4").is_some(), "five rows");

    // fold the first file: its match rows go away
    let first = bounds(vcx, "global-search-row-0").unwrap();
    vcx.simulate_click(first.center(), Modifiers::none());
    frame(vcx);
    assert!(bounds(vcx, "global-search-row-4").is_none());
    vcx.simulate_click(first.center(), Modifiers::none());
    frame(vcx);
    assert!(bounds(vcx, "global-search-row-4").is_some());

    // click the match under "one.txt" (line 2): it opens there
    let (one_index, _) = tab.global_search.search_result.with_untracked(|r| {
        r.get_index_of(&dir.path().join("one.txt"))
            .map(|i| (i, ()))
            .unwrap()
    });
    // rows: header(0), its matches, header, its matches
    let row = if one_index == 0 { 1 } else { 4 };
    let m = bounds(vcx, &format!("global-search-row-{row}")).unwrap();
    vcx.simulate_click(m.center(), Modifiers::none());
    let opened = wait_until(vcx, Duration::from_secs(10), |_| {
        tab.main_split
            .active_editor
            .get_untracked()
            .is_some_and(|e| {
                e.doc().content.with_untracked(|c| {
                    c.path().is_some_and(|p| p.ends_with("one.txt"))
                }) && e.doc().loaded()
            })
    });
    assert!(opened);
    let e = tab.main_split.active_editor.get_untracked().unwrap();
    assert!(
        wait_until(vcx, Duration::from_secs(5), |_| {
            e.cursor().with_untracked(|c| c.offset()) == 4
        }),
        "cursor on line 2"
    );
}

#[gpui::test]
fn source_control_lists_toggles_and_commits(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "t"]);
    git(dir.path(), &["config", "user.email", "t@t"]);
    std::fs::write(dir.path().join("kept.txt"), "v1\n").unwrap();
    std::fs::write(dir.path().join("other.txt"), "v1\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    std::fs::write(dir.path().join("kept.txt"), "v2\n").unwrap();
    std::fs::write(dir.path().join("other.txt"), "v2\n").unwrap();
    std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();

    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    let listed = wait_until(vcx, Duration::from_secs(20), |_| {
        tab.source_control
            .file_diffs
            .with_untracked(|d| d.len() == 3)
    });
    assert!(listed, "three changes from the proxy");

    show_panel(&tab, vcx, PanelKind::SourceControl);
    assert!(bounds(vcx, "source-control").is_some());
    assert!(bounds(vcx, "scm-change-2").is_some(), "three rows");

    // untick other.txt (it stays out of the commit)
    let other = tab
        .source_control
        .file_diffs
        .with_untracked(|d| d.get_index_of(&dir.path().join("other.txt")).unwrap());
    let check = bounds(vcx, &format!("scm-check-{other}")).unwrap();
    vcx.simulate_click(check.center(), Modifiers::none());
    frame(vcx);
    assert!(
        !tab.source_control
            .file_diffs
            .with_untracked(|d| { d.get(&dir.path().join("other.txt")).unwrap().1 })
    );

    // the commit message editor takes typing while the panel has focus
    let msg = bounds(vcx, "commit-message").unwrap();
    vcx.simulate_click(msg.center(), Modifiers::none());
    frame(vcx);
    assert_eq!(
        tab.common.focus.get_untracked(),
        Focus::Panel(PanelKind::SourceControl)
    );
    vcx.simulate_input("second commit");
    frame(vcx);
    assert_eq!(
        tab.source_control
            .editor
            .doc()
            .buffer
            .with_untracked(|b| b.to_string()),
        "second commit"
    );

    // Commit: kept.txt and new.txt are committed, other.txt stays modified
    let button = bounds(vcx, "commit-button").unwrap();
    vcx.simulate_click(button.center(), Modifiers::none());
    let committed = wait_until(vcx, Duration::from_secs(20), |_| {
        git(dir.path(), &["log", "--oneline"]).lines().count() == 2
    });
    assert!(committed, "a second commit exists");
    assert_eq!(
        git(dir.path(), &["log", "-1", "--format=%s"]).trim(),
        "second commit"
    );
    // compare committed content (same-size edits within one second can look clean to
    // `git status`'s stat check after libgit2 rewrites the index)
    let show = |f: &str| git(dir.path(), &["show", &format!("HEAD:{f}")]);
    assert_eq!(show("kept.txt"), "v2\n", "ticked: committed");
    assert_eq!(show("new.txt"), "new\n", "ticked: committed");
    assert_eq!(
        show("other.txt"),
        "v1\n",
        "unticked: left out of the commit"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("other.txt")).unwrap(),
        "v2\n"
    );
    assert_eq!(
        tab.source_control
            .editor
            .doc()
            .buffer
            .with_untracked(|b| b.to_string()),
        "",
        "the message editor is cleared"
    );
}
