//! Phase 9.7: the updater UI. The hourly release check sets `AppData::latest_release`; a newer
//! version shows the "1" badge on the title bar's settings button and turns the menu's update
//! entry into "Restart to update (v)", disabled as "Update in progress (v)" while the download
//! runs. The restart itself (download, extract over the binary, relaunch) is Lapce's verbatim
//! `update.rs` and isn't run here.

mod common;

use std::{cell::RefCell, rc::Rc, sync::Arc};

use common::*;
use floem::{
    menu::MenuEntry,
    reactive::SignalUpdate,
};
use gpui::{Modifiers, VisualTestContext};
use lapce_app::{ui::app::AppState, update::ReleaseInfo};

fn frame(vcx: &mut VisualTestContext) {
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
}

/// The settings menu's entries as (title, enabled), via a recording menu handler.
fn settings_menu(
    vcx: &mut VisualTestContext,
    shown: &Rc<RefCell<Vec<(String, bool)>>>,
) -> Vec<(String, bool)> {
    shown.borrow_mut().clear();
    let p = vcx.debug_bounds("title-settings").expect("settings button").center();
    vcx.simulate_click(p, Modifiers::none());
    frame(vcx);
    shown.borrow().clone()
}

fn set_release(vcx: &mut VisualTestContext, version: Option<&str>) {
    let release = version.map(|v| ReleaseInfo {
        tag_name: format!("v{v}"),
        target_commitish: String::new(),
        assets: Vec::new(),
        version: v.to_string(),
    });
    vcx.update(|_, cx| AppState::app(cx).latest_release.set(Arc::new(release)));
    frame(vcx);
}

#[gpui::test]
fn update_badge_and_menu_entry(cx: &mut gpui::TestAppContext) {
    let _settings = settings_lock();
    let (_dir, ws) = workspace("");
    let (view, vcx) = open_window(cx, ws, Vec::new());
    let tab = tab(&view, vcx);
    frame(vcx);

    let shown: Rc<RefCell<Vec<(String, bool)>>> = Rc::default();
    {
        let shown = shown.clone();
        floem::action::set_context_menu_handler(move |menu, _, _| {
            *shown.borrow_mut() = menu
                .children
                .iter()
                .filter_map(|e| match e {
                    MenuEntry::Item(i) => Some((i.title.clone(), i.enabled)),
                    _ => None,
                })
                .collect();
        });
    }
    let entry = |items: &[(String, bool)]| {
        items
            .iter()
            .find(|(t, _)| t.to_lowercase().contains("update"))
            .cloned()
            .unwrap_or_else(|| panic!("no update entry in {items:?}"))
    };

    // no release known: no badge, "No update available" (disabled)
    assert!(vcx.debug_bounds("title-update-badge").is_none());
    assert_eq!(
        entry(&settings_menu(vcx, &shown)),
        ("No update available".into(), false)
    );

    // the running version: still nothing to update
    set_release(vcx, Some(lapce_core::meta::VERSION));
    assert!(vcx.debug_bounds("title-update-badge").is_none());
    assert_eq!(
        entry(&settings_menu(vcx, &shown)),
        ("No update available".into(), false)
    );

    // a newer version: the badge and "Restart to update (v)"
    set_release(vcx, Some("99.0.0"));
    assert!(vcx.debug_bounds("title-update-badge").is_some(), "badge");
    assert_eq!(
        entry(&settings_menu(vcx, &shown)),
        ("Restart to update (99.0.0)".into(), true)
    );

    // while the update runs: disabled
    tab.update_in_progress.set(true);
    frame(vcx);
    assert_eq!(
        entry(&settings_menu(vcx, &shown)),
        ("Update in progress (99.0.0)".into(), false)
    );
}
