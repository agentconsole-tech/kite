//! Drop-in replacement for `floem_renderer::text::TextLayout`, backed by GPUI shaping.
//!
//! The *data model* (BufferLine → LayoutLine → LayoutGlyph{start,end,x,w}) and the algorithms
//! that read it (`LayoutRunIter`, `hit_position`, `hit_point`/`hit`, `line_col_position`, `size`)
//! are copied from Floem `renderer/src/text/layout.rs` and cosmic-text 0.14 `Buffer::hit`, so the
//! editor engine (`visual_line.rs`) sees identical behavior.
//!
//! What changes is how glyphs are produced:
//! 1. Shape with GPUI (`shaper::layout_line`) per run of equal font size (GPUI shapes a line at
//!    one size; Floem allowed per-span sizes, used by inlay hints / error lens).
//! 2. Tabs: shaped as spaces, then widened to the next tab stop, exactly like cosmic-text
//!    (`shape.rs` "Adjust for tabs"). A tab and a space are both 1 byte, so offsets are unchanged.
//! 3. Words + wrapping: cosmic-text's word segmentation (unicode line breaks, each trailing
//!    whitespace char is its own *blank* word) and its LTR wrap algorithm, ported verbatim.
//!
//! Known difference: RTL/bidi is laid out left-to-right (gap G10).

use std::ops::Range;

use kurbo::{Point, Size};
use unicode_segmentation::UnicodeSegmentation;

use super::{
    attrs::{Attrs, AttrsList, Color, Metrics},
    shaper,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Wrap {
    None,
    Glyph,
    Word,
    #[default]
    WordOrGlyph,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center,
    Justified,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Affinity {
    #[default]
    Before,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Cursor {
    pub line: usize,
    pub index: usize,
    pub affinity: Affinity,
}

impl Cursor {
    pub fn new(line: usize, index: usize) -> Self {
        Self {
            line,
            index,
            affinity: Affinity::After,
        }
    }
    pub fn new_with_affinity(line: usize, index: usize, affinity: Affinity) -> Self {
        Self {
            line,
            index,
            affinity,
        }
    }
}

/// A laid-out glyph. Same public fields Floem/cosmic expose that Lapce reads
/// (`start`, `end`, `x`, `y`, `w`, `font_size`, `color_opt`, `metadata`), plus what GPUI needs to paint.
#[derive(Clone, Debug)]
pub struct LayoutGlyph {
    /// Byte start of the cluster in the BufferLine text.
    pub start: usize,
    /// Byte end of the cluster in the BufferLine text.
    pub end: usize,
    pub font_size: f32,
    pub line_height_opt: Option<f32>,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub color_opt: Option<Color>,
    pub metadata: usize,
    pub font_id: gpui::FontId,
    pub glyph_id: gpui::GlyphId,
    pub is_emoji: bool,
}

#[derive(Clone, Debug, Default)]
pub struct LayoutLine {
    pub w: f32,
    pub max_ascent: f32,
    pub max_descent: f32,
    pub line_height_opt: Option<f32>,
    pub glyphs: Vec<LayoutGlyph>,
}

/// Glyph before line layout: advance known, x not yet assigned.
#[derive(Clone, Debug)]
struct ShapeGlyph {
    start: usize,
    end: usize,
    advance: f32,
    font_size: f32,
    line_height_opt: Option<f32>,
    ascent: f32,
    descent: f32,
    color_opt: Option<Color>,
    metadata: usize,
    font_id: gpui::FontId,
    glyph_id: gpui::GlyphId,
    is_emoji: bool,
}

#[derive(Clone, Debug)]
struct ShapeWord {
    blank: bool,
    glyphs: Vec<ShapeGlyph>,
}

impl ShapeWord {
    fn width(&self) -> f32 {
        self.glyphs.iter().map(|g| g.advance).sum()
    }
}

#[derive(Clone, Debug)]
pub struct BufferLine {
    text: String,
    attrs_list: AttrsList,
    align: Option<Align>,
    words: Option<Vec<ShapeWord>>,
    layout: Option<Vec<LayoutLine>>,
}

impl BufferLine {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn attrs_list(&self) -> &AttrsList {
        &self.attrs_list
    }
    pub fn align(&self) -> Option<Align> {
        self.align
    }
    pub fn layout_opt(&self) -> Option<&Vec<LayoutLine>> {
        self.layout.as_ref()
    }
}

#[derive(Debug)]
pub struct LayoutRun<'a> {
    pub line_i: usize,
    pub text: &'a str,
    pub rtl: bool,
    pub glyphs: &'a [LayoutGlyph],
    pub max_ascent: f32,
    pub max_descent: f32,
    /// Baseline y.
    pub line_y: f32,
    pub line_top: f32,
    pub line_height: f32,
    pub line_w: f32,
}

impl LayoutRun<'_> {
    pub fn cursor_from_glyph_right(&self, glyph: &LayoutGlyph) -> Cursor {
        Cursor::new_with_affinity(self.line_i, glyph.end, Affinity::Before)
    }
}

pub struct LayoutRunIter<'b> {
    text_layout: &'b TextLayout,
    line_i: usize,
    layout_i: usize,
    total_height: f32,
    line_top: f32,
}

impl<'b> Iterator for LayoutRunIter<'b> {
    type Item = LayoutRun<'b>;

    // Verbatim from Floem (scroll is always 0 there for editor layouts).
    fn next(&mut self) -> Option<Self::Item> {
        while let Some(line) = self.text_layout.lines.get(self.line_i) {
            let layout = line.layout_opt()?;
            while let Some(layout_line) = layout.get(self.layout_i) {
                self.layout_i += 1;

                let line_height = layout_line
                    .line_height_opt
                    .unwrap_or(self.text_layout.metrics.line_height);
                self.total_height += line_height;

                let line_top = self.line_top;
                let glyph_height = layout_line.max_ascent + layout_line.max_descent;
                let centering_offset = (line_height - glyph_height) / 2.0;
                let line_y = line_top + centering_offset + layout_line.max_ascent;
                if let Some(height) = self.text_layout.height_opt {
                    if line_y > height {
                        return None;
                    }
                }
                self.line_top += line_height;
                if line_y < 0.0 {
                    continue;
                }

                return Some(LayoutRun {
                    line_i: self.line_i,
                    text: line.text(),
                    rtl: false,
                    glyphs: &layout_line.glyphs,
                    max_ascent: layout_line.max_ascent,
                    max_descent: layout_line.max_descent,
                    line_y,
                    line_top,
                    line_height,
                    line_w: layout_line.w,
                });
            }
            self.line_i += 1;
            self.layout_i = 0;
        }
        None
    }
}

pub struct HitPosition {
    pub line: usize,
    pub point: Point,
    pub glyph_ascent: f64,
    pub glyph_descent: f64,
}

pub struct HitPoint {
    pub line: usize,
    pub index: usize,
    pub is_inside: bool,
}

#[derive(Clone, Debug)]
pub struct TextLayout {
    lines: Vec<BufferLine>,
    lines_range: Vec<Range<usize>>,
    width_opt: Option<f32>,
    height_opt: Option<f32>,
    wrap: Wrap,
    tab_width: u16,
    /// Buffer default metrics (cosmic `Buffer::new_empty(Metrics::new(16.0, 16.0))`).
    metrics: Metrics,
}

impl Default for TextLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl TextLayout {
    pub fn new() -> Self {
        Self {
            lines: Vec::new(),
            lines_range: Vec::new(),
            width_opt: None,
            height_opt: None,
            wrap: Wrap::WordOrGlyph,
            tab_width: 8,
            metrics: Metrics {
                font_size: 16.0,
                line_height: 16.0,
            },
        }
    }

    pub fn new_with_text(
        text: &str,
        attrs_list: AttrsList,
        align: Option<Align>,
    ) -> Self {
        let mut layout = Self::new();
        layout.set_text(text, attrs_list, align);
        layout
    }

    pub fn set_text(
        &mut self,
        text: &str,
        attrs_list: AttrsList,
        align: Option<Align>,
    ) {
        self.lines.clear();
        self.lines_range.clear();
        let mut attrs_list = attrs_list;
        for (range, ending_len) in line_iter(text) {
            self.lines_range.push(range.clone());
            let line_text = &text[range];
            let new_attrs = attrs_list.split_off(line_text.len() + ending_len);
            self.lines.push(BufferLine {
                text: line_text.to_string(),
                attrs_list: attrs_list.clone(),
                align,
                words: None,
                layout: None,
            });
            attrs_list = new_attrs;
        }
        if self.lines.is_empty() {
            self.lines.push(BufferLine {
                text: String::new(),
                attrs_list,
                align,
                words: None,
                layout: None,
            });
            self.lines_range.push(0..0);
        }
        self.relayout(true);
    }

    pub fn set_wrap(&mut self, wrap: Wrap) {
        if self.wrap != wrap {
            self.wrap = wrap;
            self.relayout(false);
        }
    }

    pub fn set_tab_width(&mut self, tab_width: usize) {
        let tab_width = tab_width.max(1) as u16;
        if self.tab_width != tab_width {
            self.tab_width = tab_width;
            self.relayout(true);
        }
    }

    pub fn set_size(&mut self, width: f32, height: f32) {
        let changed = self.width_opt != Some(width);
        self.width_opt = Some(width);
        self.height_opt = Some(height);
        if changed {
            self.relayout(false);
        }
    }

    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    pub fn lines(&self) -> &[BufferLine] {
        &self.lines
    }

    pub fn lines_range(&self) -> &[Range<usize>] {
        &self.lines_range
    }

    pub fn layout_runs(&self) -> LayoutRunIter<'_> {
        LayoutRunIter {
            text_layout: self,
            line_i: 0,
            layout_i: 0,
            total_height: 0.0,
            line_top: 0.0,
        }
    }

    fn relayout(&mut self, reshape: bool) {
        let (wrap, width, tab_width, metrics) =
            (self.wrap, self.width_opt, self.tab_width, self.metrics);
        for line in &mut self.lines {
            if reshape || line.words.is_none() {
                line.words = Some(shape_line(
                    &line.text,
                    &line.attrs_list,
                    tab_width,
                    metrics,
                ));
            }
            let words = line.words.as_ref().unwrap();
            line.layout = Some(layout_words(
                words,
                width,
                wrap,
                line.align,
                line.attrs_list.defaults().metrics_opt(),
            ));
        }
    }

    // ---- Below: verbatim ports of Floem's query functions -------------------------------

    pub fn hit_position(&self, idx: usize) -> HitPosition {
        let mut last_line = 0;
        let mut last_end: usize = 0;
        let mut offset = 0;
        let mut last_glyph_width = 0.0;
        let mut last_position = HitPosition {
            line: 0,
            point: Point::ZERO,
            glyph_ascent: 0.0,
            glyph_descent: 0.0,
        };
        for (line, run) in self.layout_runs().enumerate() {
            if run.line_i > last_line {
                last_line = run.line_i;
                offset += last_end + 1;
            }
            for glyph in run.glyphs {
                if glyph.start + offset > idx {
                    last_position.point.x += last_glyph_width as f64;
                    return last_position;
                }
                last_end = glyph.end;
                last_glyph_width = glyph.w;
                last_position = HitPosition {
                    line,
                    point: Point::new(glyph.x as f64, run.line_y as f64),
                    glyph_ascent: run.max_ascent as f64,
                    glyph_descent: run.max_descent as f64,
                };
                if (glyph.start + offset..glyph.end + offset).contains(&idx) {
                    return last_position;
                }
            }
        }

        if idx > 0 {
            last_position.point.x += last_glyph_width as f64;
            return last_position;
        }

        HitPosition {
            line: 0,
            point: Point::ZERO,
            glyph_ascent: 0.0,
            glyph_descent: 0.0,
        }
    }

    pub fn hit_point(&self, point: Point) -> HitPoint {
        if let Some(cursor) = self.hit(point.x as f32, point.y as f32) {
            let size = self.size();
            let is_inside = point.x <= size.width && point.y <= size.height;
            HitPoint {
                line: cursor.line,
                index: cursor.index,
                is_inside,
            }
        } else {
            HitPoint {
                line: 0,
                index: 0,
                is_inside: false,
            }
        }
    }

    /// cosmic-text 0.14 `Buffer::hit`, LTR branch.
    pub fn hit(&self, x: f32, y: f32) -> Option<Cursor> {
        let mut new_cursor_opt = None;
        let mut runs = self.layout_runs().peekable();
        let mut first_run = true;
        while let Some(run) = runs.next() {
            let line_top = run.line_top;
            let line_height = run.line_height;

            if first_run && y < line_top {
                first_run = false;
                new_cursor_opt = Some(Cursor::new(run.line_i, 0));
            } else if y >= line_top && y < line_top + line_height {
                let mut new_cursor_glyph = run.glyphs.len();
                let mut new_cursor_char = 0;
                let mut new_cursor_affinity = Affinity::After;
                let mut first_glyph = true;

                'hit: for (glyph_i, glyph) in run.glyphs.iter().enumerate() {
                    if first_glyph {
                        first_glyph = false;
                        if x < 0.0 {
                            new_cursor_glyph = 0;
                            new_cursor_char = 0;
                        }
                    }
                    if x >= glyph.x && x <= glyph.x + glyph.w {
                        new_cursor_glyph = glyph_i;

                        let cluster = &run.text[glyph.start..glyph.end];
                        let total = cluster.grapheme_indices(true).count();
                        let mut egc_x = glyph.x;
                        let egc_w = glyph.w / (total as f32);
                        for (egc_i, egc) in cluster.grapheme_indices(true) {
                            if x >= egc_x && x <= egc_x + egc_w {
                                new_cursor_char = egc_i;
                                let right_half = x >= egc_x + egc_w / 2.0;
                                if right_half {
                                    new_cursor_char += egc.len();
                                    new_cursor_affinity = Affinity::Before;
                                }
                                break 'hit;
                            }
                            egc_x += egc_w;
                        }

                        let right_half = x >= glyph.x + glyph.w / 2.0;
                        if right_half {
                            new_cursor_char = cluster.len();
                            new_cursor_affinity = Affinity::Before;
                        }
                        break 'hit;
                    }
                }

                let mut new_cursor = Cursor::new(run.line_i, 0);
                match run.glyphs.get(new_cursor_glyph) {
                    Some(glyph) => {
                        new_cursor.index = glyph.start + new_cursor_char;
                        new_cursor.affinity = new_cursor_affinity;
                    }
                    None => {
                        if let Some(glyph) = run.glyphs.last() {
                            new_cursor.index = glyph.end;
                            new_cursor.affinity = Affinity::Before;
                        }
                    }
                }
                new_cursor_opt = Some(new_cursor);
                break;
            } else if runs.peek().is_none() && y > run.line_y {
                let mut new_cursor = Cursor::new(run.line_i, 0);
                if let Some(glyph) = run.glyphs.last() {
                    new_cursor = run.cursor_from_glyph_right(glyph);
                }
                new_cursor_opt = Some(new_cursor);
            }
        }
        new_cursor_opt
    }

    pub fn line_col_position(&self, line: usize, col: usize) -> HitPosition {
        let mut last_glyph: Option<&LayoutGlyph> = None;
        let mut last_line = 0;
        let mut last_line_y = 0.0;
        let mut last_glyph_ascent = 0.0;
        let mut last_glyph_descent = 0.0;
        for (current_line, run) in self.layout_runs().enumerate() {
            for glyph in run.glyphs {
                match run.line_i.cmp(&line) {
                    std::cmp::Ordering::Equal => {
                        if glyph.start > col {
                            return HitPosition {
                                line: last_line,
                                point: Point::new(
                                    last_glyph
                                        .map(|g| (g.x + g.w) as f64)
                                        .unwrap_or(0.0),
                                    last_line_y as f64,
                                ),
                                glyph_ascent: last_glyph_ascent as f64,
                                glyph_descent: last_glyph_descent as f64,
                            };
                        }
                        if (glyph.start..glyph.end).contains(&col) {
                            return HitPosition {
                                line: current_line,
                                point: Point::new(glyph.x as f64, run.line_y as f64),
                                glyph_ascent: run.max_ascent as f64,
                                glyph_descent: run.max_descent as f64,
                            };
                        }
                    }
                    std::cmp::Ordering::Greater => {
                        return HitPosition {
                            line: last_line,
                            point: Point::new(
                                last_glyph
                                    .map(|g| (g.x + g.w) as f64)
                                    .unwrap_or(0.0),
                                last_line_y as f64,
                            ),
                            glyph_ascent: last_glyph_ascent as f64,
                            glyph_descent: last_glyph_descent as f64,
                        };
                    }
                    std::cmp::Ordering::Less => {}
                };
                last_glyph = Some(glyph);
            }
            last_line = current_line;
            last_line_y = run.line_y;
            last_glyph_ascent = run.max_ascent;
            last_glyph_descent = run.max_descent;
        }

        HitPosition {
            line: last_line,
            point: Point::new(
                last_glyph.map(|g| (g.x + g.w) as f64).unwrap_or(0.0),
                last_line_y as f64,
            ),
            glyph_ascent: last_glyph_ascent as f64,
            glyph_descent: last_glyph_descent as f64,
        }
    }

    pub fn size(&self) -> Size {
        self.layout_runs()
            .fold(Size::new(0.0, 0.0), |mut size, run| {
                let new_width = run.line_w as f64;
                if new_width > size.width {
                    size.width = new_width;
                }
                size.height += run.line_height as f64;
                size
            })
    }
}

/// cosmic-text `LineIter`: yields (line range without ending, ending length).
fn line_iter(s: &str) -> Vec<(Range<usize>, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    let end = s.len();
    while start < end {
        match s[start..].find(['\r', '\n']) {
            Some(i) => {
                let line_end = start + i;
                let after = &s[line_end..];
                let ending =
                    if after.starts_with("\r\n") || after.starts_with("\n\r") {
                        2
                    } else {
                        1
                    };
                out.push((start..line_end, ending));
                start = line_end + ending;
            }
            None => {
                out.push((start..end, 0));
                start = end;
            }
        }
    }
    out
}

/// Effective attribute segments covering `0..len` (defaults fill the gaps).
fn segments(len: usize, attrs: &AttrsList) -> Vec<(Range<usize>, Attrs<'_>)> {
    let mut out = Vec::new();
    let mut pos = 0;
    for (r, a) in attrs.spans() {
        let (s, e) = (r.start.min(len), r.end.min(len));
        if s >= e {
            continue;
        }
        if pos < s {
            out.push((pos..s, attrs.defaults()));
        }
        out.push((s..e, a.clone()));
        pos = e;
    }
    if pos < len {
        out.push((pos..len, attrs.defaults()));
    }
    out
}

fn shape_line(
    text: &str,
    attrs: &AttrsList,
    tab_width: u16,
    metrics: Metrics,
) -> Vec<ShapeWord> {
    let segs = segments(text.len(), attrs);
    let font_size_of =
        |a: &Attrs| a.metrics_opt().map_or(metrics.font_size, |m| m.font_size);

    // 1. shape per group of equal font size
    let mut glyphs: Vec<ShapeGlyph> = Vec::new();
    let mut i = 0;
    while i < segs.len() {
        let size = font_size_of(&segs[i].1);
        let mut j = i;
        while j + 1 < segs.len() && font_size_of(&segs[j + 1].1) == size {
            j += 1;
        }
        let group = segs[i].0.start..segs[j].0.end;
        let group_text = text[group.clone()].replace('\t', " ");
        let runs: Vec<gpui::TextRun> = segs[i..=j]
            .iter()
            .map(|(r, a)| gpui::TextRun {
                len: r.len(),
                font: a.gpui_font(),
                color: a.color.unwrap_or(gpui::black()),
                background_color: None,
                underline: None,
                strikethrough: None,
            })
            .collect();
        let layout = shaper::layout_line(&group_text, size, &runs);

        let mut group_glyphs: Vec<(f32, ShapeGlyph)> = Vec::new();
        for run in &layout.runs {
            let (ascent, descent) = shaper::ascent_descent(run.font_id, size);
            for g in &run.glyphs {
                let start = group.start + g.index;
                let attrs = &segs[i..=j]
                    .iter()
                    .find(|(r, _)| r.contains(&start))
                    .unwrap_or(&segs[i])
                    .1;
                group_glyphs.push((
                    f32::from(g.position.x),
                    ShapeGlyph {
                        start,
                        end: start, // fixed below
                        advance: 0.0,
                        font_size: size,
                        line_height_opt: attrs.metrics_opt().map(|m| m.line_height),
                        ascent,
                        descent,
                        color_opt: attrs.color,
                        metadata: attrs.metadata,
                        font_id: run.font_id,
                        glyph_id: g.id,
                        is_emoji: g.is_emoji,
                    },
                ));
            }
        }
        group_glyphs
            .sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.start.cmp(&b.1.start)));
        let width = f32::from(layout.width);
        for k in 0..group_glyphs.len() {
            let next_x = group_glyphs.get(k + 1).map_or(width, |n| n.0);
            group_glyphs[k].1.advance = next_x - group_glyphs[k].0;
            let start = group_glyphs[k].1.start;
            group_glyphs[k].1.end = group_glyphs[k + 1..]
                .iter()
                .map(|n| n.1.start)
                .find(|&s| s > start)
                .unwrap_or(group.end);
        }
        glyphs.extend(group_glyphs.into_iter().map(|(_, g)| g));
        i = j + 1;
    }

    // 2. tabs → next tab stop (cosmic-text "Adjust for tabs")
    let mut x = 0.0;
    for g in &mut glyphs {
        if text.get(g.start..g.end) == Some("\t") {
            let tab_x_advance = tab_width as f32 * g.advance;
            if tab_x_advance > 0.0 {
                let tab_stop = ((x / tab_x_advance).floor() + 1.0) * tab_x_advance;
                g.advance = tab_stop - x;
            }
        }
        x += g.advance;
    }

    // 3. words (cosmic-text ShapeSpan::build word segmentation)
    let mut words = Vec::new();
    let mut gi = 0;
    let mut take = |range: Range<usize>, blank: bool, words: &mut Vec<ShapeWord>| {
        let mut wg = Vec::new();
        while gi < glyphs.len() && glyphs[gi].start < range.end {
            if glyphs[gi].start >= range.start {
                wg.push(glyphs[gi].clone());
            }
            gi += 1;
        }
        words.push(ShapeWord { blank, glyphs: wg });
    };
    let mut start_word = 0;
    for (end_lb, _) in unicode_linebreak::linebreaks(text) {
        let mut start_lb = end_lb;
        for (i, c) in text[start_word..end_lb].char_indices().rev() {
            if c.is_whitespace() {
                start_lb = start_word + i;
            } else {
                break;
            }
        }
        if start_word < start_lb {
            take(start_word..start_lb, false, &mut words);
        }
        if start_lb < end_lb {
            for (i, c) in text[start_lb..end_lb].char_indices() {
                let s = start_lb + i;
                take(s..s + c.len_utf8(), true, &mut words);
            }
        }
        start_word = end_lb;
    }
    words
}

#[derive(Default)]
struct VisualLine {
    /// ((start_word, start_glyph), (end_word, end_glyph))
    ranges: Vec<((usize, usize), (usize, usize))>,
    w: f32,
}

/// cosmic-text 0.14 `ShapeLine::layout_to_buffer`, congruent (LTR) branch, single span.
fn layout_words(
    words: &[ShapeWord],
    width_opt: Option<f32>,
    wrap: Wrap,
    align: Option<Align>,
    default_metrics: Option<Metrics>,
) -> Vec<LayoutLine> {
    let limit = width_opt.unwrap_or(f32::INFINITY);
    let mut visual_lines: Vec<VisualLine> = Vec::new();
    let mut cur = VisualLine::default();

    fn add(
        vl: &mut VisualLine,
        start: (usize, usize),
        end: (usize, usize),
        width: f32,
    ) {
        if end == start {
            return;
        }
        vl.ranges.push((start, end));
        vl.w += width;
    }

    if wrap == Wrap::None {
        let w = words.iter().map(|w| w.width()).sum();
        add(&mut cur, (0, 0), (words.len(), 0), w);
    } else {
        let mut word_range_width = 0.;
        let mut width_before_last_blank = 0.;
        let mut fitting_start = (0, 0);
        for (i, word) in words.iter().enumerate() {
            let word_width = word.width();
            if cur.w + (word_range_width + word_width) <= limit
                || (word.blank && (cur.w + word_range_width) <= limit)
            {
                if word.blank {
                    width_before_last_blank = word_range_width;
                }
                word_range_width += word_width;
                continue;
            } else if wrap == Wrap::Glyph
                || (wrap == Wrap::WordOrGlyph && word_width > limit)
            {
                if word_range_width > 0.
                    && wrap == Wrap::WordOrGlyph
                    && word_width > limit
                {
                    add(&mut cur, fitting_start, (i, 0), word_range_width);
                    visual_lines.push(std::mem::take(&mut cur));
                    word_range_width = 0.;
                    fitting_start = (i, 0);
                }
                for (glyph_i, glyph) in word.glyphs.iter().enumerate() {
                    let glyph_width = glyph.advance;
                    if cur.w + (word_range_width + glyph_width) <= limit {
                        word_range_width += glyph_width;
                        continue;
                    } else {
                        add(&mut cur, fitting_start, (i, glyph_i), word_range_width);
                        visual_lines.push(std::mem::take(&mut cur));
                        word_range_width = glyph_width;
                        fitting_start = (i, glyph_i);
                    }
                }
            } else {
                // Wrap::Word, Wrap::WordOrGlyph
                if word_range_width > 0. {
                    let trailing_blank = i > 0 && words[i - 1].blank;
                    if trailing_blank {
                        add(
                            &mut cur,
                            fitting_start,
                            (i - 1, 0),
                            width_before_last_blank,
                        );
                    } else {
                        add(&mut cur, fitting_start, (i, 0), word_range_width);
                    }
                    visual_lines.push(std::mem::take(&mut cur));
                }
                if word.blank {
                    word_range_width = 0.;
                    fitting_start = (i + 1, 0);
                } else {
                    word_range_width = word_width;
                    fitting_start = (i, 0);
                }
            }
        }
        add(&mut cur, fitting_start, (words.len(), 0), word_range_width);
    }
    if !cur.ranges.is_empty() {
        visual_lines.push(cur);
    }

    let align = align.unwrap_or(Align::Left);
    let line_width = width_opt
        .unwrap_or_else(|| visual_lines.iter().fold(0.0, |m, v| v.w.max(m)));

    let mut out = Vec::with_capacity(visual_lines.len());
    for vl in &visual_lines {
        if vl.ranges.is_empty() {
            continue;
        }
        let mut x = match align {
            Align::Left | Align::Justified => 0.,
            Align::Right | Align::End => line_width - vl.w,
            Align::Center => (line_width - vl.w) / 2.0,
        };
        let mut glyphs = Vec::new();
        let (mut max_ascent, mut max_descent) = (0f32, 0f32);
        for &((sw, sg), (ew, eg)) in &vl.ranges {
            for i in sw..ew + usize::from(eg != 0) {
                let word = &words[i];
                let included = match (i == sw, i == ew) {
                    (false, false) => &word.glyphs[..],
                    (true, false) => &word.glyphs[sg..],
                    (false, true) => &word.glyphs[..eg],
                    (true, true) => &word.glyphs[sg..eg],
                };
                for g in included {
                    glyphs.push(LayoutGlyph {
                        start: g.start,
                        end: g.end,
                        font_size: g.font_size,
                        line_height_opt: g.line_height_opt,
                        x,
                        y: 0.0,
                        w: g.advance,
                        color_opt: g.color_opt,
                        metadata: g.metadata,
                        font_id: g.font_id,
                        glyph_id: g.glyph_id,
                        is_emoji: g.is_emoji,
                    });
                    x += g.advance;
                    max_ascent = max_ascent.max(g.ascent);
                    max_descent = max_descent.max(g.descent);
                }
            }
        }
        let line_height_opt = glyphs
            .iter()
            .filter_map(|g| g.line_height_opt)
            .fold(None, |m: Option<f32>, h| Some(m.map_or(h, |m| m.max(h))));
        out.push(LayoutLine {
            w: vl.w,
            max_ascent,
            max_descent,
            line_height_opt,
            glyphs,
        });
    }
    if out.is_empty() {
        out.push(LayoutLine {
            w: 0.0,
            max_ascent: 0.0,
            max_descent: 0.0,
            line_height_opt: default_metrics.map(|m| m.line_height),
            glyphs: Vec::new(),
        });
    }
    out
}
