//! Menus (Phase 3.6–3.7, decision D13, spike S5).
//!
//! - Every menu item dispatches a GPUI action. Commands in Lapce's registry use one generic
//!   [`RunLapceCommand`] (1:1 with `LapceCommand { kind, data }`); items whose Lapce action is a
//!   closure with runtime data (e.g. `EditorTabClose { tab_id }`) register the closure in
//!   [`MenuClosures`] and dispatch [`RunMenuClosure`].
//! - Context menus are OS-native on macOS/Windows (gpui-component `NativeMenu`), like Lapce's
//!   `muda` menus; other platforms get its popup fallback.
//! - The app menu mirrors `lapce-app/src/app.rs::window_menu`.

use std::collections::HashMap;

use gpui::{Action, App, Global, Menu, MenuItem, Pixels, Point, Window, actions};
use lapce_core::command::{EditCommand, FocusCommand};
use serde::Deserialize;

/// Run any command in Lapce's registry by id (`LapceWorkbenchCommand`/`EditCommand`/... names).
#[derive(Clone, Debug, PartialEq, Deserialize, schemars::JsonSchema, Action)]
#[action(namespace = lapce)]
pub struct RunLapceCommand {
    pub command: String,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
}

impl RunLapceCommand {
    pub fn new(command: impl ToString) -> Self {
        Self {
            command: command.to_string(),
            data: None,
        }
    }
}

/// Run a one-shot menu closure registered in [`MenuClosures`].
#[derive(Clone, Debug, PartialEq, Deserialize, schemars::JsonSchema, Action)]
#[action(namespace = lapce)]
pub struct RunMenuClosure {
    pub id: u64,
}

// macOS application-menu items Lapce adds under `cfg!(target_os = "macos")`
actions!(lapce, [HideApp, HideOtherApps, ShowAllApps]);

type MenuClosure = Box<dyn FnOnce(&mut Window, &mut App)>;

/// Closures behind context-menu items, valid until the menu is dismissed.
#[derive(Default)]
pub struct MenuClosures {
    next: u64,
    map: HashMap<u64, MenuClosure>,
}

impl Global for MenuClosures {}

impl MenuClosures {
    pub fn register(
        cx: &mut App,
        f: impl FnOnce(&mut Window, &mut App) + 'static,
    ) -> RunMenuClosure {
        let this = cx.default_global::<MenuClosures>();
        this.next += 1;
        this.map.insert(this.next, Box::new(f));
        RunMenuClosure { id: this.next }
    }

    /// Run and forget a closure (a later click on a stale menu does nothing).
    pub fn run(id: u64, window: &mut Window, cx: &mut App) {
        let f = cx.default_global::<MenuClosures>().map.remove(&id);
        if let Some(f) = f {
            f(window, cx);
        }
    }

    /// Drop closures of menus that were dismissed without a choice.
    pub fn clear(cx: &mut App) {
        cx.default_global::<MenuClosures>().map.clear();
    }
}

/// Show a native context menu at `position` (Lapce `show_context_menu`).
pub fn show_context_menu(
    menu: gpui_component::native_menu::NativeMenu,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    menu.show(position, window, cx);
}

/// `lapce-app/src/app.rs::window_menu`, item for item.
pub fn app_menus() -> Vec<Menu> {
    let cmd = |label: &'static str, id: String| {
        MenuItem::action(label, RunLapceCommand::new(id))
    };
    let wb = |label: &'static str, id: &'static str| {
        MenuItem::action(label, RunLapceCommand::new(id))
    };

    let mut lapce = vec![
        wb("About Kite Code", "show_about"),
        MenuItem::separator(),
        MenuItem::submenu(Menu::new("Settings...").items([
            wb("Open Settings", "open_settings"),
            wb("Open Keyboard Shortcuts", "open_keyboard_shortcuts"),
        ])),
        MenuItem::separator(),
        wb("Quit Kite Code", "quit"),
    ];
    if cfg!(target_os = "macos") {
        lapce.extend([
            MenuItem::separator(),
            MenuItem::action("Hide Kite Code", HideApp),
            MenuItem::action("Hide Others", HideOtherApps),
            MenuItem::action("Show All", ShowAllApps),
        ]);
    }
    vec![
        Menu::new("Kite Code").items(lapce),
        Menu::new("File").items([
            wb("New File", "new_file"),
            MenuItem::separator(),
            wb("Open", "open_file"),
            wb("Open Folder", "open_folder"),
            MenuItem::separator(),
            cmd("Save", FocusCommand::Save.to_string()),
            wb("Save All", "save_all"),
            MenuItem::separator(),
            wb("Close Folder", "close_folder"),
            wb("Close Window", "close_window"),
        ]),
        Menu::new("Edit").items([
            cmd("Cut", EditCommand::ClipboardCut.to_string()),
            cmd("Copy", EditCommand::ClipboardCopy.to_string()),
            cmd("Paste", EditCommand::ClipboardPaste.to_string()),
            MenuItem::separator(),
            cmd("Undo", EditCommand::Undo.to_string()),
            cmd("Redo", EditCommand::Redo.to_string()),
            MenuItem::separator(),
            cmd("Find", FocusCommand::Search.to_string()),
        ]),
    ]
}

/// Floem `Menu` (built by Lapce's data layer: editor context menu, file explorer, plugins) →
/// native menu. Each item's action becomes a [`MenuClosures`] entry.
fn to_native(
    menu: floem::menu::Menu,
    cx: &mut App,
) -> gpui_component::native_menu::NativeMenu {
    use floem::menu::MenuEntry;
    let mut out = gpui_component::native_menu::NativeMenu::new();
    for entry in menu.children {
        match entry {
            MenuEntry::Separator => out = out.separator(),
            MenuEntry::SubMenu(sub) => {
                let title = sub.item.title.clone();
                out = out.submenu(title, to_native(sub, cx));
            }
            MenuEntry::Item(item) => {
                let action = item.action;
                let run = MenuClosures::register(cx, move |_, cx| {
                    if let Some(action) = action {
                        crate::clipboard::with_clipboard(cx, |_| action());
                    }
                });
                out =
                    out.menu_with_disabled(item.title, !item.enabled, Box::new(run));
            }
        }
    }
    out
}

/// App-level action handlers (registered once at startup).
pub fn init(cx: &mut App) {
    // Lapce data code calls `floem::action::show_context_menu(menu, pos)`
    floem::action::set_context_menu_handler(|menu, pos, cx| {
        MenuClosures::clear(cx);
        let Some(window) = cx.active_window() else {
            return;
        };
        let native = to_native(menu, cx);
        let _ = window.update(cx, |_, window, cx| {
            let position = match pos {
                Some(p) => gpui::point(gpui::px(p.x as f32), gpui::px(p.y as f32)),
                None => window.mouse_position(),
            };
            native.show(position, window, cx);
        });
    });
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOtherApps, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAllApps, cx| cx.unhide_other_apps());
    cx.set_menus(app_menus());
}

/// All `RunLapceCommand` ids reachable from a menu tree (validation).
pub fn menu_command_ids(menus: &[Menu]) -> Vec<String> {
    fn walk(items: &[MenuItem], out: &mut Vec<String>) {
        for i in items {
            match i {
                MenuItem::Action { action, .. } => {
                    if let Some(a) =
                        action.as_any().downcast_ref::<RunLapceCommand>()
                    {
                        out.push(a.command.clone());
                    }
                }
                MenuItem::Submenu(m) => walk(&m.items, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for m in menus {
        walk(&m.items, &mut out);
    }
    out
}
