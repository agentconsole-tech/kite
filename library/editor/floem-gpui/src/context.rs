//! GPUI implementation of the slice of Floem's `PaintCx` the editor paint code uses (Phase 5.5).
//!
//! Floem's editor (`view.rs` `EditorView::paint_*`) and Lapce's editor view call exactly
//! `fill`, `stroke`, `draw_text`, `save`/`restore`/`clip`. Keeping that API lets both paint
//! routines be copied verbatim. Coordinates are view-relative logical px like Floem's; this
//! context adds the element origin and applies the clip stack as GPUI content masks.

use gpui::{
    App, Bounds, ContentMask, Corners, Hsla, PathBuilder, Pixels, Window, point, px,
    size,
};
use peniko::{
    BrushRef, Color,
    kurbo::{PathEl, Point, Rect, Shape, Stroke},
};

use crate::{text::TextLayout, to_hsla};

pub struct PaintCx<'a> {
    pub window: &'a mut Window,
    pub app: &'a mut App,
    /// Window position of the view's (0, 0).
    origin: gpui::Point<Pixels>,
    clip: Option<Rect>,
    saved: Vec<Option<Rect>>,
}

fn brush_color<'b>(brush: impl Into<BrushRef<'b>>) -> Hsla {
    match brush.into() {
        BrushRef::Solid(c) => to_hsla(c),
        // Lapce's editor paints solid colors only; gradients fall back to their first stop
        BrushRef::Gradient(g) => {
            g.stops.first().map_or(gpui::transparent_black(), |s| {
                to_hsla(s.color.to_alpha_color())
            })
        }
        BrushRef::Image(_) => gpui::transparent_black(),
    }
}

impl<'a> PaintCx<'a> {
    pub fn new(
        window: &'a mut Window,
        app: &'a mut App,
        origin: gpui::Point<Pixels>,
    ) -> Self {
        Self {
            window,
            app,
            origin,
            clip: None,
            saved: Vec::new(),
        }
    }

    fn pt(&self, p: Point) -> gpui::Point<Pixels> {
        self.origin + point(px(p.x as f32), px(p.y as f32))
    }

    fn bounds(&self, r: Rect) -> Bounds<Pixels> {
        Bounds::new(
            self.pt(Point::new(r.x0, r.y0)),
            size(px(r.width() as f32), px(r.height() as f32)),
        )
    }

    fn masked(&mut self, f: impl FnOnce(&mut Window)) {
        match self.clip {
            Some(c) => {
                let mask = ContentMask {
                    bounds: self.bounds(c),
                };
                self.window.with_content_mask(Some(mask), f)
            }
            None => f(self.window),
        }
    }

    pub fn save(&mut self) {
        self.saved.push(self.clip);
    }

    pub fn restore(&mut self) {
        self.clip = self.saved.pop().flatten();
    }

    /// Floem intersects with the current clip (renderers clip to the shape's bounding box).
    pub fn clip(&mut self, shape: &impl Shape) {
        let r = shape.bounding_box();
        self.clip = Some(match self.clip {
            Some(c) => c.intersect(r),
            None => r,
        });
    }

    pub fn fill<'b>(
        &mut self,
        shape: &impl Shape,
        brush: impl Into<BrushRef<'b>>,
        blur_radius: f64,
    ) {
        let color = brush_color(brush);
        if let Some(r) = shape.as_rect() {
            let b = self.bounds(r);
            let blur = blur_radius;
            self.masked(|w| {
                if blur > 0.0 {
                    w.paint_drop_shadows(
                        b,
                        Corners::default(),
                        &[gpui::BoxShadow {
                            color,
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(blur as f32),
                            spread_radius: px(0.),
                            inset: false,
                        }],
                    )
                } else {
                    w.paint_quad(gpui::fill(b, color))
                }
            });
        } else if let Some(rr) = shape.as_rounded_rect() {
            let b = self.bounds(rr.rect());
            let r = rr.radii();
            let corners = Corners {
                top_left: px(r.top_left as f32),
                top_right: px(r.top_right as f32),
                bottom_right: px(r.bottom_right as f32),
                bottom_left: px(r.bottom_left as f32),
            };
            self.masked(|w| {
                w.paint_quad(gpui::fill(b, color).corner_radii(corners))
            });
        } else {
            let mut builder = PathBuilder::fill();
            self.append(&mut builder, shape);
            if let Ok(path) = builder.build() {
                self.masked(|w| w.paint_path(path, color));
            }
        }
    }

    pub fn stroke<'b>(
        &mut self,
        shape: &impl Shape,
        brush: impl Into<BrushRef<'b>>,
        stroke: &Stroke,
    ) {
        let color = brush_color(brush);
        let width = stroke.width as f32;
        // axis-aligned lines (indent guides, underlines, caret) as quads: crisp and cheap
        if let Some(l) = shape.as_line()
            && (l.p0.x == l.p1.x || l.p0.y == l.p1.y)
        {
            {
                let r = if l.p0.x == l.p1.x {
                    Rect::new(
                        l.p0.x - stroke.width / 2.0,
                        l.p0.y.min(l.p1.y),
                        l.p0.x + stroke.width / 2.0,
                        l.p0.y.max(l.p1.y),
                    )
                } else {
                    Rect::new(
                        l.p0.x.min(l.p1.x),
                        l.p0.y - stroke.width / 2.0,
                        l.p0.x.max(l.p1.x),
                        l.p0.y + stroke.width / 2.0,
                    )
                };
                let b = self.bounds(r);
                self.masked(|w| w.paint_quad(gpui::fill(b, color)));
                return;
            }
        }
        if let Some(r) = shape.as_rect() {
            let b = self.bounds(r);
            self.masked(|w| {
                w.paint_quad(
                    gpui::outline(b, color, gpui::BorderStyle::Solid)
                        .border_widths(px(width)),
                )
            });
            return;
        }
        let mut builder = PathBuilder::stroke(px(width));
        self.append(&mut builder, shape);
        if let Ok(path) = builder.build() {
            self.masked(|w| w.paint_path(path, color));
        }
    }

    fn append(&self, builder: &mut PathBuilder, shape: &impl Shape) {
        for el in shape.path_elements(0.1) {
            match el {
                PathEl::MoveTo(p) => builder.move_to(self.pt(p)),
                PathEl::LineTo(p) => builder.line_to(self.pt(p)),
                PathEl::QuadTo(c, p) => builder.curve_to(self.pt(p), self.pt(c)),
                PathEl::CurveTo(c1, c2, p) => {
                    builder.cubic_bezier_to(self.pt(p), self.pt(c1), self.pt(c2))
                }
                PathEl::ClosePath => builder.close(),
            }
        }
    }

    /// Floem `draw_text`: glyphs at `pos + (glyph.x, run.line_y)` (baseline), skipping runs and
    /// glyphs outside the clip like Floem's renderers.
    pub fn draw_text(&mut self, layout: &TextLayout, pos: impl Into<Point>) {
        let pos: Point = pos.into();
        let clip = self.clip;
        let origin = self.origin;
        let content_mask = clip.map(|c| ContentMask {
            bounds: self.bounds(c),
        });
        let window = &mut *self.window;
        let paint = |window: &mut Window| {
            for run in layout.layout_runs() {
                let y = pos.y + run.line_y as f64;
                if let Some(c) = clip {
                    let top = pos.y + run.line_top as f64;
                    if top + run.line_height as f64 <= c.y0 {
                        continue;
                    }
                    if top >= c.y1 {
                        break;
                    }
                }
                for g in run.glyphs {
                    let x = pos.x + g.x as f64;
                    if let Some(c) = clip {
                        if x + (g.w as f64) < c.x0 {
                            continue;
                        }
                        if x > c.x1 {
                            break;
                        }
                    }
                    let o = origin + point(px(x as f32), px(y as f32));
                    let size = px(g.font_size);
                    let _ = if g.is_emoji {
                        window.paint_emoji(o, g.font_id, g.glyph_id, size)
                    } else {
                        let color = g.color_opt.unwrap_or(to_hsla(Color::BLACK));
                        window.paint_glyph(o, g.font_id, g.glyph_id, size, color)
                    };
                }
            }
        };
        match content_mask {
            Some(m) => window.with_content_mask(Some(m), paint),
            None => paint(window),
        }
    }
}
