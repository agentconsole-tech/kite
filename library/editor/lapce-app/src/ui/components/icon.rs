//! Icons (decision D11, spike S3): every Lapce icon is an SVG string.
//! - `Some(color)` → single-color mask via `svg().data()` (content-hash cached)
//! - `None` → full-color icon rasterized at the exact device size (plain `img()` blurs at 24–32px)

use std::{collections::HashMap, sync::Arc};

use gpui::{
    AbsoluteLength, AnyElement, App, Global, Hsla, ImageCacheError, ImageSource,
    IntoElement, RenderImage, Styled, Window, img, svg,
};

use crate::ui::theme::Theme;

#[derive(Default)]
struct ExactRasterCache(HashMap<(u64, u32), Arc<RenderImage>>);
impl Global for ExactRasterCache {}

fn hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// Lapce's `svg(..).style(|s| s.size(..).color(..))` (and color-less theme icons).
pub fn lapce_icon(
    svg_str: &str,
    color: Option<Hsla>,
    size: impl Into<AbsoluteLength>,
) -> AnyElement {
    let size: AbsoluteLength = size.into();
    match color {
        Some(c) => svg()
            .data(svg_str.as_bytes())
            .size(size)
            .flex_none()
            .text_color(c)
            .into_any_element(),
        None => {
            let bytes: Arc<[u8]> = Arc::from(svg_str.as_bytes());
            let key = hash(&bytes);
            img(ImageSource::Custom(Arc::new(
                move |window: &mut Window, cx: &mut App| {
                    let target = (f32::from(size.to_pixels(window.rem_size()))
                        * window.scale_factor())
                    .round()
                    .max(1.0) as u32;
                    if let Some(hit) = cx
                        .default_global::<ExactRasterCache>()
                        .0
                        .get(&(key, target))
                    {
                        return Some(Ok(hit.clone()));
                    }
                    let r = cx.svg_renderer();
                    let result =
                        r.render_single_frame(&bytes, 0.5).and_then(|probe| {
                            let intrinsic = probe.size(0).width.0.max(1) as f32;
                            r.render_single_frame(
                                &bytes,
                                target as f32 / (intrinsic * 2.0),
                            )
                        });
                    match result {
                        Ok(image) => {
                            cx.default_global::<ExactRasterCache>()
                                .0
                                .insert((key, target), image.clone());
                            Some(Ok(image))
                        }
                        Err(e) => {
                            Some(Err(ImageCacheError::Other(Arc::new(e.into()))))
                        }
                    }
                },
            )))
            .size(size)
            .flex_none()
            .into_any_element()
        }
    }
}

/// A UI icon by `LapceIcons::*` name from the active icon theme (Lapce `config.ui_svg`).
pub fn ui_icon(theme: &Theme, icon: &'static str, color: Hsla) -> AnyElement {
    lapce_icon(&theme.0.ui_svg(icon), Some(color), theme.icon_size())
}
