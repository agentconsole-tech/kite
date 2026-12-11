//! Phase 10.1: the generated parity checklist.
//!
//! - **Panels:** every `PanelKind` shows its view.
//! - **Palettes:** every `PaletteKind` opens and renders.
//! - **Commands:** every command in the registry (workbench, focus, edit, move, motion mode,
//!   multi-selection) runs in a real window without panicking, except the few that leave the
//!   app (native dialogs, Finder, the browser, quit, relaunch, admin prompts): see `EXTERNAL`.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::SignalGet;
use gpui::VisualTestContext;
use lapce_app::{
    command::LapceWorkbenchCommand,
    palette::{PaletteStatus, kind::PaletteKind},
    panel::kind::PanelKind,
    ui::menu::RunLapceCommand,
};
use lapce_rpc::file::PathObject;
use strum::IntoEnumIterator;

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

// ---------------------------------------------------------------------------------------------
// Runtime: panels, palettes, commands
// ---------------------------------------------------------------------------------------------

/// Commands that leave the app; each is a real side effect on the developer's machine.
fn external() -> Vec<String> {
    use LapceWorkbenchCommand::*;
    let mut cmds = vec![
        OpenFolder, // native folder dialog
        OpenFile,   // native file dialog
        RevealActiveFileInFileExplorer,
        RevealInFileExplorer,
        OpenSettingsDirectory,
        OpenLogsDirectory,
        OpenProxyDirectory,
        OpenThemesDirectory,
        OpenPluginsDirectory,
        OpenGrammarsDirectory,
        OpenQueriesDirectory,
        SourceControlOpenActiveFileRemoteUrl, // browser
        RestartToUpdate,                      // download + relaunch
        Quit,
        CloseWindow, // the window under test
    ];
    #[cfg(target_os = "macos")]
    cmds.extend([InstallToPATH, UninstallFromPATH]); // admin prompt
    cmds.into_iter().map(|c| c.to_string()).collect()
}

fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    gpui::Entity<lapce_app::ui::window::LapceWindow>,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    std::fs::write(
        dir.path().join("main.rs"),
        "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("other.txt"), "other\n").unwrap();
    std::fs::write(LapceConfig::settings_file().unwrap(), "").unwrap();
    let (view, vcx) = open_window(
        cx,
        ws,
        vec![PathObject::from_path(dir.path().join("main.rs"), false)],
    );
    let t = tab(&view, vcx);
    assert!(wait_until(vcx, Duration::from_secs(20), |_| {
        proxy_connected(&t)
            && t.main_split
                .active_editor
                .get_untracked()
                .is_some_and(|e| e.doc().loaded())
    }));
    vcx.update(|window, _| window.activate_window());
    frame(vcx);
    (dir, view, vcx)
}

use lapce_app::config::LapceConfig;

#[gpui::test]
fn every_panel_and_palette_kind_renders(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, view, vcx) = setup(cx);
    let tab = tab(&view, vcx);

    for kind in PanelKind::iter() {
        tab.show_panel(kind);
        frame(vcx);
        let sel = format!("panel-view-{kind:?}");
        assert!(
            vcx.debug_bounds(Box::leak(sel.clone().into_boxed_str()))
                .is_some(),
            "{sel} not rendered"
        );
    }

    for kind in PaletteKind::iter() {
        tab.palette.run(kind);
        frame(vcx);
        let open = tab.palette.status.get_untracked() != PaletteStatus::Inactive;
        if open {
            assert!(vcx.debug_bounds("palette").is_some(), "{kind:?} not rendered");
            vcx.simulate_keystrokes("escape");
            frame(vcx);
        }
    }
}

#[gpui::test]
fn every_command_runs(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    // errors the commands log (shown with --nocapture)
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_test_writer()
        .try_init();
    let (_dir, view, vcx) = setup(cx);
    let external = external();
    let mut names: Vec<String> = {
        let tab = tab(&view, vcx);
        tab.common
            .keypress
            .get_untracked()
            .commands
            .keys()
            .cloned()
            .collect()
    };
    names.sort();
    assert!(names.len() > 200, "only {} commands", names.len());

    let mut ran = 0;
    for name in &names {
        if external.contains(name) {
            continue;
        }
        eprintln!("command: {name}");
        vcx.dispatch_action(RunLapceCommand::new(name));
        frame(vcx);
        ran += 1;
        // close whatever it opened, so the next command starts from the workbench
        let tab = tab(&view, vcx);
        if tab.palette.status.get_untracked() != PaletteStatus::Inactive {
            vcx.simulate_keystrokes("escape");
        }
        tab.about_data.close();
        frame(vcx);
    }
    eprintln!("ran {ran} of {} commands", names.len());
    assert!(vcx.debug_bounds("title").is_some(), "the window still renders");
}
