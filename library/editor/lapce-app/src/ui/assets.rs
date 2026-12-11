//! Bundled assets.
//!
//! Spike S3 showed no GPUI `AssetSource` is needed for icons: they are SVG strings (embedded
//! codicons or icon-theme files read at runtime) drawn with `svg().data(bytes)`, which caches by
//! content hash. Fonts are registered with the text system, mirroring lapce-app's
//! `vendored-fonts` feature.

use gpui::App;

/// Font family used for UI text until the config system lands (Phase 2/3).
pub const UI_FONT: &str = "DejaVu Sans";

pub const LAPCE_LOGO: &[u8] = include_bytes!("../../../icons/lapce/lapce_logo.svg");

#[cfg(feature = "vendored-fonts")]
const FONTS: [&[u8]; 2] = [
    include_bytes!("../../../extra/fonts/DejaVu/DejaVuSans.ttf"),
    include_bytes!("../../../extra/fonts/DejaVu/DejaVuSansMono.ttf"),
];

pub fn register_fonts(cx: &mut App) {
    #[cfg(feature = "vendored-fonts")]
    if let Err(err) = cx.text_system().add_fonts(
        FONTS
            .iter()
            .map(|f| std::borrow::Cow::Borrowed(*f))
            .collect(),
    ) {
        eprintln!("failed to register bundled fonts: {err:?}");
    }
    #[cfg(not(feature = "vendored-fonts"))]
    let _ = cx;
}
