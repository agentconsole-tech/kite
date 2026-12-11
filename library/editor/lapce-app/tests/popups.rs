//! Phase 7.2–7.4: the completion, hover, code action and rename popups (`ui::popups`) over
//! Lapce's data, driven through their real entry points (`CompletionData::receive`,
//! `CodeActionData::show`, `RenameData::start`, hover content as `update_hover` sets it), since no
//! language server runs in tests. Selection and dismissal go through GPUI dispatch.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, VisualTestContext};
use lapce_app::{
    code_action::CodeActionStatus,
    completion::CompletionStatus,
    editor::EditorData,
    ui::text_input,
    window_tab::{Focus, WindowTabData},
};
use lapce_rpc::{file::PathObject, plugin::PluginId};
use lsp_types::{CompletionItem, CompletionItemKind, CompletionResponse};

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
    text: &str,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    EditorData,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    let file = dir.path().join("p.rs");
    std::fs::write(&file, text).unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);
    assert!(wait_until(vcx, Duration::from_secs(20), |_| {
        tab.main_split
            .active_editor
            .get_untracked()
            .is_some_and(|e| e.doc().loaded())
    }));
    vcx.update(|window, _| window.activate_window());
    frame(vcx);
    let editor = tab.main_split.active_editor.get_untracked().unwrap();
    (dir, tab, editor, vcx)
}

fn buffer(e: &EditorData) -> String {
    e.doc().buffer.with_untracked(|b| b.to_string())
}

/// Window-tab-relative y of the cursor line's bottom.
fn cursor_bottom(tab: &WindowTabData, e: &EditorData, offset: usize) -> f64 {
    let (_, below) = e
        .editor
        .points_of_offset(offset, lapce_core::cursor::CursorAffinity::Forward);
    e.window_origin().get_untracked().y - tab.common.window_origin.get_untracked().y
        + below.y
        - e.viewport().get_untracked().y0
}

#[gpui::test]
fn completion_lists_selects_and_inserts(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, e, vcx) = setup(cx, "let x = fo\n");
    e.cursor()
        .update(|c| c.set_insert(lapce_core::selection::Selection::caret(10)));
    frame(vcx);

    // what `EditorData::update_completion` + the proxy response do
    let completion = tab.common.completion;
    completion.update(|c| {
        c.status = CompletionStatus::Started;
        c.request_id = 7;
        c.offset = 8;
        c.input = "fo".to_string();
        c.path = e
            .doc()
            .content
            .with_untracked(|c| c.path().cloned())
            .unwrap();
        c.latest_editor_id = Some(e.id());
    });
    let item = |label: &str, kind| CompletionItem {
        label: label.to_string(),
        kind: Some(kind),
        ..Default::default()
    };
    completion.update(|c| {
        c.receive(
            7,
            "fo",
            &CompletionResponse::Array(vec![
                item("foo", CompletionItemKind::FUNCTION),
                item("food", CompletionItemKind::VARIABLE),
            ]),
            PluginId(0),
        )
    });
    frame(vcx);
    frame(vcx);

    let popup = vcx.debug_bounds("completion").expect("completion shown");
    let config = tab.common.config.get_untracked();
    assert!(
        (f32::from(popup.size.width) - config.editor.completion_width as f32).abs()
            < 1.0,
        "completion-width wide"
    );
    assert!(vcx.debug_bounds("completion-item-1").is_some(), "two rows");
    // Lapce's size feedback: the popup reports its size for positioning
    let reported = completion.with_untracked(|c| c.layout_rect);
    assert!((reported.width() - config.editor.completion_width as f64).abs() < 1.0);
    // below the cursor line (completion_origin)
    let y = f32::from(popup.origin.y)
        - f32::from(vcx.debug_bounds("title").unwrap().origin.y);
    assert!(
        (y as f64 - cursor_bottom(&tab, &e, 8)).abs() < 2.0,
        "popup top {y} vs cursor bottom {}",
        cursor_bottom(&tab, &e, 8)
    );

    // a click selects that item: "fo" becomes "food"
    let row = vcx.debug_bounds("completion-item-1").unwrap();
    vcx.simulate_click(row.center(), Modifiers::none());
    frame(vcx);
    assert_eq!(buffer(&e), "let x = food\n");
    assert!(completion.with_untracked(|c| c.status == CompletionStatus::Inactive));
    assert!(
        vcx.debug_bounds("completion").is_none(),
        "closed after selecting"
    );
}

#[gpui::test]
fn hover_shows_markdown_below_the_word(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, e, vcx) = setup(cx, "fn main() {}\n");
    let config = tab.common.config.get_untracked();
    let hover = tab.common.hover.clone();
    // what `EditorData::update_hover` sets from the proxy's response
    let content = lapce_app::markdown::parse_markdown(
        "**fn main()**\n\n---\n\nThe entry point.",
        1.5,
        &config,
    );
    assert!(!content.is_empty(), "parsed markdown");
    hover.content.set(content);
    hover.offset.set(3);
    hover.editor_id.set(e.id());
    hover.active.set(true);
    frame(vcx);
    frame(vcx);
    let popup = vcx.debug_bounds("hover").expect("hover shown");
    assert!(f32::from(popup.size.height) > 20.0, "has content");
    assert!(
        hover.layout_rect.get_untracked().height() > 20.0,
        "size reported"
    );

    // moving the pointer away from the word (Lapce's pointer_move) hides it
    hover.active.set(false);
    frame(vcx);
    assert!(vcx.debug_bounds("hover").is_none());
}

#[gpui::test]
fn code_actions_show_and_run(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, _e, vcx) = setup(cx, "fn main() {}\n");
    let action = |title: &str| {
        lsp_types::CodeActionOrCommand::Command(lsp_types::Command {
            title: title.to_string(),
            command: "noop".to_string(),
            arguments: None,
        })
    };
    tab.code_action.update(|c| {
        c.show(
            PluginId(0),
            im::vector![action("Fix it"), action("Ignore it")],
            3,
            false,
        )
    });
    frame(vcx);
    frame(vcx);
    assert_eq!(tab.common.focus.get_untracked(), Focus::CodeAction);
    let popup = vcx.debug_bounds("code-action").expect("code actions shown");
    assert!((f32::from(popup.size.width) - 400.0).abs() < 1.0);
    assert!(vcx.debug_bounds("code-action-item-1").is_some());

    // keyboard: down moves the active row (CodeActionData's keymaps via Focus routing)
    vcx.simulate_keystrokes("down");
    frame(vcx);
    let active = tab.code_action.with_untracked(|c| c.active.get_untracked());
    assert_eq!(active, 1);

    // Esc closes and gives focus back
    vcx.simulate_keystrokes("escape");
    frame(vcx);
    let status = tab.code_action.with_untracked(|c| c.status.get_untracked());
    assert!(status == CodeActionStatus::Inactive);
    assert!(vcx.debug_bounds("code-action").is_none());
    assert_eq!(tab.common.focus.get_untracked(), Focus::Workbench);
}

#[gpui::test]
fn rename_box_takes_input_and_closes(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, e, vcx) = setup(cx, "fn main() {}\n");
    let path = e
        .doc()
        .content
        .with_untracked(|c| c.path().cloned())
        .unwrap();
    tab.rename
        .start(path, "main".to_string(), 3, lsp_types::Position::new(0, 3));
    frame(vcx);
    frame(vcx);
    assert!(vcx.debug_bounds("rename").is_some(), "rename box shown");
    assert!(
        vcx.update(|window, _| text_input::claims_focus(window)),
        "its input has focus"
    );
    // the placeholder is selected: typing replaces it
    vcx.simulate_input("start");
    frame(vcx);
    assert_eq!(
        tab.rename
            .editor
            .doc()
            .buffer
            .with_untracked(|b| b.to_string()),
        "start"
    );
    vcx.simulate_keystrokes("escape");
    frame(vcx);
    assert!(!tab.rename.active.get_untracked());
    assert!(vcx.debug_bounds("rename").is_none());
}
