//! Floem `rich_text`: a laid-out shim `TextLayout` (attributed runs, e.g. Lapce's parsed
//! markdown) painted through the shim's `PaintCx`, wrapped at `max_width` (Lapce px).

use floem::{context::PaintCx, text::TextLayout};
use gpui::{IntoElement, canvas, div, prelude::*, px};

pub fn rich_text(layout: &TextLayout, max_width: f32) -> impl IntoElement {
    let mut layout = layout.clone();
    layout.set_size(max_width, f32::MAX);
    let size = layout.size();
    div()
        .flex_none()
        .w(px(size.width.ceil() as f32))
        .h(px(size.height.ceil() as f32))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let mut pcx = PaintCx::new(window, cx, bounds.origin);
                    pcx.draw_text(&layout, (0.0, 0.0));
                },
            )
            .size_full(),
        )
}
