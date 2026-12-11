//! Phase 7.4: the find / replace widget (`ui::find`) over a real editor in the GPUI window.
//! Everything goes through GPUI dispatch: Lapce's `search` keybinding opens it, typed text
//! reaches the find editor through the focused input, Lapce's keymaps (`enter`, `tab`, `esc`)
//! route to the find editors, and the buttons are real mouse clicks.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, MouseButton, VisualTestContext};
use lapce_app::{
    editor::EditorData, editor_tab::EditorTabChild, ui::text_input,
    window_tab::WindowTabData,
};
use lapce_rpc::file::PathObject;

const CMD: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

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

fn buffer(e: &EditorData) -> String {
    e.doc().buffer.with_untracked(|b| b.to_string())
}

fn offset(e: &EditorData) -> usize {
    e.cursor().with_untracked(|c| c.offset())
}

fn keys(vcx: &mut VisualTestContext, k: &str) {
    vcx.simulate_keystrokes(k);
    vcx.run_until_parked();
}

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is rendered"));
    let p = b.center();
    vcx.simulate_mouse_down(p, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(p, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    frame(vcx);
}

/// A window with `text` open in one editor, the editor focused.
fn open<'a>(
    cx: &'a mut gpui::TestAppContext,
    text: &str,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    EditorData,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    let file = dir.path().join("f.txt");
    std::fs::write(&file, text).unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    let loaded = wait_until(vcx, Duration::from_secs(20), |_| {
        active_editor(&tab)
            .is_some_and(|e| e.doc().loaded.get_untracked() && buffer(&e) == text)
    });
    assert!(loaded, "file loaded");
    vcx.update(|window, _| window.activate_window());
    frame(vcx);
    let editor = active_editor(&tab).unwrap();
    (dir, tab, editor, vcx)
}

#[gpui::test]
fn find_opens_types_navigates_and_closes(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, editor, vcx) = open(cx, "foo bar foo baz foo\n");
    let find = tab.main_split.common.find.clone();
    assert!(
        vcx.debug_bounds("find-pos").is_none(),
        "hidden until opened"
    );

    // Lapce's `search` binding: the word at the cursor becomes the pattern
    keys(vcx, &format!("{CMD}-f"));
    frame(vcx);
    assert!(find.visual.get_untracked(), "find view shown");
    assert!(editor.find_focus.get_untracked());
    assert_eq!(buffer(&tab.main_split.find_editor), "foo");
    assert!(vcx.debug_bounds("find-pos").is_some(), "find view rendered");
    assert!(
        vcx.update(|window, _| text_input::claims_focus(window)),
        "the find input holds focus"
    );
    assert_eq!(
        editor
            .doc()
            .find_result
            .occurrences
            .with_untracked(|o| o.len()),
        3
    );

    // typed text replaces the selected pattern in the find editor, not the document
    vcx.simulate_input("ba");
    vcx.run_until_parked();
    frame(vcx);
    assert_eq!(buffer(&tab.main_split.find_editor), "ba");
    assert_eq!(
        buffer(&editor),
        "foo bar foo baz foo\n",
        "document untouched"
    );
    let wait = wait_until(vcx, Duration::from_secs(5), |_| {
        editor
            .doc()
            .find_result
            .occurrences
            .with_untracked(|o| o.len())
            == 2
    });
    assert!(wait, "two matches for `ba`");

    // `enter` (search_forward when search_focus) moves to the next match
    keys(vcx, "enter");
    frame(vcx);
    assert_eq!(offset(&editor), 4, "cursor on `ba`r");
    keys(vcx, "enter");
    assert_eq!(offset(&editor), 12, "then `ba`z");

    // the Previous button (a real click) goes back; focus stays on the find input
    click(vcx, "find-previous");
    assert_eq!(offset(&editor), 4);
    assert!(find.visual.get_untracked());
    assert!(vcx.update(|window, _| text_input::claims_focus(window)));
    // and clicks on the box don't reach the editor under it
    assert_eq!(buffer(&editor), "foo bar foo baz foo\n");

    // toggles: whole word → `ba` matches nothing
    click(vcx, "find-whole-word");
    assert!(find.whole_words.get_untracked());
    let none = wait_until(vcx, Duration::from_secs(5), |_| {
        editor
            .doc()
            .find_result
            .occurrences
            .with_untracked(|o| o.is_empty())
    });
    assert!(none, "whole word: no match");
    click(vcx, "find-whole-word");
    assert!(!find.whole_words.get_untracked());

    // `esc` (clear_search) closes it and focus goes back to the editor
    keys(vcx, "escape");
    frame(vcx);
    assert!(!find.visual.get_untracked());
    assert!(!editor.find_focus.get_untracked());
    assert!(vcx.debug_bounds("find-pos").is_none(), "hidden again");
    assert!(!vcx.update(|window, _| text_input::claims_focus(window)));

    // typing now edits the document again
    vcx.simulate_input("X");
    vcx.run_until_parked();
    assert!(buffer(&editor).contains('X'), "editor has the keys back");
}

#[gpui::test]
fn replace_next_and_all(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, editor, vcx) = open(cx, "one two one two one\n");
    let find = tab.main_split.common.find.clone();

    keys(vcx, &format!("{CMD}-f"));
    frame(vcx);
    assert_eq!(buffer(&tab.main_split.find_editor), "one");
    assert!(vcx.debug_bounds("find-replace-all").is_none());

    // the toggle shows the replace row
    click(vcx, "find-toggle-replace");
    assert!(find.replace_active.get_untracked());
    assert!(vcx.debug_bounds("find-replace-all").is_some());

    // `tab` (focus_replace_editor) → typed text goes to the replace editor
    keys(vcx, "tab");
    frame(vcx);
    assert!(find.replace_focus.get_untracked());
    vcx.simulate_input("1");
    vcx.run_until_parked();
    assert_eq!(buffer(&tab.main_split.replace_editor), "1");
    assert_eq!(buffer(&tab.main_split.find_editor), "one");

    click(vcx, "find-replace-next");
    assert_eq!(buffer(&editor).matches("one").count(), 2, "one replaced");
    assert_eq!(buffer(&editor).matches('1').count(), 1);

    click(vcx, "find-replace-all");
    assert_eq!(buffer(&editor), "1 two 1 two 1\n");

    // the toggle hides the row again
    click(vcx, "find-toggle-replace");
    assert!(!find.replace_active.get_untracked());
    assert!(vcx.debug_bounds("find-replace-all").is_none());
    find.replace_focus.set(false);
}
