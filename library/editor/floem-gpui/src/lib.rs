//! `floem-gpui`: the part of Floem's API that Lapce's non-view code uses, on GPUI (decision D22).
//!
//! `lapce-app` depends on this crate *as* `floem`, so Lapce's data layer (`Doc`, `EditorData`,
//! `CommonData`, `Find`, completion, ...) is copied with its `use floem::...` lines unchanged.
//! Module paths follow Floem 31fa8f44. Views (`View`, `views::*` widgets, `style`, `taffy`) are
//! not provided: those are rewritten as GPUI views in lapce-app.
//!
//! | Floem | here |
//! |---|---|
//! | `floem::reactive` | `floem_reactive` + GPUI bridge (`ViewTracker`, `init`) — D21 |
//! | `floem::ext_event`, `floem::action::{exec_after, TimerToken}` | same API on GPUI's executor |
//! | `floem::views::editor` | Floem's editor engine (Phase 5.1), import-level edits only |
//! | `floem::text` | GPUI text-layout shim (spike S2) |
//! | `floem::context::PaintCx` | Floem's paint API on a GPUI `Window` (Phase 5.5) |
//! | `floem::Clipboard` | command-scoped GPUI clipboard |
//! | `floem::keyboard`, `floem::pointer` | winit-shaped key/pointer types fed from GPUI (S5) |

pub mod action;
mod bridge;
pub mod clipboard;
pub mod context;
pub mod event;
pub mod ext_event;
pub mod file;
pub mod keyboard;
pub mod menu;
pub mod pointer;
pub mod text;
mod view_id;
mod virtual_vector;
pub mod window;

pub mod views {
    pub mod editor;

    pub use crate::virtual_vector::{Enumerate, VirtualVector};
}

pub use view_id::ViewId;

pub use peniko;
pub use peniko::kurbo;

pub use clipboard::Clipboard;

/// Floem `quit_app`: quit the application (deferred to the bridge flush, where the `App` is).
pub fn quit_app() {
    bridge::defer(|cx| cx.quit());
}

/// Floem `reactive` (= `floem_reactive`) plus the GPUI bridge.
pub mod reactive {
    pub use floem_reactive::*;

    pub use crate::bridge::{OwnedScope, ViewTracker, flush, init};
}

/// Floem `prelude` (the parts Lapce's data layer imports from it).
pub mod prelude {
    pub use peniko::color::palette;

    pub use crate::reactive::{
        RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_rw_signal,
    };
}

/// Theme colors are `peniko::Color` (decision D18); GPUI paints `Hsla`.
pub fn to_hsla(c: peniko::Color) -> gpui::Hsla {
    let [r, g, b, a] = c.to_rgba8().to_u8_array();
    gpui::Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
    .into()
}
