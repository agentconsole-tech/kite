//! Lapce `clickable_icon` / `not_clickable_icon` / `clickable_icon_base` (app.rs:2067-2156).
//! padding 4, radius 6, 1px transparent border → `EDITOR_CARET` when active; hover:
//! `PANEL_HOVERED_BACKGROUND` + pointer; pressed: `PANEL_HOVERED_ACTIVE_BACKGROUND`;
//! disabled: icon `LAPCE_ICON_INACTIVE`, no hover/pointer, clicks ignored.

use gpui::{
    App, Div, ElementId, IntoElement, SharedString, Stateful, Window, div,
    prelude::*,
};

use super::{icon::ui_icon, tooltip::tooltip_label};
use crate::{
    config::color::LapceColor,
    ui::theme::{Theme, sz},
};

fn base(
    id: impl Into<ElementId>,
    theme: &Theme,
    icon: &'static str,
    active: bool,
    disabled: bool,
) -> Stateful<Div> {
    let t = theme;
    let icon_color = if disabled {
        t.c(LapceColor::LAPCE_ICON_INACTIVE)
    } else {
        t.c(LapceColor::LAPCE_ICON_ACTIVE)
    };
    let (hover, pressed) = (
        t.c(LapceColor::PANEL_HOVERED_BACKGROUND),
        t.c(LapceColor::PANEL_HOVERED_ACTIVE_BACKGROUND),
    );
    div()
        .id(id)
        .flex_none()
        .p(sz(4.))
        .rounded(sz(6.))
        .border_1()
        .border_color(if active {
            t.c(LapceColor::EDITOR_CARET)
        } else {
            gpui::transparent_black()
        })
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(pressed))
        })
        .child(ui_icon(t, icon, icon_color))
}

pub fn clickable_icon(
    id: impl Into<ElementId>,
    theme: &Theme,
    icon: &'static str,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    active: bool,
    disabled: bool,
    tooltip: impl Into<SharedString>,
) -> impl IntoElement {
    base(id, theme, icon, active, disabled)
        .when(!disabled, |d| {
            d.on_click(move |_, window, cx| {
                cx.stop_propagation(); // Lapce: on_click_stop
                on_click(window, cx)
            })
        })
        .tooltip(tooltip_label(theme.clone(), tooltip))
}

pub fn not_clickable_icon(
    id: impl Into<ElementId>,
    theme: &Theme,
    icon: &'static str,
    active: bool,
    disabled: bool,
    tooltip: impl Into<SharedString>,
) -> impl IntoElement {
    base(id, theme, icon, active, disabled)
        .tooltip(tooltip_label(theme.clone(), tooltip))
}
