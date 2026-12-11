//! Phase 9.5: multiple windows. `new_window` / `close_window` go through `AppCommand`s to GPUI
//! windows; window focus sets `active_window`; a dropped folder opens a new window and a dropped
//! file opens in the active tab; `lapce <file>` from another process (the local socket) opens it
//! in the running app.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use gpui::{ExternalPaths, FileDropEvent, VisualTestContext};
use lapce_app::{
    ui::{app::AppState, menu::RunLapceCommand},
    window_tab::WindowTabData,
};

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn app_windows(vcx: &mut VisualTestContext) -> usize {
    vcx.update(|_, cx| AppState::app(cx).windows.with_untracked(|w| w.len()))
}

fn gpui_windows(vcx: &mut VisualTestContext) -> usize {
    vcx.update(|_, cx| cx.windows().len())
}

/// Workspace folders of the app's windows (active tab of each).
fn workspace_paths(vcx: &mut VisualTestContext) -> Vec<std::path::PathBuf> {
    vcx.update(|_, cx| {
        AppState::app(cx)
            .windows
            .get_untracked()
            .values()
            .filter_map(|w| w.active_window_tab())
            .filter_map(|t| t.workspace.path.clone())
            .collect()
    })
}

fn has_doc(tab: &WindowTabData, name: &str) -> bool {
    tab.main_split
        .docs
        .with_untracked(|d| d.keys().any(|p| p.ends_with(name)))
}

#[gpui::test]
fn new_close_and_focus_windows(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, ws) = workspace("");
    let (_view, vcx) = open_window(cx, ws, Vec::new());
    frame(vcx);
    assert_eq!(app_windows(vcx), 1);
    assert_eq!(gpui_windows(vcx), 1);
    let first = vcx.update(|window, _| {
        floem::window::WindowId::from(window.window_handle().window_id())
    });

    // New Window (workbench command → WindowCommand → AppCommand::NewWindow)
    vcx.dispatch_action(RunLapceCommand::new("new_window"));
    frame(vcx);
    assert_eq!(gpui_windows(vcx), 2, "a GPUI window opened");
    assert_eq!(app_windows(vcx), 2, "and its WindowData registered");
    let second = vcx.update(|_, cx| {
        cx.windows()
            .into_iter()
            .map(|h| floem::window::WindowId::from(h.window_id()))
            .find(|id| *id != first)
            .unwrap()
    });

    // focus follows window activation
    vcx.update(|window, _| window.activate_window());
    frame(vcx);
    let active = vcx.update(|_, cx| AppState::app(cx).active_window.get_untracked());
    assert_eq!(active, first);

    // Close Window in the second window: its GPUI window and WindowData go
    let handle = vcx.update(|_, cx| {
        cx.windows()
            .into_iter()
            .find(|h| floem::window::WindowId::from(h.window_id()) == second)
            .unwrap()
    });
    vcx.update(|_, cx| {
        handle
            .update(cx, |_, window, cx| {
                window.dispatch_action(
                    Box::new(RunLapceCommand::new("close_window")),
                    cx,
                )
            })
            .unwrap()
    });
    frame(vcx);
    assert_eq!(gpui_windows(vcx), 1, "the second window closed");
    assert_eq!(app_windows(vcx), 1, "its WindowData removed");
    let left = vcx.update(|_, cx| {
        AppState::app(cx)
            .windows
            .with_untracked(|w| w.keys().copied().collect::<Vec<_>>())
    });
    assert_eq!(left, vec![first]);
}

#[gpui::test]
fn dropped_folder_opens_window_and_file_opens_editor(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("dropped.txt");
    std::fs::write(&file, "dropped\n").unwrap();
    let other = tempfile::tempdir().unwrap();
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);
    frame(vcx);

    let drop = |vcx: &mut VisualTestContext, path: std::path::PathBuf| {
        let position = gpui::point(gpui::px(400.), gpui::px(300.));
        vcx.simulate_event(FileDropEvent::Entered {
            position,
            paths: ExternalPaths(vec![path].into()),
        });
        vcx.simulate_event(FileDropEvent::Submit { position });
        frame(vcx);
    };

    // a file: opened in the active window tab
    drop(vcx, file.clone());
    assert!(
        wait_until(vcx, Duration::from_secs(5), |_| has_doc(&tab, "dropped.txt")),
        "dropped file opened"
    );
    assert_eq!(gpui_windows(vcx), 1);

    // a folder: a new window on it
    drop(vcx, other.path().to_path_buf());
    assert_eq!(gpui_windows(vcx), 2, "new window for the folder");
    assert!(
        workspace_paths(vcx).iter().any(|p| p == other.path()),
        "{:?}",
        workspace_paths(vcx)
    );
}

#[gpui::test]
fn open_from_another_process(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (dir, ws) = workspace("");
    let file = dir.path().join("from_cli.txt");
    std::fs::write(&file, "cli\n").unwrap();
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    frame(vcx);

    // the running app's listener (the socket is under the fake HOME)
    vcx.update(|_, cx| lapce_app::ui::app::listen_local_socket(cx));
    // `lapce from_cli.txt` from a second process: connect, send OpenPaths, wait for "received"
    let path = lapce_rpc::file::PathObject::from_path(file.clone(), false);
    let sender = std::thread::spawn(move || {
        let start = std::time::Instant::now();
        loop {
            match lapce_app::app::get_socket() {
                Ok(socket) => {
                    return lapce_app::app::try_open_in_existing_process(
                        socket,
                        &[path],
                    )
                    .map_err(|e| e.to_string());
                }
                Err(e) if start.elapsed() > Duration::from_secs(5) => {
                    return Err(e.to_string());
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    });
    let opened = wait_until(vcx, Duration::from_secs(10), |_| {
        has_doc(&tab, "from_cli.txt")
    });
    let sent = sender.join().unwrap();
    assert_eq!(sent, Ok(()), "the sender got \"received\"");
    assert!(opened, "the file opened in the running app");
}
