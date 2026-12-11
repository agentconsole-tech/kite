//! Shared setup for tests that run the real app data (`AppData`, `LapceDb`, `WindowData`).
//!
//! HOME is redirected to a temp dir before anything touches `Directory::*`, so the session
//! database, `settings.toml` writes (zoom, modal) and user keymaps never touch the developer's
//! Lapce.
#![allow(dead_code)]

use std::{rc::Rc, sync::OnceLock, time::Duration};

use floem::{
    kurbo::{Point, Size},
    reactive::SignalGet,
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use lapce_app::{
    config::LapceConfig,
    ui::{app::AppState, window::LapceWindow},
    window::{TabsInfo, WindowInfo},
    window_tab::WindowTabData,
    workspace::{LapceWorkspace, LapceWorkspaceType},
};
use lapce_rpc::file::PathObject;

pub fn fake_home() -> &'static std::path::Path {
    static HOME: OnceLock<tempfile::TempDir> = OnceLock::new();
    HOME.get_or_init(|| {
        // under /tmp, not $TMPDIR: macOS's long $TMPDIR makes the local socket
        // (`Directory::local_socket`) longer than the 104-byte limit
        let d = if cfg!(unix) {
            tempfile::tempdir_in("/tmp").unwrap()
        } else {
            tempfile::tempdir().unwrap()
        };
        // SAFETY: set once, before any test reads HOME (every test calls this first).
        unsafe { std::env::set_var("HOME", d.path()) };
        let settings = LapceConfig::settings_file().unwrap();
        assert!(
            settings.starts_with(d.path()),
            "settings would go to {settings:?}"
        );
        d
    })
    .path()
}

/// Tests that run settings-writing commands (zoom, modal) share the fake HOME's settings.toml,
/// which `LapceConfig::update_file` read-modify-writes: run them one at a time.
pub fn settings_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A temp workspace folder with `.lapce/settings.toml`.
pub fn workspace(settings: &str) -> (tempfile::TempDir, LapceWorkspace) {
    fake_home();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".lapce")).unwrap();
    std::fs::write(dir.path().join(".lapce/settings.toml"), settings).unwrap();
    let ws = LapceWorkspace {
        kind: LapceWorkspaceType::Local,
        path: Some(dir.path().to_path_buf()),
        last_open: 0,
    };
    (dir, ws)
}

/// The app as `launch` builds it (reactive bridge, `AppState`), then one `LapceWindow` on
/// `ws` with `files` opened like command-line paths.
pub fn open_window<'a>(
    cx: &'a mut TestAppContext,
    ws: LapceWorkspace,
    files: Vec<PathObject>,
) -> (Entity<LapceWindow>, &'a mut VisualTestContext) {
    fake_home();
    cx.executor().allow_parking();
    cx.update(|cx| {
        floem::reactive::init(cx);
        floem::text::shaper::install(cx.text_system().clone());
        AppState::init(Vec::new(), cx);
    });
    let info = WindowInfo {
        size: Size::new(800.0, 600.0),
        pos: Point::ZERO,
        maximised: false,
        tabs: TabsInfo {
            active_tab: 0,
            workspaces: vec![ws],
        },
    };
    let (view, vcx) = cx.add_window_view(move |window, cx| {
        LapceWindow::new(info, files, window, cx)
    });
    vcx.run_until_parked();
    (view, vcx)
}

pub fn tab(
    view: &Entity<LapceWindow>,
    vcx: &mut VisualTestContext,
) -> Rc<WindowTabData> {
    vcx.update(|_, cx| view.read(cx).active_tab().expect("a window tab"))
}

pub fn scale(vcx: &mut VisualTestContext) -> f64 {
    vcx.update(|_, cx| AppState::window_scale(cx))
}

/// Real threads (proxy, file loading) deliver into the test executor: poll until `done`.
pub fn wait_until(
    cx: &mut VisualTestContext,
    timeout: Duration,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        cx.run_until_parked();
        if done(cx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

pub fn proxy_connected(tab: &WindowTabData) -> bool {
    matches!(
        tab.common.proxy_status.get_untracked(),
        Some(lapce_rpc::proxy::ProxyStatus::Connected)
    )
}
