//! Phase 9.6: remote workspaces. "Connect to SSH Host" opens the SSH palette; the typed host
//! becomes the window tab's workspace, whose proxy runs `ssh` (Lapce's `start_remote`) and
//! reports its status to the title bar's remote button; "Disconnect From Remote" goes back to a
//! local workspace.
//!
//! `ssh` here is a stand-in script on PATH (this test binary only) that logs its arguments and
//! fails like an unreachable host, so no real ssh or network is involved.

mod common;

use std::{path::PathBuf, time::Duration};

use common::*;
use floem::reactive::{SignalGet, SignalWith};
use gpui::{Entity, VisualTestContext};
use lapce_app::{
    palette::kind::PaletteKind,
    ui::{menu::RunLapceCommand, window::LapceWindow},
    window_tab::WindowTabData,
    workspace::{LapceWorkspaceType, SshHost},
};
use lapce_rpc::proxy::ProxyStatus;

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn current_tab(
    view: &Entity<LapceWindow>,
    vcx: &mut VisualTestContext,
) -> std::rc::Rc<WindowTabData> {
    vcx.update(|_, cx| view.read(cx).active_tab().unwrap())
}

/// A fake `ssh` first on PATH; returns the file its invocations are logged to.
fn fake_ssh() -> (tempfile::TempDir, PathBuf) {
    let bin = tempfile::tempdir().unwrap();
    let log = bin.path().join("ssh.log");
    let script = bin.path().join("ssh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 255\n", log.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
    let path = std::env::var("PATH").unwrap_or_default();
    // SAFETY: this test binary has one test, and PATH is set before any ssh runs.
    unsafe {
        std::env::set_var("PATH", format!("{}:{path}", bin.path().display()))
    };
    (bin, log)
}

#[cfg(unix)]
#[gpui::test]
fn connect_ssh_host_and_disconnect(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_bin, log) = fake_ssh();
    let (_dir, ws) = workspace("");
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);
    assert!(wait_until(vcx, Duration::from_secs(20), |_| proxy_connected(
        &tab
    )));
    vcx.update(|window, _| window.activate_window());
    frame(vcx);
    assert!(vcx.debug_bounds("title-remote").is_some(), "remote button");

    // Connect to SSH Host: the SSH palette; the typed host is taken on Enter
    vcx.dispatch_action(RunLapceCommand::new("connect_ssh_host"));
    frame(vcx);
    assert_eq!(
        tab.palette.input.with_untracked(|i| i.kind),
        PaletteKind::SshHost
    );
    vcx.simulate_input("me@example.invalid:2222");
    vcx.simulate_keystrokes("enter");
    frame(vcx);

    // the window tab is now on the remote workspace
    let remote = current_tab(&view, vcx);
    assert!(!std::rc::Rc::ptr_eq(&remote, &tab), "a new window tab");
    assert_eq!(
        remote.workspace.kind,
        LapceWorkspaceType::RemoteSSH(SshHost {
            user: Some("me".into()),
            host: "example.invalid".into(),
            port: Some(2222),
        })
    );

    // its proxy ran ssh to the host (Lapce's `host_specification`), which failed: Disconnected
    assert!(
        wait_until(vcx, Duration::from_secs(10), |_| {
            matches!(
                remote.common.proxy_status.get_untracked(),
                Some(ProxyStatus::Disconnected)
            )
        }),
        "status {:?}",
        remote.common.proxy_status.get_untracked()
    );
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        calls.contains("-p 2222 me@example.invalid uname -sm"),
        "ssh calls: {calls}"
    );
    frame(vcx);
    assert!(vcx.debug_bounds("title-remote").is_some());

    // Disconnect From Remote: back to a local workspace without a folder
    vcx.dispatch_action(RunLapceCommand::new("disconnect_remote"));
    frame(vcx);
    let local = current_tab(&view, vcx);
    assert_eq!(local.workspace.kind, LapceWorkspaceType::Local);
    assert_eq!(local.workspace.path, None);
    assert!(wait_until(vcx, Duration::from_secs(20), |_| proxy_connected(
        &local
    )));
}
