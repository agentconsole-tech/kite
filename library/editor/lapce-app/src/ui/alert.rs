//! Alert box: GPUI `alert_box` (lapce-app/src/alert.rs) over Lapce's `AlertBoxData`.
//!
//! Same behavior as Floem's: a button runs its action (which closes the alert itself), "Cancel"
//! clears `active`, and the backdrop swallows clicks. The window root tracks the signals read
//! here ([`track`]) and re-renders when they change.

use gpui::{AnyElement, IntoElement, div, prelude::*, px, svg};

use floem::reactive::{SignalGet, SignalTrack, SignalUpdate, SignalWith};

use crate::{
    alert::AlertBoxData,
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    ui::color,
};

/// The signals [`alert_box`] reads (call inside the root's `ViewTracker::track`).
pub fn track(alert: &AlertBoxData) {
    alert.active.track();
    alert.title.track();
    alert.msg.track();
    alert.buttons.track();
}

pub fn alert_box(alert: &AlertBoxData, config: &LapceConfig) -> Option<AnyElement> {
    if !alert.active.get_untracked() {
        return None;
    }
    let c = |name| color(config, name);
    let warn_svg = config.ui_svg(LapceIcons::WARNING);
    let button = |id: usize, text: String| {
        div()
            .id(("alert-button", id))
            .w_full()
            .py_1()
            .flex()
            .justify_center()
            .rounded(px(6.))
            .border_1()
            .border_color(c(LapceColor::LAPCE_BORDER))
            .hover(|s| s.bg(c(LapceColor::PANEL_HOVERED_BACKGROUND)))
            .active(|s| s.bg(c(LapceColor::PANEL_HOVERED_ACTIVE_BACKGROUND)))
            .cursor_pointer()
            .child(text)
    };
    let active = alert.active;
    let buttons = alert.buttons.with_untracked(|b| b.clone());
    Some(
        div()
            .id("alert-backdrop")
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.4))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("alert-box")
                    .w(px(250.))
                    .p_5()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(c(LapceColor::LAPCE_BORDER))
                    .bg(c(LapceColor::PANEL_BACKGROUND))
                    .text_color(c(LapceColor::EDITOR_FOREGROUND))
                    .shadow_lg()
                    .child(
                        svg()
                            .data(warn_svg.as_bytes())
                            .size(px(50.))
                            .text_color(c(LapceColor::LAPCE_WARN)),
                    )
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::BOLD)
                            .child(alert.title.get_untracked()),
                    )
                    .child(div().text_sm().child(alert.msg.get_untracked()))
                    .children(buttons.into_iter().enumerate().map(|(i, b)| {
                        let action = b.action.clone();
                        button(i, b.text.clone()).on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            crate::clipboard::with_clipboard(cx, |_| action());
                        })
                    }))
                    .child(button(usize::MAX, "Cancel".into()).on_click(
                        move |_, _, cx| {
                            cx.stop_propagation();
                            active.set(false);
                        },
                    )),
            )
            .into_any_element(),
    )
}
