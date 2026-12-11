//! The Lapce-level editor (gutter + Lapce's `EditorView` paint) on real data, through the window:
//! git diff bars come from the proxy (`doc.head_changes`), a click in the gutter's breakpoint
//! column toggles a breakpoint, and `path:line:col` opens with the cursor there.

mod common;

use std::{path::Path, process::Command, time::Duration};

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use lapce_app::{
    editor::{EditorData, view::changes_colors_screen},
    editor_tab::EditorTabChild,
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

fn wait_loaded(
    vcx: &mut gpui::VisualTestContext,
    tab: &WindowTabData,
) -> EditorData {
    let loaded = wait_until(vcx, Duration::from_secs(20), |_| {
        active_editor(tab).is_some_and(|e| e.doc().loaded())
    });
    assert!(loaded, "file opened and loaded");
    active_editor(tab).unwrap()
}

#[gpui::test]
fn git_changes_reach_the_gutter(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["add", "a.txt"]);
    git(dir.path(), &["commit", "-q", "-m", "init"]);
    // modify line 2, add a line
    std::fs::write(&file, "one\nTWO\nthree\nfour\n").unwrap();

    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let editor = wait_loaded(vcx, &tab);

    let got = wait_until(vcx, Duration::from_secs(20), |_| {
        !editor.doc().head_changes().with_untracked(|c| c.is_empty())
    });
    assert!(got, "proxy delivered the git diff (head_changes)");
    vcx.run_until_parked();
    let config = tab.common.config.get_untracked();
    let changes = editor.doc().head_changes().get_untracked();
    let bars = changes_colors_screen(&config, &editor.editor, changes);
    println!("gutter bars: {bars:?}");
    assert!(!bars.is_empty(), "the gutter has diff bars to paint");
}

#[gpui::test]
fn clicking_the_gutter_toggles_a_breakpoint(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("b.rs");
    std::fs::write(&file, "fn main() {\n    let x = 1;\n}\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let _editor = wait_loaded(vcx, &tab);
    vcx.run_until_parked();

    let config = tab.common.config.get_untracked();
    let icon_total = config.ui.icon_size() as f32 + 12.0;
    let line_height = config.editor.line_height() as f32;
    // the breakpoint column of line 2 (index 1), relative to the editor tab (panels may sit
    // left of it)
    let origin = tab
        .main_split
        .active_editor_tab
        .get_untracked()
        .and_then(|id| {
            tab.main_split
                .editor_tabs
                .with_untracked(|t| t.get(&id).copied())
        })
        .map(|t| t.with_untracked(|t| t.window_origin))
        .unwrap();
    // the gutter starts where the editor content starts vertically (below the tab header and
    // the breadcrumbs)
    let content_y = _editor.editor.window_origin.get_untracked().y as f32;
    let at = gpui::point(
        gpui::px(origin.x as f32 + icon_total / 2.0),
        gpui::px(content_y + line_height * 1.5),
    );
    let breakpoints = || {
        tab.terminal
            .debug
            .breakpoints
            .with_untracked(|b| {
                b.get(&file).map(|m| m.keys().copied().collect::<Vec<_>>())
            })
            .unwrap_or_default()
    };
    vcx.simulate_click(at, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(breakpoints(), vec![1], "click added a breakpoint on line 2");
    vcx.simulate_click(at, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(breakpoints().is_empty(), "second click removed it");
}

#[gpui::test]
fn path_line_col_opens_with_the_cursor_there(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("c.txt");
    std::fs::write(&file, "aaa\nbbb\nccccc\n").unwrap();
    // `c.txt:3:4` → line 3, column 4 (1-based)
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::new(file.clone(), false, 3, 4)]);
    let tab = tab(&view, vcx);
    let editor = wait_loaded(vcx, &tab);
    let at = wait_until(vcx, Duration::from_secs(5), |_| {
        let offset = editor.editor.cursor.with_untracked(|c| c.offset());
        editor.doc().buffer.with_untracked(|b| {
            lapce_core::buffer::rope_text::RopeText::offset_to_line_col(b, offset)
        }) == (2, 3)
    });
    let offset = editor.editor.cursor.with_untracked(|c| c.offset());
    assert!(at, "cursor at line 3 col 4, got offset {offset}");
}

/// LSP diagnostics → `Doc::init_diagnostics` (verbatim) → the line's layout carries a wave-line
/// extra style, which Floem's `paint_extra_style` (shim) strokes as a curve. Diagnostics are
/// injected because no language server runs in tests.
#[gpui::test]
fn diagnostics_become_squiggles_in_the_line_layout(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("d.txt");
    std::fs::write(&file, "good line\nbad line\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let editor = wait_loaded(vcx, &tab);
    let doc = editor.doc();

    let diag = lsp_types::Diagnostic {
        range: lsp_types::Range::new(
            lsp_types::Position::new(1, 0),
            lsp_types::Position::new(1, 3),
        ),
        severity: Some(lsp_types::DiagnosticSeverity::ERROR),
        message: "bad".into(),
        ..Default::default()
    };
    floem::reactive::SignalUpdate::set(
        &doc.diagnostics.diagnostics,
        im::vector![diag],
    );
    doc.init_diagnostics();
    vcx.run_until_parked();

    let has_wave = |line: usize| {
        editor
            .editor
            .text_layout(line)
            .extra_style
            .iter()
            .any(|s| s.wave_line.is_some())
    };
    assert!(has_wave(1), "error line has a squiggle");
    assert!(!has_wave(0), "clean line has none");
}

/// Phantom text (5.4) through Lapce's verbatim `Doc::phantom_text` into the shim's line layout.
/// Hints, diagnostics and completions are injected because no language server runs in tests.
fn line_text(editor: &EditorData, line: usize) -> String {
    editor
        .editor
        .text_layout(line)
        .text
        .lines()
        .iter()
        .map(|l| l.text())
        .collect::<String>()
        .trim_end()
        .to_string()
}

#[gpui::test]
fn inlay_hints_are_laid_out_inline(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("h.txt");
    std::fs::write(&file, "let x = 1;\nlet y = 2;\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let editor = wait_loaded(vcx, &tab);
    let doc = editor.doc();
    let plain_width = editor.editor.text_layout(0).text.size().width;
    assert_eq!(line_text(&editor, 0), "let x = 1;");

    // what `Doc::get_inlay_hints` builds from the proxy's response
    let hint = lsp_types::InlayHint {
        position: lsp_types::Position::new(0, 5),
        label: lsp_types::InlayHintLabel::String(": i32".into()),
        kind: Some(lsp_types::InlayHintKind::TYPE),
        text_edits: None,
        tooltip: None,
        padding_left: None,
        padding_right: None,
        data: None,
    };
    let len = doc
        .buffer
        .with_untracked(|b| lapce_core::buffer::rope_text::RopeText::len(b));
    let mut builder = lapce_xi_rope::spans::SpansBuilder::new(len);
    builder.add_span(lapce_xi_rope::Interval::new(5, 6), hint);
    floem::reactive::SignalUpdate::set(&doc.inlay_hints, Some(builder.build()));
    doc.clear_text_cache();
    vcx.run_until_parked();

    assert_eq!(
        line_text(&editor, 0),
        "let x: i32 = 1;",
        "hint inline after `x`"
    );
    assert_eq!(line_text(&editor, 1), "let y = 2;", "other lines untouched");
    assert!(editor.editor.text_layout(0).text.size().width > plain_width);
    // the buffer is unchanged: the hint is phantom text only
    assert_eq!(
        doc.buffer.with_untracked(|b| b.to_string()),
        "let x = 1;\nlet y = 2;\n"
    );
    // moving right from `x` skips over the hint (it is not text)
    assert_eq!(
        editor.editor.text_layout(0).phantom_text.col_at(6),
        11,
        "buffer col 6 is visual col 11 after the 5-char hint"
    );

    // `editor.enable-inlay-hints = false` removes it
    let config = tab.common.config.get_untracked();
    let mut off = (*config).clone();
    off.editor.enable_inlay_hints = false;
    floem::reactive::SignalUpdate::set(&tab.set_config, std::sync::Arc::new(off));
    doc.clear_text_cache();
    vcx.run_until_parked();
    assert_eq!(line_text(&editor, 0), "let x = 1;");
}

#[gpui::test]
fn error_lens_shows_the_message_and_background(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("e.txt");
    std::fs::write(&file, "good line\nbad line\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let editor = wait_loaded(vcx, &tab);
    let doc = editor.doc();

    let diag = lsp_types::Diagnostic {
        range: lsp_types::Range::new(
            // not column 0: upstream's background check (`start <= end_offset`, verbatim in
            // `doc.rs`) also tints the previous line for a diagnostic starting at column 0
            lsp_types::Position::new(1, 4),
            lsp_types::Position::new(1, 8),
        ),
        severity: Some(lsp_types::DiagnosticSeverity::ERROR),
        message: "boom".into(),
        ..Default::default()
    };
    floem::reactive::SignalUpdate::set(
        &doc.diagnostics.diagnostics,
        im::vector![diag],
    );
    doc.init_diagnostics();
    doc.clear_text_cache();
    vcx.run_until_parked();

    // Lapce's default `only-render-error-styling = true`: the background only, no message
    assert_eq!(line_text(&editor, 1), "bad line");
    assert_eq!(line_text(&editor, 0), "good line");

    let config = tab.common.config.get_untracked();
    let bg = config
        .color(lapce_app::config::color::LapceColor::ERROR_LENS_ERROR_BACKGROUND);
    let layout = editor.editor.text_layout(1);
    assert!(
        layout.extra_style.iter().any(|s| s.bg_color == Some(bg)),
        "error-lens background on the error line"
    );
    assert!(
        !editor
            .editor
            .text_layout(0)
            .extra_style
            .iter()
            .any(|s| s.bg_color == Some(bg))
    );

    // with the message enabled, it follows the line
    let mut on = (*config).clone();
    on.editor.only_render_error_styling = false;
    floem::reactive::SignalUpdate::set(&tab.set_config, std::sync::Arc::new(on));
    doc.clear_text_cache();
    vcx.run_until_parked();
    // after the line break (laid out as a space), then upstream's 4-space indent
    assert_eq!(line_text(&editor, 1), "bad line     boom");
    assert_eq!(line_text(&editor, 0), "good line");
}

#[gpui::test]
fn inline_completion_is_ghost_text(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("c.txt");
    std::fs::write(&file, "fn ma\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let editor = wait_loaded(vcx, &tab);
    let doc = editor.doc();

    doc.set_inline_completion("in() {}".into(), 0, 5);
    vcx.run_until_parked();
    assert_eq!(line_text(&editor, 0), "fn main() {}");
    assert_eq!(doc.buffer.with_untracked(|b| b.to_string()), "fn ma\n");

    doc.clear_inline_completion();
    vcx.run_until_parked();
    assert_eq!(line_text(&editor, 0), "fn ma");
}
