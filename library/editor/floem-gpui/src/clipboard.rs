//! Floem's `Clipboard` on GPUI.
//!
//! Floem's clipboard is a global callable without an app handle; GPUI's needs `&mut App`. Command
//! dispatch (keys, menus, IME commits) runs inside [`with_clipboard`], which reads the system
//! clipboard once and flushes a write at the end, so code like `Clipboard::get_contents()` keeps
//! working unchanged inside commands.

use gpui::{App, ClipboardItem};

use std::cell::RefCell;

#[derive(Default)]
struct Scope {
    depth: usize,
    contents: Option<String>,
    pending_write: Option<String>,
}

thread_local! {
    static SCOPE: RefCell<Scope> = RefCell::default();
}

/// Run `f` (a command dispatch) with the system clipboard available to [`scoped_get`] /
/// [`scoped_put`]: the clipboard is read once at entry; a write is applied at exit.
pub fn with_clipboard<R>(cx: &mut App, f: impl FnOnce(&mut App) -> R) -> R {
    let outer = SCOPE.with(|s| s.borrow().depth > 0);
    if !outer {
        let contents = cx.read_from_clipboard().and_then(|c| c.text());
        SCOPE.with(|s| {
            let mut s = s.borrow_mut();
            s.contents = contents;
            s.pending_write = None;
        });
    }
    SCOPE.with(|s| s.borrow_mut().depth += 1);
    let r = f(cx);
    let write = SCOPE.with(|s| {
        let mut s = s.borrow_mut();
        s.depth -= 1;
        if s.depth == 0 {
            s.pending_write.take()
        } else {
            None
        }
    });
    if let Some(text) = write {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    r
}

pub fn scoped_get() -> Option<String> {
    SCOPE.with(|s| {
        let s = s.borrow();
        if s.depth == 0 {
            tracing::error!("clipboard read outside `with_clipboard`");
        }
        s.contents.clone()
    })
}

pub fn scoped_put(text: String) {
    SCOPE.with(|s| {
        let mut s = s.borrow_mut();
        if s.depth == 0 {
            tracing::error!("clipboard write outside `with_clipboard` (dropped)");
            return;
        }
        // later reads in the same command see the new contents, like the OS clipboard
        s.contents = Some(text.clone());
        s.pending_write = Some(text);
    })
}

/// Floem `floem::Clipboard`.
pub struct Clipboard;

#[derive(Debug)]
pub struct ClipboardError;

impl Clipboard {
    pub fn get_contents() -> Result<String, ClipboardError> {
        scoped_get().ok_or(ClipboardError)
    }

    pub fn set_contents(s: String) -> Result<(), ClipboardError> {
        scoped_put(s);
        Ok(())
    }
}
