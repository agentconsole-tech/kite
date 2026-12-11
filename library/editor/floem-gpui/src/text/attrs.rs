//! Drop-in replacement for `floem_renderer::text::{Attrs, AttrsList, FamilyOwned, ...}`.
//!
//! Semantics follow Floem/cosmic-text 0.14:
//! - `Attrs::new()` has `font_size = 16` but *no metrics* until `font_size()`/`line_height()`
//!   is called; layout then falls back to the buffer default metrics (16/16).
//! - `AttrsList::add_span` overwrites any overlapping part of earlier spans (RangeMap semantics).

use std::ops::Range;

pub type Color = gpui::Hsla;

/// Lapce passes theme colors (`peniko::Color`, decision D18) to `Attrs::color`; GPUI code passes
/// `Hsla`. Both work without touching the copied call sites.
pub trait IntoTextColor {
    fn into_text_color(self) -> Color;
}

impl IntoTextColor for gpui::Hsla {
    fn into_text_color(self) -> Color {
        self
    }
}

impl IntoTextColor for gpui::Rgba {
    fn into_text_color(self) -> Color {
        self.into()
    }
}

impl IntoTextColor for peniko::Color {
    fn into_text_color(self) -> Color {
        crate::to_hsla(self)
    }
}

pub use super::family::FamilyOwned;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeightValue {
    Normal(f32),
    Px(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Weight(pub u16);
impl Weight {
    pub const THIN: Weight = Weight(100);
    pub const EXTRA_LIGHT: Weight = Weight(200);
    pub const LIGHT: Weight = Weight(300);
    pub const NORMAL: Weight = Weight(400);
    pub const MEDIUM: Weight = Weight(500);
    pub const SEMIBOLD: Weight = Weight(600);
    pub const BOLD: Weight = Weight(700);
    pub const EXTRA_BOLD: Weight = Weight(800);
    pub const BLACK: Weight = Weight(900);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Style {
    #[default]
    Normal,
    Italic,
    Oblique,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Stretch {
    #[default]
    Normal,
    Condensed,
    Expanded,
}

/// (font_size, line_height) in px, as cosmic-text `Metrics`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub font_size: f32,
    pub line_height: f32,
}

/// Floem's `Attrs<'a>` borrows the family list (`cosmic_text::Attrs<'a>`); the shim stores an
/// owned family but keeps the lifetime parameter so Lapce's signatures (`Attrs<'a>`) compile
/// unchanged.
#[derive(Clone, Debug, PartialEq)]
pub struct Attrs<'a> {
    pub color: Option<Color>,
    pub family: FamilyOwned,
    pub stretch: Stretch,
    pub style: Style,
    pub weight: Weight,
    pub metadata: usize,
    pub font_size: f32,
    line_height: LineHeightValue,
    metrics: Option<Metrics>,
    _family: std::marker::PhantomData<&'a [FamilyOwned]>,
}

impl Default for Attrs<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> Attrs<'a> {
    /// Owned copy (cosmic-text `AttrsOwned`): the shim's attrs never borrow, so this is a move.
    pub fn into_static(self) -> Attrs<'static> {
        Attrs {
            color: self.color,
            family: self.family,
            stretch: self.stretch,
            style: self.style,
            weight: self.weight,
            metadata: self.metadata,
            font_size: self.font_size,
            line_height: self.line_height,
            metrics: self.metrics,
            _family: std::marker::PhantomData,
        }
    }

    pub fn new() -> Self {
        Self {
            color: None,
            family: FamilyOwned::SansSerif,
            stretch: Stretch::Normal,
            style: Style::Normal,
            weight: Weight::NORMAL,
            metadata: 0,
            font_size: 16.0,
            line_height: LineHeightValue::Normal(1.0),
            metrics: None,
            _family: std::marker::PhantomData,
        }
    }

    pub fn color(mut self, color: impl IntoTextColor) -> Self {
        self.color = Some(color.into_text_color());
        self
    }

    /// Like Floem: only the first family is used.
    pub fn family(mut self, family: &'a [FamilyOwned]) -> Self {
        if let Some(f) = family.first() {
            self.family = f.clone();
        }
        self
    }

    pub fn stretch(mut self, stretch: Stretch) -> Self {
        self.stretch = stretch;
        self
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub fn weight(mut self, weight: Weight) -> Self {
        self.weight = weight;
        self
    }

    pub fn raw_weight(mut self, weight: u16) -> Self {
        self.weight = Weight(weight);
        self
    }

    fn update_metrics(&mut self) {
        let line_height = match self.line_height {
            LineHeightValue::Normal(n) => self.font_size * n,
            LineHeightValue::Px(n) => n,
        };
        self.metrics = Some(Metrics {
            font_size: self.font_size,
            line_height,
        });
    }

    pub fn font_size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        self.update_metrics();
        self
    }

    pub fn line_height(mut self, line_height: LineHeightValue) -> Self {
        self.line_height = line_height;
        self.update_metrics();
        self
    }

    pub fn metadata(mut self, metadata: usize) -> Self {
        self.metadata = metadata;
        self
    }

    pub fn metrics_opt(&self) -> Option<Metrics> {
        self.metrics
    }

    /// Same font (family/weight/style/stretch) → can share one shaping run.
    pub fn compatible(&self, other: &Self) -> bool {
        self.family == other.family
            && self.weight == other.weight
            && self.style == other.style
            && self.stretch == other.stretch
    }

    pub(crate) fn gpui_font(&self) -> gpui::Font {
        let mut f = gpui::font(self.family.resolve());
        f.weight = gpui::FontWeight(self.weight.0 as f32);
        f.style = match self.style {
            Style::Normal => gpui::FontStyle::Normal,
            Style::Italic => gpui::FontStyle::Italic,
            Style::Oblique => gpui::FontStyle::Oblique,
        };
        f
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AttrsList {
    defaults: Attrs<'static>,
    /// Non-overlapping, sorted by start.
    spans: Vec<(Range<usize>, Attrs<'static>)>,
}

impl AttrsList {
    pub fn new(defaults: Attrs) -> Self {
        Self {
            defaults: defaults.into_static(),
            spans: Vec::new(),
        }
    }

    pub fn defaults(&self) -> Attrs<'_> {
        self.defaults.clone()
    }

    pub fn clear_spans(&mut self) {
        self.spans.clear();
    }

    pub fn spans(&self) -> &[(Range<usize>, Attrs<'static>)] {
        &self.spans
    }

    pub fn add_span(&mut self, range: Range<usize>, attrs: Attrs) {
        if range.is_empty() {
            return;
        }
        let mut out = Vec::with_capacity(self.spans.len() + 2);
        for (r, a) in self.spans.drain(..) {
            if r.end <= range.start || r.start >= range.end {
                out.push((r, a));
                continue;
            }
            if r.start < range.start {
                out.push((r.start..range.start, a.clone()));
            }
            if r.end > range.end {
                out.push((range.end..r.end, a));
            }
        }
        out.push((range, attrs.into_static()));
        out.sort_by_key(|(r, _)| r.start);
        self.spans = out;
    }

    pub fn get_span(&self, index: usize) -> Attrs<'_> {
        self.spans
            .iter()
            .find(|(r, _)| r.contains(&index))
            .map(|(_, a)| a.clone())
            .unwrap_or_else(|| self.defaults.clone())
    }

    /// Split at `index`: `self` keeps `..index`, the result holds `index..` re-based to 0.
    pub fn split_off(&mut self, index: usize) -> Self {
        let mut tail = Vec::new();
        let mut head = Vec::new();
        for (r, a) in self.spans.drain(..) {
            if r.end <= index {
                head.push((r, a));
            } else if r.start >= index {
                tail.push((r.start - index..r.end - index, a));
            } else {
                head.push((r.start..index, a.clone()));
                tail.push((0..r.end - index, a));
            }
        }
        self.spans = head;
        Self {
            defaults: self.defaults.clone(),
            spans: tail,
        }
    }
}
