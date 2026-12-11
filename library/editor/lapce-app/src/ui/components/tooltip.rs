//! Lapce `tooltip_label` / `tooltip_tip` (app.rs:2158): padding 10/5, radius 6, 1px border,
//! tooltip colors, dropdown shadow, UI font at `ui.font_size`, 4px below the anchor.

use gpui::{
    AnyView, App, AppContext, BoxShadow, Context, IntoElement, Render, SharedString,
    Window, div, point, prelude::*, px,
};

/// The tooltip box itself (for storybooks and static previews).
pub fn tooltip_box(theme: Theme, text: impl Into<SharedString>) -> TooltipView {
    TooltipView {
        theme,
        text: text.into(),
    }
}

use crate::{
    config::color::LapceColor,
    ui::theme::{Theme, sz},
};

pub struct TooltipView {
    theme: Theme,
    text: SharedString,
}

impl Render for TooltipView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        div().pt(sz(4.)).child(
            div()
                .px(sz(10.))
                .py(sz(5.))
                .text_size(t.font_size())
                .font_family(t.ui_font_family())
                .text_color(t.c(LapceColor::TOOLTIP_FOREGROUND))
                .bg(t.c(LapceColor::TOOLTIP_BACKGROUND))
                .border_1()
                .border_color(t.c(LapceColor::LAPCE_BORDER))
                .rounded(sz(6.))
                .shadow(vec![BoxShadow {
                    color: t.c(LapceColor::LAPCE_DROPDOWN_SHADOW),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(3.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .child(self.text.clone()),
        )
    }
}

/// Builder for `.tooltip(..)` on any stateful element (`div().id(..)`).
pub fn tooltip_label(
    theme: Theme,
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        cx.new(|_| TooltipView {
            theme: theme.clone(),
            text: text.clone(),
        })
        .into()
    }
}
