//! System clipboard (Phase 4.7). Lapce's `SystemClipboard` (Floem's clipboard) becomes GPUI's
//! clipboard behind editor-core's `Clipboard` trait, which `Action::do_edit` uses for cut/copy/paste.

use gpui::{App, ClipboardItem};
use lapce_core::register::Clipboard;

pub struct SystemClipboard<'a>(pub &'a mut App);

impl Clipboard for SystemClipboard<'_> {
    fn get_string(&mut self) -> Option<String> {
        self.0.read_from_clipboard().and_then(|c| c.text())
    }

    fn put_string(&mut self, s: impl AsRef<str>) {
        self.0
            .write_to_clipboard(ClipboardItem::new_string(s.as_ref().to_string()));
    }
}

pub use floem::clipboard::{scoped_get, scoped_put, with_clipboard};
