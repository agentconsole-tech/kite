//! Phase 6.7: the status bar (`ui::status`) on real data in the window: cursor / selection text,
//! line ending, language, modal mode, git branch from the proxy, diagnostic counts, LSP progress,
//! and every click target (palettes, Problems panel, panel container toggles).

mod common;

use std::{path::Path, process::Command, time::Duration};

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Entity, Modifiers, MouseButton, VisualTestContext};
use lapce_core::{cursor::CursorMode, selection::Selection};
use lapce_app::{
    editor::EditorData,
    editor_tab::EditorTabChild,
    palette::{PaletteStatus, kind::PaletteKind},
    panel::{kind::PanelKind, position::PanelContainerPosition},
    ui::{status::Shown, window::LapceWindow},
    window_tab::WindowTabData,
};
use lapce_rpc::file::PathObject;

fn active_editor(tab: &WindowTabData) -> Option<EditorData> {
    let id = tab.main_split.active_editor_tab.get_untracked()?;
    let editor_tab = tab
        .main_split
        .editor_tabs
        .with_untracked(|t| t.get(&id).copied())?;
    let child = editor_tab
        .with_untracked(|t| t.children.get(t.active).map(|c| c.2.clone()))?;
    match child {
        EditorTabChild::Editor(id) => tab.main_split.editors.editor_untracked(id),
        _ => None,
    }
}

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn shown(view: &Entity<LapceWindow>, vcx: &mut VisualTestContext) -> Shown {
    frame(vcx);
    vcx.update(|_, cx| {
        view.read(cx)
            .status_bar()
            .expect("status bar rendered")
            .read(cx)
            .shown()
            .clone()
    })
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let p = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} rendered"))
        .center();
    vcx.simulate_mouse_down(p, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(p, MouseButton::Left, Modifiers::none());
    frame(vcx);
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?}");
}

#[gpui::test]
fn editor_items_follow_the_cursor_and_open_palettes(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("s.rs");
    std::fs::write(&file, "fn main() {\n    let x = 1;\n}\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let loaded = wait_until(vcx, Duration::from_secs(20), |_| {
        active_editor(&tab).is_some_and(|e| e.doc().loaded())
    });
    assert!(loaded);
    let e = active_editor(&tab).unwrap();

    let s = shown(&view, vcx);
    assert_eq!(s.cursor.as_deref(), Some("Ln 1, Col 1, Char 0"));
    assert_eq!(s.line_ending.as_deref(), Some("LF"));
    assert_eq!(s.language.as_deref(), Some("Rust"));
    assert_eq!(s.mode, None, "mode hidden when not modal");
    assert_eq!((s.errors, s.warnings), (0, 0));

    // a selection on line 2, then multiple cursors
    e.cursor()
        .update(|c| c.set_insert(Selection::region(16, 21)));
    let s = shown(&view, vcx);
    assert_eq!(
        s.cursor.as_deref(),
        Some("Ln 2, Col 5, Char 16 (5 selected)")
    );
    e.cursor().update(|c| {
        let mut sel = Selection::caret(0);
        sel.add_region(lapce_core::selection::SelRegion::caret(13));
        c.mode = CursorMode::Insert(sel);
    });
    let s = shown(&view, vcx);
    assert!(
        s.cursor.as_deref().unwrap().ends_with(" 2 selections"),
        "{:?}",
        s.cursor
    );

    // clicks open Lapce's palettes
    for (selector, kind) in [
        ("status-cursor", PaletteKind::Line),
        ("status-line-ending", PaletteKind::LineEnding),
        ("status-language", PaletteKind::Language),
    ] {
        click(vcx, selector);
        assert!(!matches!(
            tab.palette.status.get_untracked(),
            PaletteStatus::Inactive
        ));
        assert_eq!(
            tab.palette.input.with_untracked(|i| i.kind.clone()),
            kind,
            "{selector}"
        );
        vcx.simulate_keystrokes("escape");
        frame(vcx);
    }
}

#[gpui::test]
fn diagnostics_progress_modal_and_panel_toggles(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("[core]\nmodal = true\n");
    let file = dir.path().join("d.txt");
    std::fs::write(&file, "a\nb\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let loaded = wait_until(vcx, Duration::from_secs(20), |_| {
        active_editor(&tab).is_some_and(|e| e.doc().loaded())
    });
    assert!(loaded);

    // modal: the mode item shows Lapce's mode name
    assert_eq!(shown(&view, vcx).mode.as_deref(), Some("Normal"));
    vcx.simulate_keystrokes("i");
    assert_eq!(shown(&view, vcx).mode.as_deref(), Some("Insert"));
    vcx.simulate_keystrokes("escape v");
    assert_eq!(shown(&view, vcx).mode.as_deref(), Some("Visual"));
    vcx.simulate_keystrokes("escape");

    // diagnostics of every file are counted
    let e = active_editor(&tab).unwrap();
    let diag = |sev| lsp_types::Diagnostic {
        severity: Some(sev),
        message: "m".into(),
        ..Default::default()
    };
    e.doc().diagnostics.diagnostics.set(im::vector![
        diag(lsp_types::DiagnosticSeverity::ERROR),
        diag(lsp_types::DiagnosticSeverity::ERROR),
        diag(lsp_types::DiagnosticSeverity::WARNING),
        diag(lsp_types::DiagnosticSeverity::HINT),
    ]);
    let s = shown(&view, vcx);
    assert_eq!((s.errors, s.warnings), (2, 1));

    // LSP work progress
    tab.progresses.update(|p| {
        p.insert(
            lsp_types::ProgressToken::String("t".into()),
            lapce_app::window_tab::WorkProgress {
                token: lsp_types::ProgressToken::String("t".into()),
                title: "Indexing".into(),
                message: Some("3/10".into()),
                percentage: None,
            },
        );
    });
    assert_eq!(
        shown(&view, vcx).progresses,
        vec!["Indexing: 3/10".to_string()]
    );

    // diagnostics click → Problems panel
    click(vcx, "status-diagnostics");
    assert!(tab.panel.is_panel_visible(&PanelKind::Problem));

    // container toggles flip Lapce's panel visibility
    for (selector, pos) in [
        ("status-toggle-left", PanelContainerPosition::Left),
        ("status-toggle-bottom", PanelContainerPosition::Bottom),
        ("status-toggle-right", PanelContainerPosition::Right),
    ] {
        let before = tab.panel.is_container_shown(&pos, false);
        click(vcx, selector);
        assert_eq!(
            tab.panel.is_container_shown(&pos, false),
            !before,
            "{selector}"
        );
    }
}

#[gpui::test]
fn git_branch_from_the_proxy(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    git(dir.path(), &["init", "-q", "-b", "feature-x"]);
    let file = dir.path().join("g.txt");
    std::fs::write(&file, "one\n").unwrap();
    git(dir.path(), &["add", "g.txt"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    std::fs::write(&file, "one changed\n").unwrap();

    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let got = wait_until(vcx, Duration::from_secs(20), |_| {
        tab.source_control.branch.get_untracked() == "feature-x"
            && !tab
                .source_control
                .file_diffs
                .with_untracked(|d| d.is_empty())
    });
    assert!(got, "the proxy reported the branch and a changed file");
    assert_eq!(shown(&view, vcx).branch.as_deref(), Some("feature-x*"));

    click(vcx, "status-branch");
    assert!(!matches!(
        tab.palette.status.get_untracked(),
        PaletteStatus::Inactive
    ));
    assert_eq!(
        tab.palette.input.with_untracked(|i| i.kind.clone()),
        PaletteKind::SCMReferences
    );
}
