//! Lapce `wave_box` (wave.rs): a band whose top and bottom edges are waves (radius 4, period 12),
//! filled with the text color. Used by global search and the diff view.

use gpui::{Hsla, IntoElement, PathBuilder, Styled, canvas, point, px};

pub fn wave_box(color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (w, h) =
                (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let o = bounds.origin;
            let p = |x: f32, y: f32| o + point(px(x), px(y));
            let radius = 4.0;
            let mut path = PathBuilder::fill();
            // same construction as Lapce: quadratic bumps along the bottom edge, back along the top
            path.move_to(p(0.0, h));
            let (mut x, mut dir) = (0.0f32, -1.0f32);
            while x < w {
                path.curve_to(
                    p(x + radius * 3.0, h),
                    p(x + radius * 1.5, h - radius * dir),
                );
                x += radius * 3.0;
                dir *= -1.0;
            }
            path.line_to(p(x, 0.0));
            dir *= -1.0;
            while x >= 0.0 {
                x -= radius * 3.0;
                path.curve_to(p(x, 0.0), p(x + radius * 1.5, -radius * dir));
                dir *= -1.0;
            }
            path.line_to(p(0.0, 0.0));
            path.close();
            if let Ok(path) = path.build() {
                // Lapce's loop overshoots to x = -12; its containers clip, so clip to our bounds
                window.with_content_mask(
                    Some(gpui::ContentMask { bounds }),
                    |window| window.paint_path(path, color),
                );
            }
        },
    )
    .size_full()
}
