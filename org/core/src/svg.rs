//! Diagrams drawn as SVG, in Rust. This replaced the vendored Excalidraw fork
//! for every read-only picture Kite shows: agent diagrams, Map builds, plan and
//! case previews, and the Map's kit icons.
//!
//! The input is the element model Kite already stores (Excalidraw's JSON:
//! `rectangle`, `ellipse`, `diamond`, `text`, `line`, `arrow`, `freedraw`,
//! `image`, `frame`), so old documents, Board-edited scenes and new ones all
//! draw the same way, and nothing has to be migrated. Shapes are drawn clean
//! (no hand-drawn roughness), which is what `org_core::diagram` and
//! `org_core::icons` emit anyway.
//!
//! [`render`](crate::svg::render) gives a whole `<svg>` document sized to its
//! content; [`fragment`](crate::svg::fragment) gives bare SVG elements for a
//! caller that composes its own `<svg>` (the Map). Every string from an element
//! is XML-escaped and every colour is checked, so agent-written text can't
//! inject markup. Output is deterministic: the same elements give the same bytes.

use serde_json::Value;
use std::fmt::Write as _;

/// Margin around the content in [`render`], in px.
pub const PADDING: f64 = 24.0;
/// The page colour behind a rendered diagram.
pub const BACKGROUND: &str = "#ffffff";

/// A whole SVG document for `elements`, sized to their bounds plus
/// [`PADDING`], on a white background. `files` is Excalidraw's `BinaryFiles`
/// map (`{fileId: {dataURL, …}}`) for image elements; pass `Value::Null` when
/// there are none. An empty scene gives a small blank page, never an error.
pub fn render(elements: &[Value], files: &Value) -> String {
    let live: Vec<&Value> = elements.iter().filter(|e| drawn(e)).collect();
    let (x0, y0, x1, y1) = bounds(&live).unwrap_or((0.0, 0.0, 200.0, 100.0));
    let (x, y) = (x0 - PADDING, y0 - PADDING);
    let (w, h) = (x1 - x0 + 2.0 * PADDING, y1 - y0 + 2.0 * PADDING);
    let mut out = String::with_capacity(256 + live.len() * 160);
    let _ = write!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{} {} {} {}" width="{}" height="{}">"#,
        n(x),
        n(y),
        n(w),
        n(h),
        n(w.ceil()),
        n(h.ceil())
    );
    let _ = write!(out, r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{BACKGROUND}"/>"#, n(x), n(y), n(w), n(h));
    draw_all(&mut out, &live, files);
    out.push_str("</svg>");
    out
}

/// The SVG elements for `elements` with no `<svg>` wrapper, in their own
/// coordinates, for a caller that places them in a larger drawing. Images
/// are not drawn (there is no files map here).
pub fn fragment(elements: &[Value]) -> String {
    let live: Vec<&Value> = elements.iter().filter(|e| drawn(e)).collect();
    let mut out = String::new();
    draw_all(&mut out, &live, &Value::Null);
    out
}

/// Every element in order, except arrow labels, which go last so no later
/// line crosses one.
fn draw_all(out: &mut String, live: &[&Value], files: &Value) {
    let lines = linear_ids(live);
    let is_label = |e: &Value| e["type"] == "text" && e["containerId"].as_str().is_some_and(|c| lines.contains(c));
    for el in live.iter().filter(|e| !is_label(e)) {
        element(out, el, files, &lines, BACKGROUND);
    }
    for el in live.iter().filter(|e| is_label(e)) {
        element(out, el, files, &lines, BACKGROUND);
    }
}

/// Ids of arrows and lines: a text bound to one of them is an arrow label,
/// drawn on a patch of page colour so the line doesn't cross it.
fn linear_ids<'a>(els: &[&'a Value]) -> std::collections::HashSet<&'a str> {
    els.iter()
        .filter(|e| matches!(e["type"].as_str(), Some("arrow" | "line")))
        .filter_map(|e| e["id"].as_str())
        .collect()
}

/// The bounding box `(min x, min y, max x, max y)` of the elements that are
/// drawn, or `None` when nothing is.
pub fn content_bounds(elements: &[Value]) -> Option<(f64, f64, f64, f64)> {
    let live: Vec<&Value> = elements.iter().filter(|e| drawn(e)).collect();
    bounds(&live)
}

fn drawn(el: &Value) -> bool {
    !el["isDeleted"].as_bool().unwrap_or(false) && el["type"].is_string()
}

fn f(el: &Value, key: &str) -> f64 {
    el[key].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0)
}

/// A number for SVG output: at most two decimals, no trailing zeros.
fn n(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r == r.trunc() {
        format!("{}", r as i64)
    } else {
        let s = format!("{r:.2}");
        s.trim_end_matches('0').to_string()
    }
}

fn points(el: &Value) -> Vec<[f64; 2]> {
    el["points"]
        .as_array()
        .map(|ps| {
            ps.iter()
                .filter_map(|p| Some([p.get(0)?.as_f64()?, p.get(1)?.as_f64()?]))
                .filter(|p| p[0].is_finite() && p[1].is_finite())
                .collect()
        })
        .unwrap_or_default()
}

fn bounds(els: &[&Value]) -> Option<(f64, f64, f64, f64)> {
    let mut b: Option<(f64, f64, f64, f64)> = None;
    let mut add = |x: f64, y: f64| {
        b = Some(match b {
            None => (x, y, x, y),
            Some((a, c, d, e)) => (a.min(x), c.min(y), d.max(x), e.max(y)),
        });
    };
    for el in els {
        let (x, y) = (f(el, "x"), f(el, "y"));
        match el["type"].as_str() {
            Some("line" | "arrow" | "freedraw") => {
                let ps = points(el);
                if ps.is_empty() {
                    add(x, y);
                }
                for p in ps {
                    add(x + p[0], y + p[1]);
                }
            }
            Some("frame" | "magicframe") => {
                // The frame's name sits above it.
                add(x, y - 22.0);
                add(x + f(el, "width"), y + f(el, "height"));
            }
            _ => {
                add(x, y);
                add(x + f(el, "width"), y + f(el, "height"));
            }
        }
    }
    b
}

/// XML-escape text and attribute values.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if (c as u32) < 0x20 && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// A colour from an element, or `none`. Only `#hex`, `transparent` and plain
/// colour names / `rgb()`-style values made of safe characters pass.
fn color(v: &Value) -> String {
    let s = v.as_str().unwrap_or("").trim();
    if s.is_empty() || s == "transparent" {
        return "none".into();
    }
    let safe = s.len() <= 40
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '(' | ')' | ',' | '.' | ' ' | '%'));
    if safe {
        s.to_string()
    } else {
        "none".into()
    }
}

/// Stroke attributes shared by every shape: colour, width, dash, opacity.
fn stroke_attrs(el: &Value) -> String {
    let width = el["strokeWidth"].as_f64().unwrap_or(1.0).clamp(0.0, 32.0);
    let mut s = format!(r#" stroke="{}" stroke-width="{}""#, color(&el["strokeColor"]), n(width));
    match el["strokeStyle"].as_str() {
        Some("dashed") => {
            let _ = write!(s, r#" stroke-dasharray="{} {}""#, n(8.0), n(8.0 + width));
        }
        Some("dotted") => {
            let _ = write!(s, r#" stroke-dasharray="{} {}" stroke-linecap="round""#, n(1.5), n(6.0 + width));
        }
        _ => {}
    }
    s
}

/// `opacity` and `transform` for an element rotated about its centre.
fn group_attrs(el: &Value, cx: f64, cy: f64) -> String {
    let mut s = String::new();
    let opacity = el["opacity"].as_f64().unwrap_or(100.0).clamp(0.0, 100.0);
    if opacity < 100.0 {
        let _ = write!(s, r#" opacity="{}""#, n(opacity / 100.0));
    }
    let angle = f(el, "angle");
    if angle.abs() > 1e-6 {
        let _ = write!(s, r#" transform="rotate({} {} {})""#, n(angle.to_degrees()), n(cx), n(cy));
    }
    s
}

/// Excalidraw's corner radius: adaptive (type 3) is 32 px, or a quarter of
/// the short side for small shapes; proportional (type 2) is always a quarter.
fn radius(el: &Value, w: f64, h: f64) -> f64 {
    let short = w.abs().min(h.abs());
    match el["roundness"]["type"].as_i64() {
        Some(3) => {
            if short <= 128.0 {
                short * 0.25
            } else {
                32.0
            }
        }
        Some(2) => short * 0.25,
        _ => 0.0,
    }
}

fn font_family(el: &Value) -> &'static str {
    match el["fontFamily"].as_i64() {
        Some(3) => "Menlo, Consolas, monospace",
        _ => "Helvetica, Arial, sans-serif",
    }
}

fn element(out: &mut String, el: &Value, files: &Value, lines: &std::collections::HashSet<&str>, page: &str) {
    let (x, y, w, h) = (f(el, "x"), f(el, "y"), f(el, "width"), f(el, "height"));
    let fill = color(&el["backgroundColor"]);
    match el["type"].as_str().unwrap_or("") {
        "rectangle" => {
            let r = radius(el, w, h);
            let _ = write!(
                out,
                r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{fill}"{}{}/>"#,
                n(x),
                n(y),
                n(w.abs()),
                n(h.abs()),
                n(r),
                stroke_attrs(el),
                group_attrs(el, x + w / 2.0, y + h / 2.0)
            );
        }
        "ellipse" => {
            let _ = write!(
                out,
                r#"<ellipse cx="{}" cy="{}" rx="{}" ry="{}" fill="{fill}"{}{}/>"#,
                n(x + w / 2.0),
                n(y + h / 2.0),
                n(w.abs() / 2.0),
                n(h.abs() / 2.0),
                stroke_attrs(el),
                group_attrs(el, x + w / 2.0, y + h / 2.0)
            );
        }
        "diamond" => {
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            let _ = write!(
                out,
                r#"<polygon points="{},{} {},{} {},{} {},{}" stroke-linejoin="round" fill="{fill}"{}{}/>"#,
                n(cx),
                n(y),
                n(x + w),
                n(cy),
                n(cx),
                n(y + h),
                n(x),
                n(cy),
                stroke_attrs(el),
                group_attrs(el, cx, cy)
            );
        }
        "frame" | "magicframe" => {
            let name = el["name"].as_str().unwrap_or("Frame");
            let _ = write!(
                out,
                r##"<g{}><rect x="{}" y="{}" width="{}" height="{}" rx="8" fill="none" stroke="#bbbbbb" stroke-width="1"/><text x="{}" y="{}" font-family="Helvetica, Arial, sans-serif" font-size="14" fill="#868e96">{}</text></g>"##,
                group_attrs(el, x + w / 2.0, y + h / 2.0),
                n(x),
                n(y),
                n(w),
                n(h),
                n(x),
                n(y - 8.0),
                esc(name)
            );
        }
        "text" => {
            let on_line = el["containerId"].as_str().is_some_and(|c| lines.contains(c));
            if on_line && w > 0.0 && h > 0.0 {
                let _ = write!(
                    out,
                    r#"<rect x="{}" y="{}" width="{}" height="{}" rx="3" fill="{page}"/>"#,
                    n(x - 4.0),
                    n(y - 1.0),
                    n(w + 8.0),
                    n(h + 2.0)
                );
            }
            text(out, el, x, y, w, h)
        }
        "line" | "arrow" | "freedraw" => linear(out, el, x, y, &fill),
        "image" => {
            let file = el["fileId"].as_str().and_then(|id| files.get(id));
            let Some(url) = file.and_then(|f| f["dataURL"].as_str()) else {
                // A missing image keeps its place as a dashed box.
                let _ = write!(
                    out,
                    r##"<rect x="{}" y="{}" width="{}" height="{}" fill="#f1f3f5" stroke="#ced4da" stroke-dasharray="6 6"/>"##,
                    n(x),
                    n(y),
                    n(w.abs()),
                    n(h.abs())
                );
                return;
            };
            if !url.starts_with("data:image/") || url.starts_with("data:image/svg") {
                return;
            }
            let _ = write!(
                out,
                r#"<image href="{}" x="{}" y="{}" width="{}" height="{}" preserveAspectRatio="none"{}/>"#,
                esc(url),
                n(x),
                n(y),
                n(w.abs()),
                n(h.abs()),
                group_attrs(el, x + w / 2.0, y + h / 2.0)
            );
        }
        _ => {}
    }
}

/// Text as one `<text>` with a `<tspan>` per line, aligned like Excalidraw:
/// the box (`x`, `y`, `width`) is the text's own, so left / centre / right
/// pick the anchor and each line sits on its baseline inside its line box.
fn text(out: &mut String, el: &Value, x: f64, y: f64, w: f64, h: f64) {
    let raw = el["text"].as_str().unwrap_or("");
    if raw.is_empty() {
        return;
    }
    let size = el["fontSize"].as_f64().unwrap_or(16.0).clamp(1.0, 400.0);
    let line_h = size * el["lineHeight"].as_f64().unwrap_or(1.25).clamp(0.5, 4.0);
    let (anchor, ax) = match el["textAlign"].as_str() {
        Some("center") => ("middle", x + w / 2.0),
        Some("right") => ("end", x + w),
        _ => ("start", x),
    };
    // Baseline: the line box's top, half the leading, then the ascent (~0.8 em).
    let first = y + (line_h - size) / 2.0 + size * 0.8;
    let _ = write!(
        out,
        r#"<text x="{}" font-family="{}" font-size="{}" fill="{}" text-anchor="{anchor}"{}>"#,
        n(ax),
        font_family(el),
        n(size),
        color(&el["strokeColor"]),
        group_attrs(el, x + w / 2.0, y + h / 2.0)
    );
    for (i, line) in raw.lines().enumerate() {
        let _ = write!(out, r#"<tspan x="{}" y="{}">{}</tspan>"#, n(ax), n(first + i as f64 * line_h), esc(line));
    }
    out.push_str("</text>");
}

/// Lines, arrows and freehand strokes: a polyline through `points` (relative
/// to `x`, `y`), filled when it is closed and has a background, with arrowheads.
fn linear(out: &mut String, el: &Value, x: f64, y: f64, fill: &str) {
    let ps: Vec<[f64; 2]> = points(el).into_iter().map(|p| [x + p[0], y + p[1]]).collect();
    if ps.len() < 2 {
        return;
    }
    let (lo_x, hi_x) = ps.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p[0]), a.1.max(p[0])));
    let (lo_y, hi_y) = ps.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p[1]), a.1.max(p[1])));
    let closed = {
        let (a, b) = (ps[0], ps[ps.len() - 1]);
        (a[0] - b[0]).abs() < 0.5 && (a[1] - b[1]).abs() < 0.5
    };
    let fill = if closed && el["type"] != "arrow" { fill } else { "none" };
    let mut d = String::new();
    for (i, p) in ps.iter().enumerate() {
        let _ = write!(d, "{}{} {}", if i == 0 { "M" } else { " L" }, n(p[0]), n(p[1]));
    }
    if closed && fill != "none" {
        d.push_str(" Z");
    }
    let stroke = color(&el["strokeColor"]);
    let width = el["strokeWidth"].as_f64().unwrap_or(1.0).clamp(0.0, 32.0);
    let _ = write!(
        out,
        r#"<g{}><path d="{d}" fill="{fill}" stroke-linecap="round" stroke-linejoin="round"{}/>"#,
        group_attrs(el, (lo_x + hi_x) / 2.0, (lo_y + hi_y) / 2.0),
        stroke_attrs(el)
    );
    if el["type"] == "arrow" {
        let end = ps.len() - 1;
        head(out, el["endArrowhead"].as_str(), ps[end - 1], ps[end], &stroke, width);
        head(out, el["startArrowhead"].as_str(), ps[1], ps[0], &stroke, width);
    }
    out.push_str("</g>");
}

/// An arrowhead at `tip`, pointing away from `from`. Excalidraw's names:
/// `arrow` (two strokes), `triangle` (filled), `dot`/`circle`, `bar`.
fn head(out: &mut String, kind: Option<&str>, from: [f64; 2], tip: [f64; 2], stroke: &str, width: f64) {
    let Some(kind) = kind else { return };
    let (dx, dy) = (tip[0] - from[0], tip[1] - from[1]);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-6 {
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let size = (10.0 + width * 2.0).min(len.max(8.0));
    let at = |back: f64, side: f64| [tip[0] - ux * back - uy * side, tip[1] - uy * back + ux * side];
    let w = n(width);
    match kind {
        "triangle" | "triangle_outline" => {
            let (a, b) = (at(size, size * 0.5), at(size, -size * 0.5));
            let fill = if kind == "triangle" { stroke } else { "none" };
            let _ = write!(
                out,
                r#"<path d="M{} {} L{} {} L{} {} Z" fill="{fill}" stroke="{stroke}" stroke-width="{w}" stroke-linejoin="round"/>"#,
                n(tip[0]), n(tip[1]), n(a[0]), n(a[1]), n(b[0]), n(b[1])
            );
        }
        "dot" | "circle" | "circle_outline" => {
            let r = (size * 0.35).max(2.0);
            let c = at(r, 0.0);
            let fill = if kind == "circle_outline" { "none" } else { stroke };
            let _ = write!(out, r#"<circle cx="{}" cy="{}" r="{}" fill="{fill}" stroke="{stroke}" stroke-width="{w}"/>"#, n(c[0]), n(c[1]), n(r));
        }
        "bar" => {
            let (a, b) = (at(0.0, size * 0.5), at(0.0, -size * 0.5));
            let _ = write!(out, r#"<path d="M{} {} L{} {}" stroke="{stroke}" stroke-width="{w}" stroke-linecap="round"/>"#, n(a[0]), n(a[1]), n(b[0]), n(b[1]));
        }
        _ => {
            // Excalidraw's open arrow: two strokes about 30° off the shaft.
            let (a, b) = (at(size, size * 0.55), at(size, -size * 0.55));
            let _ = write!(
                out,
                r#"<path d="M{} {} L{} {} L{} {}" fill="none" stroke="{stroke}" stroke-width="{w}" stroke-linecap="round" stroke-linejoin="round"/>"#,
                n(a[0]), n(a[1]), n(tip[0]), n(tip[1]), n(b[0]), n(b[1])
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_scene_renders_sized_and_escaped() {
        let els = vec![
            json!({"type":"rectangle","x":0,"y":0,"width":200,"height":100,"strokeColor":"#1e1e1e","backgroundColor":"#fff","strokeWidth":2,"roundness":{"type":3}}),
            json!({"type":"text","x":10,"y":10,"width":180,"height":20,"text":"<script>&\"x\"","fontSize":16,"textAlign":"center","strokeColor":"red\"><evil"}),
            json!({"type":"arrow","x":200,"y":50,"points":[[0,0],[100,0]],"strokeColor":"#495057","endArrowhead":"arrow"}),
            json!({"type":"rectangle","x":-500,"y":-500,"width":10,"height":10,"isDeleted":true}),
        ];
        let svg = render(&els, &Value::Null);
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        // Bounds ignore the deleted box: 300 wide + padding.
        assert!(svg.contains(r#"viewBox="-24 -24 348 148""#), "{svg}");
        assert!(svg.contains("&lt;script&gt;&amp;&quot;x&quot;"));
        assert!(!svg.contains("<evil") && !svg.contains("<script"));
        assert!(svg.contains(r#"rx="25""#), "adaptive radius on a 100px side is 25");
        assert_eq!(svg, render(&els, &Value::Null), "deterministic");
    }

    #[test]
    fn a_compiled_diagram_and_the_icon_kit_render() {
        let spec = crate::diagram::parse_spec(&json!({
            "title": "T",
            "nodes": [{"id":"web","label":"Web","kind":"client"},{"id":"db","label":"Postgres","kind":"database"}],
            "edges": [{"from":"web","to":"db","verb":"reads"}]
        }))
        .unwrap();
        let svg = render(&crate::diagram::scene(&spec), &Value::Null);
        assert!(svg.contains(">Web<") && svg.contains(">Postgres<") && svg.contains(">reads<"));
        let icon = fragment(&crate::icons::elements("postgresql", 0.0, 0.0, 40.0, "i"));
        assert!(icon.starts_with('<') && !icon.contains("<svg"));
    }

    #[test]
    fn images_only_from_raster_data_urls() {
        let el = json!({"type":"image","x":0,"y":0,"width":10,"height":10,"fileId":"f1"});
        let ok = json!({"f1":{"dataURL":"data:image/png;base64,AAAA"}});
        let svg_file = json!({"f1":{"dataURL":"data:image/svg+xml;base64,AAAA"}});
        assert!(render(&[el.clone()], &ok).contains("<image href=\"data:image/png"));
        assert!(!render(&[el.clone()], &svg_file).contains("<image"));
        assert!(render(&[el], &Value::Null).contains("stroke-dasharray=\"6 6\""), "missing image is a placeholder");
    }
}
