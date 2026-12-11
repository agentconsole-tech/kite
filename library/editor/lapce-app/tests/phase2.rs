//! Phase 2 exit checks, now on Lapce's own data (`WindowTabData` with the REAL in-process
//! lapce-proxy), driven through the GPUI window on GPUI's test platform.

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::SignalGet;
use lapce_app::{config::color::LapceColor, ui::app::AppState};

#[gpui::test]
fn proxy_starts_and_status_reaches_the_window_tab(cx: &mut gpui::TestAppContext) {
    let (_dir, ws) = workspace("");
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);
    let connected =
        wait_until(vcx, Duration::from_secs(20), |_| proxy_connected(&tab));
    assert!(
        connected,
        "proxy reported Connected: {:?}",
        tab.common.proxy_status.get_untracked()
    );
}

#[gpui::test]
fn config_reload_updates_the_workspace_config(cx: &mut gpui::TestAppContext) {
    let (dir, ws) = workspace("[core]\ncolor-theme = \"Lapce Dark\"\n");
    let settings = dir.path().join(".lapce/settings.toml");
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);

    let read = || {
        let c = tab.common.config.get_untracked();
        (
            c.core.color_theme.clone(),
            c.color(LapceColor::EDITOR_BACKGROUND),
        )
    };
    let (theme1, bg1) = read();
    std::fs::write(&settings, "[core]\ncolor-theme = \"Lapce Light\"\n").unwrap();
    // what the file watcher triggers: Lapce `AppData::reload_config` → windows → tabs
    vcx.update(|_, cx| AppState::reload_config(cx));
    vcx.run_until_parked();
    let (theme2, bg2) = read();
    println!("{theme1} {bg1:?} -> {theme2} {bg2:?}");
    assert_eq!(
        (theme1.as_str(), theme2.as_str()),
        ("Lapce Dark", "Lapce Light")
    );
    assert_ne!(bg1, bg2, "resolved colors changed with the theme");
}
