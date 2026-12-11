//! Global text shaper, the GPUI counterpart of Floem's `FONT_SYSTEM`.
//!
//! Floem's editor engine lays out text from many places (movement commands, hit tests, paint),
//! not only inside a frame, so it needs a process-wide shaper. GPUI's frame-scoped layout cache
//! (`finish_frame` is `pub(crate)`) would grow forever outside frames, so we own a
//! `WindowTextSystem` and recycle it periodically. Lapce's `Lines` cache is the real cache.
//!
//! Glyph `FontId`s are only meaningful to the `TextSystem` that produced them, so in the app we
//! must install `cx.text_system()` (the same one windows paint with), never a second platform.

use std::{cell::RefCell, sync::Arc};

use gpui::{FontId, LineLayout, Pixels, TextRun, TextSystem, WindowTextSystem, px};

/// Rebuild the inner `WindowTextSystem` after this many layouts to drop its cache.
const RECYCLE_AFTER: usize = 4096;

struct Shaper {
    ts: Arc<TextSystem>,
    wts: WindowTextSystem,
    uses: usize,
}

thread_local! {
    static SHAPER: RefCell<Option<Shaper>> = const { RefCell::new(None) };
}

/// Install the app's text system. Call once at startup (and in each test thread).
pub fn install(ts: Arc<TextSystem>) {
    SHAPER.with(|s| {
        *s.borrow_mut() = Some(Shaper {
            wts: WindowTextSystem::new(ts.clone()),
            ts,
            uses: 0,
        })
    });
}

/// Install a headless platform text system (tests, benches). Real CoreText/DirectWrite/
/// cosmic shaping, no window. Bundled DejaVu fonts are registered for deterministic tests.
pub fn install_headless() {
    if is_installed() {
        return;
    }
    #[cfg(target_os = "macos")]
    let pts: Arc<dyn gpui::PlatformTextSystem> =
        Arc::new(gpui_apple::AppleTextSystem::new());
    #[cfg(not(target_os = "macos"))]
    let pts = gpui_platform::current_platform(true).text_system();
    let ts = Arc::new(TextSystem::new(pts));
    ts.add_fonts(vec![
        std::borrow::Cow::Borrowed(DEJAVU_SANS),
        std::borrow::Cow::Borrowed(DEJAVU_SANS_MONO),
    ])
    .expect("register bundled fonts");
    install(ts);
}

pub static DEJAVU_SANS: &[u8] =
    include_bytes!("../../../extra/fonts/DejaVu/DejaVuSans.ttf");
pub static DEJAVU_SANS_MONO: &[u8] =
    include_bytes!("../../../extra/fonts/DejaVu/DejaVuSansMono.ttf");

pub fn is_installed() -> bool {
    SHAPER.with(|s| s.borrow().is_some())
}

fn with<R>(f: impl FnOnce(&mut Shaper) -> R) -> R {
    // unit tests (Floem's own engine tests, copied verbatim) get the headless text system
    #[cfg(test)]
    if !is_installed() {
        install_headless();
    }
    SHAPER.with(|s| {
        let mut s = s.borrow_mut();
        let s = s
            .as_mut()
            .expect("text shaper not installed: call text::shaper::install(cx.text_system())");
        f(s)
    })
}

/// Shape one line (no newlines) at a single font size.
pub fn layout_line(text: &str, font_size: f32, runs: &[TextRun]) -> Arc<LineLayout> {
    with(|s| {
        s.uses += 1;
        if s.uses > RECYCLE_AFTER {
            s.wts = WindowTextSystem::new(s.ts.clone());
            s.uses = 0;
        }
        s.wts.layout_line(text, px(font_size), runs, None)
    })
}

pub fn resolve_font(font: &gpui::Font) -> FontId {
    with(|s| s.ts.resolve_font(font))
}

/// (ascent, descent) both positive, in px, like cosmic-text's glyph metrics.
pub fn ascent_descent(font_id: FontId, font_size: f32) -> (f32, f32) {
    with(|s| {
        let a: Pixels = s.ts.ascent(font_id, px(font_size));
        let d: Pixels = s.ts.descent(font_id, px(font_size));
        (f32::from(a).abs(), f32::from(d).abs())
    })
}
