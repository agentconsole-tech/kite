//! Phase 7.5 / 7.7: the About popup and window messages (`ui::about`, `ui::messages`), and the
//! native file dialogs (the shim's `open_file` / `save_as` → GPUI `prompt_for_paths` /
//! `prompt_for_new_path`) driven by Lapce's own commands. GPUI's test platform queues each OS
//! dialog so the test answers it like a user would.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, MouseButton, VisualTestContext};
use lapce_app::{
    ui::menu::RunLapceCommand,
    window_tab::{Focus, WindowTabData},
};
use lsp_types::{MessageType, ShowMessageParams};

const CMD: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn active_path(tab: &WindowTabData) -> Option<std::path::PathBuf> {
    tab.main_split
        .active_editor
        .get_untracked()
        .and_then(|e| e.doc().content.with_untracked(|c| c.path().cloned()))
}

#[gpui::test]
fn about_opens_and_closes(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, ws) = workspace("");
    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    frame(vcx);
    assert!(vcx.debug_bounds("about").is_none());

    vcx.dispatch_action(RunLapceCommand::new("show_about"));
    frame(vcx);
    assert!(vcx.debug_bounds("about").is_some(), "About shown");
    assert!(vcx.debug_bounds("about-github").is_some(), "links shown");
    assert_eq!(tab.common.focus.get_untracked(), Focus::AboutPopup);

    // Esc (AboutData's ModalClose)
    vcx.simulate_keystrokes("escape");
    frame(vcx);
    assert!(vcx.debug_bounds("about").is_none());
    assert_eq!(tab.common.focus.get_untracked(), Focus::Workbench);

    // a press on the backdrop closes; a press on the box does not
    vcx.dispatch_action(RunLapceCommand::new("show_about"));
    frame(vcx);
    let about = vcx.debug_bounds("about").unwrap();
    // the padding corner, not the center: that's the Website link, which would open a browser
    vcx.simulate_click(
        gpui::point(about.origin.x + gpui::px(5.), about.origin.y + gpui::px(5.)),
        Modifiers::none(),
    );
    frame(vcx);
    assert!(vcx.debug_bounds("about").is_some(), "the box keeps it open");
    let backdrop = vcx.debug_bounds("about-backdrop").unwrap();
    vcx.simulate_click(
        gpui::point(
            backdrop.origin.x + gpui::px(5.),
            backdrop.origin.y + gpui::px(5.),
        ),
        Modifiers::none(),
    );
    frame(vcx);
    assert!(
        vcx.debug_bounds("about").is_none(),
        "the backdrop closes it"
    );
}

#[gpui::test]
fn window_messages_show_copy_and_close(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, ws) = workspace("");
    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    frame(vcx);

    // what `ProxyNotification::ShowMessage` appends
    let msg = |typ, text: &str| ShowMessageParams {
        typ,
        message: text.to_string(),
    };
    tab.messages.update(|m| {
        m.push(("rust-analyzer".into(), msg(MessageType::ERROR, "it broke")));
        m.push(("rust-analyzer".into(), msg(MessageType::WARNING, "careful")));
    });
    frame(vcx);
    let first = vcx.debug_bounds("window-message-0").expect("first message");
    let second = vcx
        .debug_bounds("window-message-1")
        .expect("second message");
    assert!(second.origin.y > first.origin.y, "stacked");
    let window_w = vcx.update(|window, _| window.viewport_size().width);
    assert!(
        first.origin.x + first.size.width > window_w - gpui::px(30.),
        "on the right edge"
    );

    // right-click copies the message text
    vcx.simulate_mouse_down(first.center(), MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(first.center(), MouseButton::Right, Modifiers::none());
    frame(vcx);
    let copied = vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(copied.as_deref(), Some("it broke"));

    // double-click removes a card
    vcx.simulate_event(gpui::MouseDownEvent {
        position: first.center(),
        button: MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        position: first.center(),
        button: MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 1,
    });
    vcx.simulate_event(gpui::MouseDownEvent {
        position: first.center(),
        button: MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    vcx.simulate_event(gpui::MouseUpEvent {
        position: first.center(),
        button: MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    frame(vcx);
    assert_eq!(tab.messages.with_untracked(|m| m.len()), 1);
    assert_eq!(
        tab.messages.with_untracked(|m| m[0].1.message.clone()),
        "careful"
    );

    // the close button removes the last one; the layer goes away
    let close = vcx.debug_bounds("window-message-0").unwrap();
    let at = gpui::point(
        close.origin.x + close.size.width - gpui::px(18.),
        close.origin.y + gpui::px(18.),
    );
    vcx.simulate_click(at, Modifiers::none());
    frame(vcx);
    assert!(tab.messages.with_untracked(|m| m.is_empty()));
    assert!(vcx.debug_bounds("window-message-0").is_none());
}

#[gpui::test]
fn open_file_dialog_opens_the_chosen_file(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("picked.txt");
    std::fs::write(&file, "picked\n").unwrap();
    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    frame(vcx);

    vcx.dispatch_action(RunLapceCommand::new("open_file"));
    frame(vcx);
    assert!(
        vcx.did_prompt_for_paths(),
        "a native Open dialog was requested"
    );
    let chosen = file.clone();
    vcx.simulate_path_prompt_response(move |options| {
        assert!(options.files && !options.directories, "files, not folders");
        Some(vec![chosen])
    });
    let opened = wait_until(vcx, Duration::from_secs(10), |_| {
        active_path(&tab).as_deref() == Some(file.as_path())
    });
    assert!(opened, "the chosen file is open");
}

#[gpui::test]
fn open_folder_dialog_switches_the_workspace(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, ws) = workspace("");
    let (other, _) = workspace("");
    let (view, vcx) = open_window(cx, ws, vec![]);
    frame(vcx);

    vcx.dispatch_action(RunLapceCommand::new("open_folder"));
    frame(vcx);
    assert!(vcx.did_prompt_for_paths());
    let chosen = other.path().to_path_buf();
    vcx.simulate_path_prompt_response(move |options| {
        assert!(options.directories, "a folder dialog");
        Some(vec![chosen])
    });
    let switched = wait_until(vcx, Duration::from_secs(10), |vcx| {
        frame(vcx);
        tab(&view, vcx).workspace.path.as_deref() == Some(other.path())
    });
    assert!(switched, "the window now shows the chosen folder");
}

#[gpui::test]
fn saving_a_new_file_asks_where(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let (view, vcx) = open_window(cx, ws, vec![]);
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    frame(vcx);

    vcx.dispatch_action(RunLapceCommand::new("new_file"));
    frame(vcx);
    assert!(tab.main_split.active_editor.get_untracked().is_some());
    vcx.simulate_input("hello");
    frame(vcx);
    vcx.simulate_keystrokes(&format!("{CMD}-s"));
    frame(vcx);
    assert!(
        vcx.did_prompt_for_new_path(),
        "a native Save dialog was requested"
    );
    let target = dir.path().join("saved.txt");
    let chosen = target.clone();
    vcx.simulate_new_path_selection(move |_| Some(chosen));
    let written = wait_until(vcx, Duration::from_secs(10), |_| {
        std::fs::read_to_string(&target).is_ok_and(|s| s == "hello")
    });
    assert!(written, "saved where the user chose");
    assert!(wait_until(vcx, Duration::from_secs(5), |_| {
        active_path(&tab).as_deref() == Some(target.as_path())
    }));
}
