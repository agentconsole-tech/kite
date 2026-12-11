//! Lapce `foldable_panel_section` and `PanelBuilder` (lapce-app/src/panel/view.rs): a panel made
//! of titled sections that fold.
//!
//! Each section: a header (`PANEL_FOLD_DOWN` / `PANEL_FOLD_UP` icon and the name, 10/6 padding,
//! `EDITOR_BACKGROUND`, click toggles the section's `open` signal) above its content, which is
//! hidden while folded. Sizing as `add_general`: open with a fixed height, open and flexible
//! (`flex_grow 1, basis 0`), or folded (shrinks to the header; in the bottom container it keeps
//! `flex_grow 0.3`). Sections stack in a column, or a row in the bottom container.
//!
//! The caller reads each `open` signal in its tracked pass (it is read here untracked).

use floem::reactive::{RwSignal, SignalGet, SignalUpdate};
use gpui::{AnyElement, Div, IntoElement, div, prelude::*, px};

use crate::{
    config::{color::LapceColor, icon::LapceIcons},
    panel::position::PanelPosition,
    ui::{
        components::icon::ui_icon,
        theme::{Theme, sz},
    },
};

/// Upstream's height options for a section.
#[derive(Clone, Copy)]
pub enum SectionHeight {
    /// `add` / `add_style`: grow to share the panel
    Flex,
    /// `add_height`: this many Lapce px while open
    Px(f32),
}

/// Upstream `foldable_panel_section` + the `add_general` sizing.
pub fn foldable_section(
    t: &Theme,
    id: &'static str,
    name: &'static str,
    open: RwSignal<bool>,
    height: SectionHeight,
    position: PanelPosition,
    content: impl IntoElement,
) -> Div {
    let is_open = open.get_untracked();
    let header = div()
        .id(("panel-section", id_hash(id)))
        .debug_selector(move || format!("panel-section-{id}"))
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .px(sz(10.))
        .py(sz(6.))
        .cursor_pointer()
        .bg(t.c(LapceColor::EDITOR_BACKGROUND))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            open.update(|open| *open = !*open);
        })
        .child(div().p(sz(4.)).child(ui_icon(
            t,
            if is_open {
                LapceIcons::PANEL_FOLD_DOWN
            } else {
                LapceIcons::PANEL_FOLD_UP
            },
            t.c(LapceColor::LAPCE_ICON_ACTIVE),
        )))
        .child(div().pl(sz(3.)).child(name));
    let section = div()
        .flex()
        .flex_col()
        .w_full()
        .min_h_0()
        .child(header)
        .when(is_open, |d| {
            d.child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(content),
            )
        });
    match (is_open, height) {
        (true, SectionHeight::Px(h)) => section.h(sz(h)).flex_none(),
        (true, SectionHeight::Flex) => section.flex_grow(1.).flex_basis(px(0.)),
        (false, _) if position.is_bottom() => {
            section.flex_grow(0.3).flex_basis(px(0.))
        }
        (false, _) => section.flex_none(),
    }
}

/// Upstream `PanelBuilder::build`: sections in a column (a row in the bottom container).
pub fn sections(position: PanelPosition, sections: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .size_full()
        .when(!position.is_bottom(), |d| d.flex_col())
        .children(sections)
}

fn id_hash(id: &str) -> usize {
    id.bytes()
        .fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize))
}
