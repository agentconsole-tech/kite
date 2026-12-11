//! Lapce `focus_text` (focus_text.rs): text whose fuzzy-matched characters (byte indices, e.g.
//! from nucleo) are drawn in `focus_color` and bold; when too narrow it ends with "..." (Lapce's
//! three dots, not "…").

use gpui::{
    FontWeight, HighlightStyle, Hsla, IntoElement, SharedString, StyledText,
    TextOverflow, div, prelude::*,
};

/// Highlight ranges for the characters starting at `focus_indices` (byte offsets). Indices that
/// don't start a character are skipped, like Lapce.
pub fn focus_highlights(
    text: &str,
    focus_indices: &[usize],
    focus_color: Hsla,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let style = HighlightStyle {
        color: Some(focus_color),
        font_weight: Some(FontWeight::BOLD),
        ..Default::default()
    };
    let mut out: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    for &i in focus_indices {
        let Some(c) = text.get(i..).and_then(|s| s.chars().next()) else {
            continue;
        };
        if !text.is_char_boundary(i) {
            continue;
        }
        let r = i..i + c.len_utf8();
        match out.last_mut() {
            Some((prev, _)) if prev.end == r.start => prev.end = r.end, // merge adjacent
            _ => out.push((r, style)),
        }
    }
    out
}

pub fn focus_text(
    text: impl Into<SharedString>,
    focus_indices: &[usize],
    focus_color: Hsla,
) -> impl IntoElement {
    let text: SharedString = text.into();
    let highlights = focus_highlights(&text, focus_indices, focus_color);
    div()
        .min_w_0()
        // overflow_hidden makes a flex item shrinkable to 0 height in an overflowing column; keep
        // the line height like Floem's focus_text (found at ui.scale 1.5 in the storybook)
        .flex_shrink_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_overflow(TextOverflow::Truncate("...".into()))
        .child(StyledText::new(text).with_highlights(highlights))
}
