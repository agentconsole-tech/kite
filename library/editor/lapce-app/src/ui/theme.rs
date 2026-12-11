//! Theme bridge and units (Phase 3.1–3.2).
//!
//! - Colors: `Theme::c(LapceColor::X)` reads the resolved Lapce theme (same keys and values as
//!   the Floem build, verified by `tests/config_parity.rs`) and converts at render (D18).
//! - Units: Floem zoomed the whole window with `ui.scale` (`window_scale`). GPUI has no
//!   production zoom, so the root sets `rem = 16px × ui.scale` and every Lapce size is expressed
//!   with [`sz`] (rems). A Lapce `padding(4.0)` becomes `.p(sz(4.))` and scales correctly
//!   (spike S1, E5). Only 1px hairlines stay in px.

use std::sync::Arc;

use gpui::{Font, Hsla, Rems, SharedString, Window, px, rems};

use floem::text::FamilyOwned;

use crate::{config::LapceConfig, ui::to_hsla};

/// Lapce size in logical px at `ui.scale = 1`, as rems (scales with `ui.scale`).
pub fn sz(lapce_px: f32) -> Rems {
    rems(lapce_px / 16.0)
}

/// Apply Lapce's `window_scale` (`ui.scale`, changed live by ZoomIn/ZoomOut) to a window. Call
/// from each window's root `render`.
pub fn apply_ui_scale(scale: f64, window: &mut Window) {
    window.set_rem_size(px(16.0 * scale as f32));
}

/// Cheap handle (Arc) to the resolved config, passed to components like Lapce passes its
/// `config` signal.
#[derive(Clone)]
pub struct Theme(pub Arc<LapceConfig>);

impl Theme {
    pub fn c(&self, name: &str) -> Hsla {
        to_hsla(self.0.color(name))
    }

    pub fn font_size(&self) -> Rems {
        sz(self.0.ui.font_size() as f32)
    }

    pub fn icon_size(&self) -> Rems {
        sz(self.0.ui.icon_size() as f32)
    }

    /// `ui.font-family` as a GPUI font: first family + the rest as fallbacks. Empty (Lapce's
    /// default) means the system UI font, like Floem.
    pub fn ui_font(&self) -> Font {
        font_from_list(&self.0.ui.font_family)
    }

    pub fn ui_font_family(&self) -> SharedString {
        self.ui_font().family
    }
}

pub fn font_from_list(list: &str) -> Font {
    let names: Vec<String> = FamilyOwned::parse_list(list)
        .map(|f| family_name(&f))
        .collect();
    let mut font = gpui::font(
        names
            .first()
            .cloned()
            .unwrap_or_else(|| ".SystemUIFont".into()),
    );
    if names.len() > 1 {
        font.fallbacks = Some(gpui::FontFallbacks::from_fonts(names[1..].to_vec()));
    }
    font
}

/// Generic CSS families → concrete fonts (one table: `FamilyOwned::resolve`). An empty list is
/// the system UI font.
fn family_name(f: &FamilyOwned) -> String {
    f.resolve()
}
