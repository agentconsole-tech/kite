//! Floem `action`: functions data code calls without an app handle. Each defers to the bridge
//! flush, where the `App` is available (decision D22).

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gpui::{App, PathPromptOptions};
use peniko::kurbo::Point;

pub use crate::bridge::{TimerToken, exec_after};
use crate::{
    bridge::defer,
    file::{FileDialogOptions, FileInfo},
    menu::Menu,
    view_id::ViewId,
};

type ContextMenuHandler = Rc<dyn Fn(Menu, Option<Point>, &mut App)>;
type OverlayRemover = Rc<dyn Fn(ViewId, &mut App)>;

thread_local! {
    static CONTEXT_MENU: RefCell<Option<ContextMenuHandler>> = const { RefCell::new(None) };
    static REMOVE_OVERLAY: RefCell<Option<OverlayRemover>> = const { RefCell::new(None) };
}

/// lapce-app installs how a Floem `Menu` is shown (native menus, Phase 3.6).
pub fn set_context_menu_handler(
    f: impl Fn(Menu, Option<Point>, &mut App) + 'static,
) {
    CONTEXT_MENU.with(|h| *h.borrow_mut() = Some(Rc::new(f)));
}

/// lapce-app installs how an overlay (e.g. the code-lens popup) is removed.
pub fn set_overlay_remover(f: impl Fn(ViewId, &mut App) + 'static) {
    REMOVE_OVERLAY.with(|h| *h.borrow_mut() = Some(Rc::new(f)));
}

/// Floem `show_context_menu(menu, pos)`: `None` = at the pointer.
pub fn show_context_menu(menu: Menu, pos: Option<Point>) {
    defer(move |cx| match CONTEXT_MENU.with(|h| h.borrow().clone()) {
        Some(handler) => handler(menu, pos, cx),
        None => tracing::error!("show_context_menu: no handler installed"),
    });
}

pub fn remove_overlay(id: ViewId) {
    defer(move |cx| {
        if let Some(f) = REMOVE_OVERLAY.with(|h| h.borrow().clone()) {
            f(id, cx);
        }
    });
}

/// Floem `focus_window`: bring the app's window to the front.
pub fn focus_window() {
    defer(|cx| cx.activate(true));
}

/// Floem `open_file`: native open dialog; `action` runs on the main thread with the choice.
pub fn open_file(
    options: FileDialogOptions,
    action: impl Fn(Option<FileInfo>) + 'static,
) {
    defer(move |cx| {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !options.select_directories,
            directories: options.select_directories,
            multiple: options.multi_selection,
            prompt: options.title.clone().map(Into::into),
        });
        cx.spawn(async move |cx| {
            let paths = rx.await.ok().and_then(|r| r.ok()).flatten();
            let info = paths.map(|path| FileInfo { path, format: None });
            cx.update(|_| action(info));
        })
        .detach();
    });
}

/// Floem `save_as`: native save dialog.
pub fn save_as(
    options: FileDialogOptions,
    action: impl Fn(Option<FileInfo>) + 'static,
) {
    defer(move |cx| {
        let dir: PathBuf = options
            .starting_directory
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, options.default_name.as_deref());
        cx.spawn(async move |cx| {
            let path = rx.await.ok().and_then(|r| r.ok()).flatten();
            let info = path.map(|p| FileInfo {
                path: vec![p],
                format: None,
            });
            cx.update(|_| action(info));
        })
        .detach();
    });
}
