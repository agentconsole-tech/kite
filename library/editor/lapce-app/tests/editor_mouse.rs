//! Phase 5.8 / exit criteria on the real window: Lapce's `EditorData::pointer_down` → `left_click`
//! by click count (word / line select), alt-click multi-cursor, and soft wrap (Lapce's default
//! `wrap-style = "editor-width"`). Clicks are real GPUI mouse events at the text's window position.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use gpui::{Modifiers, MouseButton, VisualTestContext, point, px};
use lapce_core::cursor::{CursorAffinity, CursorMode};
use lapce_app::{
    editor::EditorData, editor_tab::EditorTabChild, window_tab::WindowTabData,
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

fn open<'a>(
    cx: &'a mut gpui::TestAppContext,
    settings: &str,
    text: &str,
) -> (tempfile::TempDir, EditorData, &'a mut VisualTestContext) {
    let (dir, ws) = workspace(settings);
    let file = dir.path().join("m.txt");
    std::fs::write(&file, text).unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let loaded = wait_until(vcx, Duration::from_secs(20), |_| {
        active_editor(&tab).is_some_and(|e| e.doc().loaded())
    });
    assert!(loaded);
    vcx.update(|window, _| window.activate_window());
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    (dir, active_editor(&tab).unwrap(), vcx)
}

/// Window position a quarter into the glyph at `offset` (closer to its leading edge).
fn at(e: &EditorData, offset: usize) -> gpui::Point<gpui::Pixels> {
    let (top, bottom) = e.editor.points_of_offset(offset, CursorAffinity::Forward);
    let (next, _) = e
        .editor
        .points_of_offset(offset + 1, CursorAffinity::Backward);
    let origin = e.editor.window_origin.get_untracked();
    point(
        px((origin.x + top.x + (next.x - top.x) * 0.25) as f32),
        px((origin.y + (top.y + bottom.y) / 2.0) as f32),
    )
}

fn regions(e: &EditorData) -> Vec<(usize, usize)> {
    e.cursor().with_untracked(|c| match &c.mode {
        CursorMode::Insert(s) => {
            s.regions().iter().map(|r| (r.start, r.end)).collect()
        }
        _ => vec![(c.offset(), c.offset())],
    })
}

/// `n` clicks in a row with the click count the OS would report (GPUI's `simulate_mouse_down`
/// always sends 1).
fn click(
    vcx: &mut VisualTestContext,
    p: gpui::Point<gpui::Pixels>,
    n: usize,
    m: Modifiers,
) {
    for count in 1..=n {
        vcx.simulate_event(gpui::MouseDownEvent {
            position: p,
            button: MouseButton::Left,
            modifiers: m,
            click_count: count,
            first_mouse: false,
        });
        vcx.simulate_event(gpui::MouseUpEvent {
            position: p,
            button: MouseButton::Left,
            modifiers: m,
            click_count: count,
        });
    }
    vcx.run_until_parked();
}

#[gpui::test]
fn click_count_selects_word_and_line(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let text = "alpha beta gamma\nsecond line\n";
    let (_dir, e, vcx) = open(cx, "", text);

    click(vcx, at(&e, 7), 1, Modifiers::none());
    assert_eq!(regions(&e), vec![(7, 7)], "single click: caret");

    click(vcx, at(&e, 7), 2, Modifiers::none());
    let r = regions(&e);
    assert_eq!(r.len(), 1);
    assert_eq!(
        (r[0].0.min(r[0].1), r[0].0.max(r[0].1)),
        (6, 10),
        "double: `beta`"
    );

    click(vcx, at(&e, 7), 3, Modifiers::none());
    let r = regions(&e);
    let (s, t) = (r[0].0.min(r[0].1), r[0].0.max(r[0].1));
    assert_eq!(s, 0, "triple: line start");
    assert!(
        t == 16 || t == 17,
        "triple: line end (with or without newline), got {t}"
    );
}

#[gpui::test]
fn alt_click_adds_cursors(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, e, vcx) = open(cx, "", "one\ntwo\nthree\n");
    click(vcx, at(&e, 1), 1, Modifiers::none());
    click(vcx, at(&e, 5), 1, Modifiers::alt());
    click(vcx, at(&e, 9), 1, Modifiers::alt());
    assert_eq!(regions(&e), vec![(1, 1), (5, 5), (9, 9)], "three cursors");

    // typing goes to every cursor
    vcx.simulate_input("X");
    vcx.run_until_parked();
    assert_eq!(
        e.doc().buffer.with_untracked(|b| b.to_string()),
        "oXne\ntXwo\ntXhree\n"
    );
}

#[gpui::test]
fn long_lines_wrap_at_the_editor_width(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let long = "word ".repeat(80);
    let text = format!("{long}\nshort\n");

    // Lapce's default: wrap at the editor width
    let (_dir, e, _vcx) = open(cx, "", &text);
    let width = e.editor.viewport.get_untracked().width();
    assert!(width > 100.0, "editor laid out ({width})");
    let wrapped = e.editor.text_layout(0).line_count();
    assert!(
        wrapped > 1,
        "the long line wraps, got {wrapped} visual lines"
    );
    assert_eq!(e.editor.text_layout(1).line_count(), 1);
    assert!(
        e.editor.text_layout(0).text.size().width <= width + 1.0,
        "wrapped lines fit the editor"
    );
    // the second buffer line sits below all visual lines of the first
    let (top, _) = e
        .editor
        .points_of_offset(long.len() + 1, CursorAffinity::Forward);
    let line_height = e.common.config.get_untracked().editor.line_height() as f64;
    assert_eq!(top.y, wrapped as f64 * line_height);
}

#[gpui::test]
fn wrap_style_none_keeps_one_line(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let long = "word ".repeat(80);
    let (_dir, e, _vcx) = open(
        cx,
        "[editor]\nwrap-style = \"none\"\n",
        &format!("{long}\n"),
    );
    assert_eq!(e.editor.text_layout(0).line_count(), 1);
}
