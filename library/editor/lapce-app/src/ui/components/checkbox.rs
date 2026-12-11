//! Lapce `checkbox` (settings.rs): a font-size box with a 1px border (radius 2) in the editor
//! foreground color, showing Lapce's tick SVG when checked.

use gpui::{IntoElement, div, prelude::*, px};

use crate::{
    config::color::LapceColor,
    ui::{
        components::icon::lapce_icon,
        theme::{Theme, sz},
    },
};

/// Upstream `CHECKBOX_SVG`, verbatim.
pub const CHECKBOX_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-2 -2 16 16"><polygon points="5.19,11.83 0.18,7.44 1.82,5.56 4.81,8.17 10,1.25 12,2.75" /></svg>"#;

pub fn checkbox(t: &Theme, checked: bool) -> impl IntoElement {
    let size = t.0.ui.font_size() as f32;
    let color = t.c(LapceColor::EDITOR_FOREGROUND);
    div()
        .flex_none()
        .size(sz(size))
        .border_1()
        .rounded(px(2.))
        .border_color(color)
        .when(checked, |d| {
            d.child(lapce_icon(CHECKBOX_SVG, Some(color), sz(size)))
        })
}
