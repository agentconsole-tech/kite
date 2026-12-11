//! Text: font-family lists (config) and the GPUI-backed replacement for
//! `floem_renderer::text` used by the editor engine (spike S2, Phase 5.2). Same public names as
//! Floem so the engine code is copied with import-only edits.
pub mod attrs;
pub mod family;
pub mod layout;
pub mod shaper;

pub use attrs::{
    Attrs, AttrsList, Color, FamilyOwned, LineHeightValue, Metrics, Stretch, Style,
    Weight,
};
pub use layout::{
    Affinity, Align, BufferLine, Cursor, HitPoint, HitPosition, LayoutGlyph,
    LayoutLine, LayoutRun, LayoutRunIter, TextLayout, Wrap,
};
