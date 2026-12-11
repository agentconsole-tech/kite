//! The About popup (Phase 7.5): GPUI counterpart of Lapce's `about_popup` and
//! `exclusive_popup` (lapce-app/src/about.rs), over the verbatim `AboutData`.
//!
//! A layer over the window tab while `visible`: a half-transparent `LAPCE_DROPDOWN_SHADOW`
//! backdrop (a press on it closes the popup; it also keeps hover from things behind) around a
//! centered `PANEL_BACKGROUND` box: the 100px logo, "Kite Code", the version, the upstream engine
//! link, and the attribution. Esc closes through `AboutData`'s keymaps
//! (`Focus::AboutPopup`).

use floem::reactive::SignalGet;
use gpui::{AnyElement, IntoElement, MouseButton, div, prelude::*};
use lapce_core::meta::VERSION;

use crate::{
    config::{LapceConfig, color::LapceColor},
    ui::{
        components::{icon::lapce_icon, web_link::web_link},
        theme::{Theme, sz},
    },
    window_tab::WindowTabData,
};

/// Upstream `AboutUri`, verbatim.
pub struct AboutUri {}

impl AboutUri {
    pub const GITHUB: &'static str = "https://github.com/lapce/lapce";
    pub const CODICONS: &'static str =
        "https://github.com/microsoft/vscode-codicons";
}

/// The popup layer, or `None` while hidden. Reads `visible` tracked (call in the window's
/// tracker pass).
pub fn about_popup(tab: &WindowTabData, config: &LapceConfig) -> Option<AnyElement> {
    let about = tab.about_data.clone();
    if !about.visible.get() {
        return None;
    }
    let t = Theme(std::sync::Arc::new(config.clone()));
    let internal_command = tab.common.internal_command;
    let link_color = t.c(LapceColor::EDITOR_LINK);
    let link = |id: &'static str, text: &'static str, uri: &'static str, mt: f32| {
        div()
            .mt(sz(mt))
            .debug_selector(move || format!("about-{id}"))
            .child(web_link(id, text, uri, link_color, internal_command))
    };
    let content = div()
        .flex()
        .flex_col()
        .items_center()
        .child(lapce_icon(
            &config.logo_svg(),
            Some(t.c(LapceColor::EDITOR_FOREGROUND)),
            sz(100.),
        ))
        .child(
            div()
                .mt(sz(10.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(t.c(LapceColor::EDITOR_FOREGROUND))
                .child("Kite Code"),
        )
        .child(
            div()
                .mt(sz(10.))
                .text_color(t.c(LapceColor::EDITOR_DIM))
                .child(format!("Version: {VERSION}")),
        )
        .child(link(
            "upstream",
            "Editor engine: Lapce",
            AboutUri::GITHUB,
            20.,
        ))
        .child(
            div()
                .mt(sz(40.))
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(t.c(LapceColor::EDITOR_DIM))
                .child("Attributions"),
        )
        .child(link(
            "codicons",
            "Codicons (CC-BY-4.0)",
            AboutUri::CODICONS,
            10.,
        ));

    let close = about.clone();
    Some(
        // upstream `exclusive_popup`
        div()
            .id("about-backdrop")
            .debug_selector(|| "about-backdrop".into())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .bg(t.c(LapceColor::LAPCE_DROPDOWN_SHADOW).opacity(0.5))
            .occlude()
            .on_any_mouse_down(move |_, _, cx| {
                cx.stop_propagation();
                close.close();
            })
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .child(
                div().flex_grow(1.).flex().flex_row().items_center().child(
                    div()
                        .id("about")
                        .debug_selector(|| "about".into())
                        .py(sz(25.))
                        .px(sz(100.))
                        .border_1()
                        .rounded(sz(6.))
                        .border_color(t.c(LapceColor::LAPCE_BORDER))
                        .bg(t.c(LapceColor::PANEL_BACKGROUND))
                        .cursor_default()
                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation()
                        })
                        .child(content),
                ),
            )
            .into_any_element(),
    )
}
