//! The GPUI window on Lapce's real data, end to end: a command-line file opens through
//! `GoToLocation` (proxy reads it, `Doc` loads), the tab header and editor show it, typed text
//! goes through GPUI's input handler into `EditorData::receive_char`, and the `save` key binding
//! writes the file through the proxy.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use lapce_app::{editor::EditorData, editor_tab::EditorTabChild};
use lapce_rpc::file::PathObject;

fn active_editor(tab: &lapce_app::window_tab::WindowTabData) -> Option<EditorData> {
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

#[gpui::test]
fn open_type_and_save_a_file_through_the_window(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("hello.txt");
    std::fs::write(&file, "hello\n").unwrap();
    let (view, vcx) =
        open_window(cx, ws, vec![PathObject::from_path(file.clone(), false)]);
    let tab = tab(&view, vcx);

    // the proxy reads the file and the Doc loads
    let loaded = wait_until(vcx, Duration::from_secs(20), |_| {
        active_editor(&tab).is_some_and(|e| e.doc().loaded())
    });
    assert!(loaded, "the file opened and loaded");
    let editor = active_editor(&tab).unwrap();
    assert_eq!(
        editor.doc().buffer.with_untracked(|b| b.to_string()),
        "hello\n"
    );

    // the window shows it: one tab, and the editor view hosting this EditorData has focus
    vcx.run_until_parked();
    let focused = vcx.update(|window, cx| {
        window
            .focused(cx)
            .is_some_and(|f| f != view.read(cx).focus_handle)
    });
    assert!(focused, "the editor view (not the root) has keyboard focus");

    // typing: GPUI input handler → EditorView → EditorData::receive_char → Doc
    vcx.simulate_input("X");
    vcx.run_until_parked();
    assert_eq!(
        editor.doc().buffer.with_untracked(|b| b.to_string()),
        "Xhello\n"
    );
    assert!(!editor.doc().is_pristine());

    // save: key binding → WindowData::key_down → EditorData → proxy writes the file
    vcx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-s"
    } else {
        "ctrl-s"
    });
    let saved = wait_until(vcx, Duration::from_secs(20), |_| {
        std::fs::read_to_string(&file).is_ok_and(|s| s == "Xhello\n")
    });
    assert!(saved, "saved: {:?}", std::fs::read_to_string(&file));
    let pristine =
        wait_until(vcx, Duration::from_secs(5), |_| editor.doc().is_pristine());
    assert!(pristine, "clean after save");
    let _ = editor.doc().content.get_untracked();
}
