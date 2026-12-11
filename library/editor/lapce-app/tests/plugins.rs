//! Phase 8.6: the plugins panel and the plugin page over Lapce's `PluginData`. The registry
//! (plugins.lapce.dev) isn't used: after the startup query settles, the available list is
//! replaced with two volts and one of them is registered as installed (`volt_installed`, which
//! takes the available info as the latest version, so nothing is downloaded).

mod common;

use std::time::Duration;

use common::*;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use gpui::{Modifiers, VisualTestContext};
use lapce_app::{
    editor_tab::EditorTabChild,
    panel::kind::PanelKind,
    plugin::AvailableVoltData,
    window_tab::{Focus, WindowTabData},
};
use lapce_rpc::plugin::{VoltInfo, VoltMetadata};

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

fn bounds(
    vcx: &mut VisualTestContext,
    s: &str,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    let s: &'static str = Box::leak(s.to_string().into_boxed_str());
    vcx.debug_bounds(s)
}

fn info(name: &str, version: &str) -> VoltInfo {
    VoltInfo {
        name: name.to_string(),
        version: version.to_string(),
        display_name: format!("{name} display"),
        author: "tester".to_string(),
        description: format!("the {name} plugin"),
        repository: Some(format!("https://example.invalid/{name}")),
        wasm: false,
        updated_at_ts: 0,
    }
}

fn meta(name: &str, version: &str) -> VoltMetadata {
    VoltMetadata {
        name: name.to_string(),
        version: version.to_string(),
        display_name: format!("{name} display"),
        author: "tester".to_string(),
        description: format!("the {name} plugin"),
        icon: None,
        repository: None,
        wasm: None,
        color_themes: None,
        icon_themes: None,
        dir: None,
        activation: None,
        config: None,
    }
}

/// The volt shown in the active editor tab, if it's a plugin page.
fn active_volt(tab: &WindowTabData) -> Option<String> {
    let id = tab.main_split.active_editor_tab.get_untracked()?;
    tab.main_split.editor_tabs.with_untracked(|tabs| {
        tabs.get(&id)?
            .with_untracked(|t| match &t.children.get(t.active)?.2 {
                EditorTabChild::Volt(_, v) => Some(v.name.clone()),
                _ => None,
            })
    })
}

fn setup<'a>(
    cx: &'a mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    std::rc::Rc<WindowTabData>,
    &'a mut VisualTestContext,
) {
    let (dir, ws) = workspace("");
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);
    vcx.update(|window, _| window.activate_window());
    let plugin = tab.plugin.clone();
    // the startup registry query (offline: fails; online: fills the list) has to settle first
    assert!(wait_until(vcx, Duration::from_secs(30), |_| !plugin
        .available
        .loading
        .get_untracked()));
    let scope = tab.scope;
    let make = |i: VoltInfo| AvailableVoltData {
        info: scope.create_rw_signal(i),
        icon: scope.create_rw_signal(None),
        installing: scope.create_rw_signal(false),
    };
    let (alpha, beta) = (make(info("alpha", "1.0.0")), make(info("beta", "1.0.0")));
    plugin.available.volts.update(|v| {
        v.clear();
        v.insert(alpha.info.get_untracked().id(), alpha.clone());
        v.insert(beta.info.get_untracked().id(), beta.clone());
    });
    plugin.available.total.set(2);
    plugin.all.update(|all| {
        all.insert(alpha.info.get_untracked().id(), alpha);
        all.insert(beta.info.get_untracked().id(), beta);
    });
    plugin.installed.update(|i| i.clear());
    plugin.volt_installed(&meta("beta", "1.0.0"), &None);

    tab.panel.show_panel(&PanelKind::Plugin);
    tab.common.focus.set(Focus::Panel(PanelKind::Plugin));
    frame(vcx);
    frame(vcx);
    (dir, tab, vcx)
}

#[gpui::test]
fn plugin_lists_show_state_and_install(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);
    let plugin = tab.plugin.clone();

    assert!(bounds(vcx, "plugins").is_some(), "panel rendered");
    assert!(
        bounds(vcx, "plugin-installed-0").is_some(),
        "beta installed"
    );
    assert!(bounds(vcx, "plugin-installed-1").is_none(), "one installed");
    assert!(bounds(vcx, "plugin-installed-state-0-v1.0.0").is_some());
    assert!(bounds(vcx, "plugin-install-0-Install").is_some(), "alpha");
    assert!(bounds(vcx, "plugin-install-1-Installed").is_some(), "beta");

    // disabled (globally or for the workspace) wins over the version
    let beta = meta("beta", "1.0.0").id();
    plugin.workspace_disabled.update(|d| {
        d.insert(beta.clone());
    });
    frame(vcx);
    assert!(bounds(vcx, "plugin-installed-state-0-Disabled").is_some());
    plugin.workspace_disabled.update(|d| {
        d.remove(&beta);
    });
    // a newer registry version: "Upgrade"
    plugin
        .installed
        .with_untracked(|i| i.get(&beta).unwrap().latest.set(info("beta", "2.0.0")));
    frame(vcx);
    assert!(bounds(vcx, "plugin-installed-state-0-Upgrade").is_some());

    // Install on alpha: marks it installing (the download itself runs on a thread)
    let button = bounds(vcx, "plugin-install-0-Install").unwrap();
    vcx.simulate_click(button.center(), Modifiers::none());
    frame(vcx);
    assert!(bounds(vcx, "plugin-install-0-Installing").is_some());
    assert_eq!(active_volt(&tab), None, "the button doesn't open the page");

    // the search box takes the panel focus and typing edits the query
    tab.common.focus.set(Focus::Workbench);
    frame(vcx);
    let search = bounds(vcx, "plugin-search-box").unwrap();
    vcx.simulate_click(search.center(), Modifiers::none());
    frame(vcx);
    assert_eq!(
        tab.common.focus.get_untracked(),
        Focus::Panel(PanelKind::Plugin)
    );
    vcx.simulate_input("rust");
    frame(vcx);
    let query = plugin
        .available
        .query_editor
        .doc()
        .buffer
        .with_untracked(|b| b.to_string());
    assert_eq!(query, "rust");
}

#[gpui::test]
fn plugin_rows_open_the_plugin_page(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, tab, vcx) = setup(cx);

    // an available (not installed) volt: the page offers Install
    let row = bounds(vcx, "plugin-available-0").unwrap();
    vcx.simulate_click(row.center(), Modifiers::none());
    assert!(wait_until(vcx, Duration::from_secs(5), |_| active_volt(
        &tab
    )
    .as_deref()
        == Some("alpha")));
    frame(vcx);
    assert!(bounds(vcx, "volt-view").is_some(), "page rendered");
    assert!(bounds(vcx, "volt-view-name").is_some());
    assert!(bounds(vcx, "volt-view-readme").is_some());
    let install = bounds(vcx, "volt-view-control-Install").unwrap();
    vcx.simulate_click(install.center(), Modifiers::none());
    frame(vcx);
    assert!(
        bounds(vcx, "volt-view-control-Installing").is_some(),
        "page and list share the installing state"
    );
    assert!(bounds(vcx, "plugin-install-0-Installing").is_some());

    // the installed volt: "Installed ▼"
    let row = bounds(vcx, "plugin-installed-0").unwrap();
    vcx.simulate_click(row.center(), Modifiers::none());
    assert!(wait_until(vcx, Duration::from_secs(5), |_| active_volt(
        &tab
    )
    .as_deref()
        == Some("beta")));
    frame(vcx);
    assert!(bounds(vcx, "volt-view-control-Installed ▼").is_some());
}
