//! Window messages (Phase 7.5): GPUI counterpart of Lapce's `window_message_view`
//! (lapce-app/src/app.rs) over `WindowTabData::messages` (LSP `window/showMessage`).
//!
//! A column on the right of the workbench (360 wide, at most 80%, 10px padding), scrollable,
//! one card per message: error or warning icon, bold title, message text, and a close button.
//! Double-click also removes a card; right-click copies its text (upstream `SystemClipboard`).
//! Only the cards take the pointer.

use floem::reactive::{SignalGet, SignalUpdate};
use gpui::{
    AnyElement, ClipboardItem, IntoElement, MouseButton, div, prelude::*, relative,
};
use lsp_types::MessageType;

use crate::{
    config::{LapceConfig, color::LapceColor, icon::LapceIcons},
    ui::{
        components::{button::clickable_icon, icon::lapce_icon},
        theme::{Theme, sz},
    },
    window_tab::WindowTabData,
};

/// The message layer, or `None` without messages. Reads `messages` tracked.
pub fn window_message_view(
    tab: &WindowTabData,
    config: &LapceConfig,
) -> Option<AnyElement> {
    let messages = tab.messages;
    let list = messages.get();
    if list.is_empty() {
        return None;
    }
    let t = Theme(std::sync::Arc::new(config.clone()));
    let cards = list.into_iter().enumerate().map(|(i, (title, message))| {
        let is_error = matches!(message.typ, MessageType::ERROR);
        let (icon, color) = if is_error {
            (LapceIcons::ERROR, t.c(LapceColor::LAPCE_ERROR))
        } else {
            (LapceIcons::WARNING, t.c(LapceColor::LAPCE_WARN))
        };
        let text = message.message.clone();
        div()
            .id(("window-message", i))
            .debug_selector(move || format!("window-message-{i}"))
            .flex()
            .w_full()
            .items_start()
            .p(sz(10.))
            .border_1()
            .rounded(sz(6.))
            .border_color(t.c(LapceColor::LAPCE_BORDER))
            .bg(t.c(LapceColor::PANEL_BACKGROUND))
            .when(i > 0, |d| d.mt(sz(10.)))
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_click(move |e, _, cx| {
                cx.stop_propagation();
                if e.click_count() == 2 {
                    messages.update(|messages| {
                        messages.remove(i);
                    });
                }
            })
            .on_mouse_up(MouseButton::Right, move |_, _, cx| {
                cx.stop_propagation();
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                }
            })
            .child(div().flex_none().mr(sz(10.)).mt(sz(4.)).child(lapce_icon(
                &config.ui_svg(icon),
                Some(color),
                t.icon_size(),
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_basis(gpui::px(0.))
                    .flex_grow(1.)
                    .line_height(relative(1.8))
                    .child(div().font_weight(gpui::FontWeight::BOLD).child(title))
                    .child(div().mt(sz(5.)).child(message.message)),
            )
            .child(div().ml(sz(6.)).child(clickable_icon(
                ("window-message-close", i),
                &t,
                LapceIcons::CLOSE,
                move |_, _| {
                    messages.update(|messages| {
                        messages.remove(i);
                    });
                },
                false,
                false,
                "Close",
            )))
    });
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .justify_end()
            .child(
                div()
                    .w(sz(360.))
                    .max_w(relative(0.8))
                    .p(sz(10.))
                    .h_full()
                    .child(
                        div()
                            .id("window-messages")
                            .flex()
                            .flex_col()
                            .w_full()
                            .max_h_full()
                            .overflow_y_scroll()
                            .children(cards),
                    ),
            )
            .into_any_element(),
    )
}
