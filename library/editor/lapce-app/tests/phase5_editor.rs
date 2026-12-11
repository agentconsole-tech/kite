//! Phase 5.5: the GPUI editor element hosting a Floem `Editor` (TextDocument), driven through
//! GPUI's real dispatch: text input, Lapce keymaps, clipboard, undo, IME, mouse, scrolling.

use std::{rc::Rc, sync::Arc};

use floem::{
    reactive::{self, Scope, SignalGet, SignalUpdate},
    views::editor::{Editor, text_document::TextDocument},
};
use gpui::{
    Entity, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase,
    VisualTestContext, point, px,
};
use lapce_core::{buffer::rope_text::RopeText, mode::Mode};
use lapce_app::{
    config::LapceConfig,
    keypress::KeyPressData,
    ui::editor_view::{EditorView, editor_style, simple_styling},
    workspace::{LapceWorkspace, LapceWorkspaceType},
};

fn config(modal: bool) -> (tempfile::TempDir, Arc<LapceConfig>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".lapce")).unwrap();
    std::fs::write(
        dir.path().join(".lapce/settings.toml"),
        format!("[core]\nmodal = {modal}\n[editor]\nfont-family = \"DejaVu Sans Mono\"\nfont-size = 13\nline-height = 20\nwrap-style = \"none\"\n"),
    )
    .unwrap();
    let ws = LapceWorkspace {
        kind: LapceWorkspaceType::Local,
        path: Some(dir.path().to_path_buf()),
        last_open: 0,
    };
    let c = Arc::new(LapceConfig::load(&ws, &[], &[]));
    (dir, c)
}

struct Setup {
    view: Entity<EditorView>,
    ed: Editor,
    _dir: tempfile::TempDir,
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    modal: bool,
) -> (Setup, &'a mut VisualTestContext) {
    floem::text::shaper::install_headless();
    cx.update(reactive::init);
    let (dir, config) = config(modal);
    let scope = Scope::new();
    let doc = Rc::new(TextDocument::new(scope, text.to_string()));
    let ed = Editor::new(scope, doc, Rc::new(simple_styling(&config)), modal);
    ed.es.set(editor_style(
        &config,
        lapce_core::indent::IndentStyle::Spaces(4),
    ));
    let keypress =
        Rc::new(KeyPressData::new(floem::reactive::Scope::new(), &config));
    let ed2 = ed.clone();
    let (view, vcx) =
        cx.add_window_view(move |_, cx| EditorView::new(ed2, keypress, cx));
    vcx.update(|window, cx| {
        let f = view.read(cx).focus.clone();
        window.focus(&f, cx);
    });
    vcx.run_until_parked();
    (
        Setup {
            view,
            ed,
            _dir: dir,
        },
        vcx,
    )
}

fn text(ed: &Editor) -> String {
    ed.doc().text().to_string()
}

fn offset(ed: &Editor) -> usize {
    ed.cursor.get_untracked().offset()
}

const CMD: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

#[gpui::test]
fn typing_goes_through_the_input_handler(cx: &mut TestAppContext) {
    let (s, vcx) = open(cx, "", false);
    vcx.simulate_input("hello wörld");
    assert_eq!(text(&s.ed), "hello wörld");
    assert_eq!(offset(&s.ed), "hello wörld".len());
}

#[gpui::test]
fn editing_keys_use_lapce_keymaps(cx: &mut TestAppContext) {
    let (s, vcx) = open(cx, "", false);
    vcx.simulate_input("abc");
    vcx.simulate_keystrokes("left backspace");
    assert_eq!(text(&s.ed), "ac");
    assert_eq!(offset(&s.ed), 1);
    vcx.simulate_keystrokes("enter");
    vcx.simulate_input("x");
    assert_eq!(text(&s.ed), "a\nxc");
    // undo / redo (Lapce: meta+z / meta+shift+z on macOS)
    vcx.simulate_keystrokes(&format!("{CMD}-z"));
    assert_eq!(text(&s.ed), "a\nc");
    vcx.simulate_keystrokes(&format!("{CMD}-shift-z"));
    assert_eq!(text(&s.ed), "a\nxc");
    // select all + type replaces
    vcx.simulate_keystrokes(&format!("{CMD}-a"));
    vcx.simulate_input("Z");
    assert_eq!(text(&s.ed), "Z");
}

#[gpui::test]
fn clipboard_copy_paste_cut(cx: &mut TestAppContext) {
    let (s, vcx) = open(cx, "", false);
    vcx.simulate_input("abc");
    vcx.simulate_keystrokes(&format!("{CMD}-a {CMD}-c end"));
    vcx.simulate_keystrokes(&format!("{CMD}-v"));
    assert_eq!(text(&s.ed), "abcabc");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("abc")
    );
    vcx.simulate_keystrokes(&format!("{CMD}-a {CMD}-x"));
    assert_eq!(text(&s.ed), "");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("abcabc")
    );
}

#[gpui::test]
fn ime_preedit_is_phantom_then_commits(cx: &mut TestAppContext) {
    let (s, vcx) = open(cx, "ab", false);
    vcx.simulate_keystrokes("right");
    let view = s.view.clone();
    // composing "にほ" between a and b
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            use gpui::EntityInputHandler;
            v.replace_and_mark_text_in_range(None, "にほ", Some(2..2), window, cx);
            assert_eq!(v.marked_text_range(window, cx), Some(1..3));
            let mut adj = None;
            assert_eq!(
                v.text_for_range(0..4, &mut adj, window, cx).as_deref(),
                Some("aにほb")
            );
            assert_eq!(
                v.selected_text_range(false, window, cx).unwrap().range,
                3..3
            );
        })
    });
    assert_eq!(text(&s.ed), "ab", "preedit is not in the buffer");
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            use gpui::EntityInputHandler;
            v.replace_text_in_range(None, "日本", window, cx);
            assert_eq!(v.marked_text_range(window, cx), None);
        })
    });
    assert_eq!(text(&s.ed), "a日本b");
    assert_eq!(offset(&s.ed), "a日本".len());
}

#[gpui::test]
fn click_places_the_cursor(cx: &mut TestAppContext) {
    let (s, vcx) = open(cx, "first line\nsecond line\nthird line", false);
    // line height 20: y = 30 is the second line; x near 0 → start of the line
    vcx.simulate_click(point(px(1.), px(30.)), Modifiers::none());
    assert_eq!(s.ed.offset_to_line_col(offset(&s.ed)).0, 1);
    vcx.simulate_click(point(px(1.), px(50.)), Modifiers::none());
    assert_eq!(s.ed.offset_to_line_col(offset(&s.ed)), (2, 0));
    // shift-click extends the selection (Floem pointer_down)
    vcx.simulate_click(point(px(1.), px(10.)), Modifiers::shift());
    let sel = s.ed.cursor.get_untracked();
    assert!(sel.get_selection().is_some(), "{sel:?}");
}

#[gpui::test]
fn wheel_scrolls_and_cursor_motion_keeps_the_cursor_visible(
    cx: &mut TestAppContext,
) {
    let body: String = (0..500).map(|i| format!("line {i}\n")).collect();
    let (s, vcx) = open(cx, &body, false);
    let vp0 = s.ed.viewport.get_untracked();
    assert!(vp0.height() > 0.0, "viewport published: {vp0:?}");

    vcx.simulate_event(ScrollEvent {
        position: point(px(50.), px(50.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    vcx.run_until_parked();
    let vp1 = s.ed.viewport.get_untracked();
    assert_eq!(vp1.y0, 200.0, "scrolled by the wheel");
    // regression: wheel right after typing (GPUI hides hover after keyboard input)
    vcx.simulate_keystrokes("right");
    vcx.simulate_event(ScrollEvent {
        position: point(px(50.), px(50.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-40.))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    vcx.run_until_parked();
    assert!(
        s.ed.viewport.get_untracked().y0 > 0.0,
        "wheel after typing scrolls"
    );

    // move the cursor far down: ensure_visible scrolls to it
    s.ed.cursor
        .update(|c| c.set_insert(lapce_core::selection::Selection::caret(0)));
    vcx.run_until_parked();
    assert!(
        s.ed.viewport.get_untracked().y0 < 1.0,
        "back to the top for the cursor"
    );
    vcx.simulate_keystrokes(&format!("{CMD}-down"));
    vcx.run_until_parked();
    let vp = s.ed.viewport.get_untracked();
    let cursor_y = s.ed.offset_to_line_col(offset(&s.ed)).0 as f64 * 20.0;
    assert!(
        vp.y0 <= cursor_y && cursor_y + 20.0 <= vp.y1,
        "cursor {cursor_y} in {vp:?}"
    );
    // the wheel can't scroll past the content
    vcx.simulate_event(ScrollEvent {
        position: point(px(50.), px(50.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-100000.))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
        source: Default::default(),
    });
    vcx.run_until_parked();
    let vp = s.ed.viewport.get_untracked();
    // Floem extent: 501 rows × 20 + scroll-beyond-last-line margin (min(view, content) − 1 row)
    let max_y0 = 501.0 * 20.0 + (vp.height().min(501.0 * 20.0) - 20.0) - vp.height();
    assert_eq!(vp.y0, max_y0, "clamped at the bottom: {vp:?}");
}

#[gpui::test]
fn modal_editor_starts_in_normal_and_ignores_text(cx: &mut TestAppContext) {
    let (s, vcx) = open(cx, "abc", true);
    assert_eq!(s.ed.cursor.get_untracked().get_mode(), Mode::Normal);
    // Normal mode: `l` is a motion (keymap), not text (D12: no text input outside Insert)
    vcx.simulate_keystrokes("l");
    assert_eq!(text(&s.ed), "abc");
    assert_eq!(offset(&s.ed), 1);
    vcx.simulate_keystrokes("i");
    assert_eq!(s.ed.cursor.get_untracked().get_mode(), Mode::Insert);
    vcx.simulate_input("X");
    assert_eq!(text(&s.ed), "aXbc");
    vcx.simulate_keystrokes("escape");
    assert_eq!(s.ed.cursor.get_untracked().get_mode(), Mode::Normal);
}

#[gpui::test]
fn signal_changes_rerender_the_view(cx: &mut TestAppContext) {
    let (s, vcx) = open(cx, "abc", false);
    // a programmatic edit (like an LSP edit later) must reach the screen without any notify
    s.ed.cursor
        .update(|c| c.set_insert(lapce_core::selection::Selection::caret(3)));
    vcx.run_until_parked();
    s.ed.receive_char("d");
    vcx.run_until_parked();
    let lines = s.ed.screen_lines.get_untracked();
    assert!(!lines.lines.is_empty());
    assert_eq!(s.ed.rope_text().line_content(0), "abcd");
}
