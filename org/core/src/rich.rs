//! Rich output: turning what agents produce into something ready to draw (plan/v2
//! 07-feature-inventory 7.3 "charts, Mermaid, TSV tables, images, PDF").
//!
//! Rust parses and checks all of it, so the page only draws. A document can hold fenced
//! blocks (```` ```chart ````, ```` ```mermaid ````, ```` ```tsv ````, ```` ```csv ````), and a file can
//! be one whole. Something that doesn't parse becomes a [`crate::rich::RichBlock::Broken`], showing why and
//! its source, rather than vanishing or stopping the rest of the document.
//!
//! Limits keep one artifact from freezing the page: [`crate::rich::MAX_ROWS`], [`crate::rich::MAX_COLUMNS`],
//! [`crate::rich::MAX_SERIES`], [`crate::rich::MAX_POINTS`], [`crate::rich::MAX_DIAGRAM`]. A table past them says it was cut. A chart past
//! them is refused: dropping data from a chart would quietly change what it shows. Eight series is
//! the most that distinct colours can carry.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Table rows drawn.
pub const MAX_ROWS: usize = 500;
/// Table columns drawn.
pub const MAX_COLUMNS: usize = 50;
/// Series in a chart.
pub const MAX_SERIES: usize = 8;
/// Points per series.
pub const MAX_POINTS: usize = 500;
/// Characters in a diagram's source.
pub const MAX_DIAGRAM: usize = 20_000;

/// How an artifact is shown, and which gallery filter it falls under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtifactMedia {
    Image,
    Video,
    Pdf,
    /// A task document, or a Markdown file.
    Document,
    Table,
    Chart,
    Diagram,
    Text,
    File,
    /// A branch, merge or link.
    Link,
}

/// How a file is shown, from its name and type.
pub fn media_of(name: &str, content_type: &str) -> ArtifactMedia {
    let lower = name.to_ascii_lowercase();
    match content_type {
        "application/pdf" => ArtifactMedia::Pdf,
        "text/markdown" => ArtifactMedia::Document,
        "text/csv" | "text/tab-separated-values" => ArtifactMedia::Table,
        "text/vnd.mermaid" => ArtifactMedia::Diagram,
        "application/json" if lower.ends_with(".chart.json") => ArtifactMedia::Chart,
        // An SVG can carry scripts, so it's shown as its source.
        "image/svg+xml" => ArtifactMedia::Text,
        "application/json" => ArtifactMedia::Text,
        t if t.starts_with("image/") => ArtifactMedia::Image,
        t if t.starts_with("video/") => ArtifactMedia::Video,
        t if t.starts_with("text/") => ArtifactMedia::Text,
        _ => ArtifactMedia::File,
    }
}

/// A table ready to draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RichTable {
    pub headers: Vec<String>,
    /// Every row has one cell per header.
    pub rows: Vec<Vec<String>>,
    /// Columns holding only numbers, to align right.
    pub numeric: Vec<bool>,
    /// Rows or columns past the limits, or a file cut short, were left out.
    pub truncated: bool,
}

fn split_row(line: &str, delim: char) -> Vec<String> {
    if delim == '\t' {
        return line.split('\t').map(str::to_string).collect();
    }
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == delim && !quoted => out.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    out.push(cell);
    out
}

/// Parse delimited text. The first line is the header; short rows are padded and long ones
/// cut, so every row lines up. A CSV cell can't span lines here.
pub fn parse_table(text: &str, delim: char) -> Result<RichTable, String> {
    let mut lines = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty());
    let first = lines.next().ok_or("This table is empty")?;
    let mut headers = split_row(first, delim);
    let mut truncated = headers.len() > MAX_COLUMNS;
    headers.truncate(MAX_COLUMNS);
    let mut rows = Vec::new();
    for line in lines {
        if rows.len() == MAX_ROWS {
            truncated = true;
            break;
        }
        let mut row = split_row(line, delim);
        row.resize(headers.len(), String::new());
        rows.push(row);
    }
    let numeric = (0..headers.len())
        .map(|i| {
            let mut cells = rows
                .iter()
                .map(|r: &Vec<String>| r[i].trim())
                .filter(|c| !c.is_empty())
                .peekable();
            cells.peek().is_some()
                && cells.all(|c| c.replace(',', "").parse::<f64>().is_ok_and(f64::is_finite))
        })
        .collect();
    Ok(RichTable {
        headers,
        rows,
        numeric,
        truncated,
    })
}

/// What an agent writes to get a chart.
#[derive(Debug, Clone, Deserialize)]
struct ChartSpec {
    #[serde(rename = "type", default = "default_chart")]
    kind: String,
    #[serde(default)]
    title: Option<String>,
    labels: Vec<Value>,
    series: Vec<SeriesSpec>,
}

#[derive(Debug, Clone, Deserialize)]
struct SeriesSpec {
    name: String,
    values: Vec<Option<f64>>,
}

fn default_chart() -> String {
    "bar".into()
}

/// One series, with each value placed on the chart's single scale.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSeries {
    pub name: String,
    /// `None` is a gap, not a zero.
    pub values: Vec<Option<f64>>,
    /// 0 is the bottom of the plot, 1 the top.
    pub heights: Vec<Option<f64>>,
}

/// A chart ready to draw. It has one vertical scale, which bars always start at zero.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RichChart {
    /// `bar` or `line`.
    pub kind: String,
    pub title: Option<String>,
    pub labels: Vec<String>,
    pub series: Vec<ChartSeries>,
    /// Axis marks, bottom to top, with their heights.
    pub ticks: Vec<(f64, f64)>,
    /// Height of zero, where bars grow from.
    pub baseline: f64,
}

fn nice_step(range: f64) -> f64 {
    let rough = range / 4.0;
    let mag = 10f64.powf(rough.log10().floor());
    let n = rough / mag;
    mag * if n <= 1.0 {
        1.0
    } else if n <= 2.0 {
        2.0
    } else if n <= 5.0 {
        5.0
    } else {
        10.0
    }
}

/// Parse and check a chart: `{"type":"bar","title":"…","labels":[…],"series":[{"name":"…","values":[…]}]}`.
pub fn parse_chart(text: &str) -> Result<RichChart, String> {
    let spec: ChartSpec =
        serde_json::from_str(text).map_err(|e| format!("This chart isn't valid: {e}"))?;
    if spec.kind != "bar" && spec.kind != "line" {
        return Err(format!("A chart is bar or line, not {}", spec.kind));
    }
    if spec.labels.is_empty() || spec.series.is_empty() {
        return Err("A chart needs labels and at least one series".into());
    }
    if spec.series.len() > MAX_SERIES {
        return Err(format!(
            "{} series is too many to tell apart. Use at most {MAX_SERIES}, or several charts.",
            spec.series.len()
        ));
    }
    if spec.labels.len() > MAX_POINTS {
        return Err(format!("A chart holds at most {MAX_POINTS} points"));
    }
    for s in &spec.series {
        if s.values.len() != spec.labels.len() {
            return Err(format!(
                "{} has {} values for {} labels",
                s.name,
                s.values.len(),
                spec.labels.len()
            ));
        }
    }
    let all: Vec<f64> = spec
        .series
        .iter()
        .flat_map(|s| s.values.iter().flatten().copied())
        .collect();
    if all.is_empty() {
        return Err("This chart has no values".into());
    }
    let (mut lo, mut hi) = all
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
    if spec.kind == "bar" || lo > 0.0 && lo < hi / 2.0 {
        lo = lo.min(0.0);
        hi = hi.max(0.0);
    }
    if lo == hi {
        hi = lo + lo.abs().max(1.0);
    }
    let step = nice_step(hi - lo);
    let (bottom, top) = ((lo / step).floor() * step, (hi / step).ceil() * step);
    let place = |v: f64| (v - bottom) / (top - bottom);
    let mut ticks = Vec::new();
    let mut t = bottom;
    while t <= top + step / 2.0 {
        let clean = (t / step).round() * step;
        ticks.push((clean, place(clean)));
        t += step;
    }
    let label = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    Ok(RichChart {
        title: spec.title.filter(|t| !t.trim().is_empty()),
        labels: spec.labels.iter().map(label).collect(),
        series: spec
            .series
            .into_iter()
            .map(|s| ChartSeries {
                heights: s.values.iter().map(|v| v.map(place)).collect(),
                name: s.name,
                values: s.values,
            })
            .collect(),
        ticks,
        baseline: place(0f64.clamp(bottom, top)),
        kind: spec.kind,
    })
}

/// One piece of a document.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RichBlock {
    Markdown {
        text: String,
    },
    Table {
        table: RichTable,
    },
    Chart {
        chart: RichChart,
    },
    /// Mermaid source, checked only for size. The page draws it, sandboxed.
    Diagram {
        source: String,
    },
    /// It didn't parse: why, and what was written.
    Broken {
        reason: String,
        source: String,
    },
}

/// One fenced block's content as a block.
pub fn block_of(lang: &str, source: &str) -> RichBlock {
    let parsed = match lang {
        "chart" => parse_chart(source).map(|chart| RichBlock::Chart { chart }),
        "tsv" => parse_table(source, '\t').map(|table| RichBlock::Table { table }),
        "csv" => parse_table(source, ',').map(|table| RichBlock::Table { table }),
        "mermaid" if source.trim().is_empty() => Err("This diagram is empty".to_string()),
        "mermaid" if source.chars().count() > MAX_DIAGRAM => Err(format!(
            "This diagram is longer than {MAX_DIAGRAM} characters"
        )),
        "mermaid" => Ok(RichBlock::Diagram {
            source: source.to_string(),
        }),
        other => Err(format!("{other} isn't a rich block")),
    };
    parsed.unwrap_or_else(|reason| RichBlock::Broken {
        reason,
        source: source.to_string(),
    })
}

/// Split a document into Markdown and rich blocks. Other code fences stay Markdown, even when
/// they contain a fence that looks rich, and an unclosed fence is left as Markdown too.
pub fn split_blocks(body: &str) -> Vec<RichBlock> {
    const RICH: &[&str] = &["chart", "mermaid", "tsv", "csv"];
    let mut out = Vec::new();
    let mut text = String::new();
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        let ticks = trimmed.chars().take_while(|c| *c == '`').count();
        if ticks < 3 {
            text.push_str(lines[i]);
            i += 1;
            continue;
        }
        let lang = trimmed[ticks..].trim().to_lowercase();
        let fence = "`".repeat(ticks);
        let close = lines[i + 1..]
            .iter()
            .position(|l| l.trim() == fence)
            .map(|p| i + 1 + p);
        let Some(end) = close else {
            text.push_str(lines[i]);
            i += 1;
            continue;
        };
        if RICH.contains(&lang.as_str()) {
            if !text.trim().is_empty() {
                out.push(RichBlock::Markdown {
                    text: std::mem::take(&mut text),
                });
            }
            text.clear();
            out.push(block_of(&lang, &lines[i + 1..end].concat()));
        } else {
            lines[i..=end].iter().for_each(|l| text.push_str(l));
        }
        i = end + 1;
    }
    if !text.trim().is_empty() {
        out.push(RichBlock::Markdown { text });
    }
    out
}

/// A text file's blocks, by how it's shown. `truncated` means the end was cut off.
pub fn file_blocks(
    name: &str,
    content_type: &str,
    text: &str,
    truncated: bool,
) -> Option<Vec<RichBlock>> {
    let whole = |text: &str| {
        if truncated {
            text.rsplit_once('\n')
                .map_or(text, |(head, _)| head)
                .to_string()
        } else {
            text.to_string()
        }
    };
    let table = |delim| {
        vec![match parse_table(&whole(text), delim) {
            Ok(mut table) => {
                table.truncated |= truncated;
                RichBlock::Table { table }
            }
            Err(reason) => RichBlock::Broken {
                reason,
                source: text.chars().take(2000).collect(),
            },
        }]
    };
    match media_of(name, content_type) {
        ArtifactMedia::Table if content_type == "text/csv" => Some(table(',')),
        ArtifactMedia::Table => Some(table('\t')),
        // A chart or diagram cut in half isn't valid, so they aren't drawn cut.
        ArtifactMedia::Chart if !truncated => Some(vec![block_of("chart", text)]),
        ArtifactMedia::Diagram if !truncated => Some(vec![block_of("mermaid", text)]),
        ArtifactMedia::Document if !truncated => Some(split_blocks(text)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_shown_by_what_they_are() {
        assert_eq!(media_of("a.png", "image/png"), ArtifactMedia::Image);
        assert_eq!(
            media_of("a.svg", "image/svg+xml"),
            ArtifactMedia::Text,
            "an SVG can carry scripts"
        );
        assert_eq!(media_of("a.mp4", "video/mp4"), ArtifactMedia::Video);
        assert_eq!(media_of("a.pdf", "application/pdf"), ArtifactMedia::Pdf);
        assert_eq!(
            media_of("a.CHART.json", "application/json"),
            ArtifactMedia::Chart
        );
        assert_eq!(media_of("a.json", "application/json"), ArtifactMedia::Text);
        assert_eq!(
            media_of("a.tsv", "text/tab-separated-values"),
            ArtifactMedia::Table
        );
        assert_eq!(media_of("a.zip", "application/zip"), ArtifactMedia::File);
    }

    #[test]
    fn tables_line_up_and_quote_properly() {
        let t = parse_table(
            "name,amount,note\n\"Lee, A\",1\n\"say \"\"hi\"\"\",\"1,200\",x,extra\n",
            ',',
        )
        .unwrap();
        assert_eq!(
            t.rows,
            [vec!["Lee, A", "1", ""], vec!["say \"hi\"", "1,200", "x"]]
        );
        assert_eq!(t.numeric, [false, true, false]);
        assert!(!t.truncated);
        assert!(parse_table("  \n", ',').is_err());
        assert_eq!(
            parse_table("a\tb\n1\t2", '\t').unwrap().rows,
            [vec!["1", "2"]]
        );
    }

    #[test]
    fn big_tables_say_they_were_cut() {
        let body = (0..MAX_ROWS + 5)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let t = parse_table(&format!("n\n{body}"), ',').unwrap();
        assert_eq!(t.rows.len(), MAX_ROWS);
        assert!(t.truncated);
        let wide = vec!["c"; MAX_COLUMNS + 1].join(",");
        assert_eq!(parse_table(&wide, ',').unwrap().headers.len(), MAX_COLUMNS);
    }

    #[test]
    fn charts_are_placed_on_one_scale_from_zero() {
        let c = parse_chart(r#"{"type":"bar","title":"Revenue","labels":["Q1","Q2",2026],"series":[{"name":"A","values":[50,100,null]},{"name":"B","values":[25,0,75]}]}"#).unwrap();
        assert_eq!(c.labels, ["Q1", "Q2", "2026"]);
        assert_eq!(c.baseline, 0.0);
        assert_eq!(
            c.series[0].heights,
            [Some(0.5), Some(1.0), None],
            "a gap isn't zero"
        );
        assert_eq!(c.ticks.first().unwrap().0, 0.0);
        assert_eq!(c.ticks.last().unwrap(), &(100.0, 1.0));
    }

    #[test]
    fn negative_values_and_flat_lines_stay_on_the_chart() {
        let c = parse_chart(r#"{"labels":["a","b"],"series":[{"name":"x","values":[-50,50]}]}"#)
            .unwrap();
        assert_eq!(c.kind, "bar");
        assert_eq!(c.baseline, 0.5);
        let f = parse_chart(
            r#"{"type":"line","labels":["a","b"],"series":[{"name":"x","values":[7,7]}]}"#,
        )
        .unwrap();
        assert!(f.series[0]
            .heights
            .iter()
            .flatten()
            .all(|h| (0.0..=1.0).contains(h)));
        let z =
            parse_chart(r#"{"type":"line","labels":["a"],"series":[{"name":"x","values":[0]}]}"#)
                .unwrap();
        assert!(z.series[0].heights[0].unwrap().is_finite());
    }

    #[test]
    fn bad_charts_are_refused_not_altered() {
        for bad in [
            "nope",
            r#"{"type":"pie","labels":["a"],"series":[{"name":"x","values":[1]}]}"#,
            r#"{"labels":[],"series":[]}"#,
            r#"{"labels":["a","b"],"series":[{"name":"x","values":[1]}]}"#,
            r#"{"labels":["a"],"series":[{"name":"x","values":[null]}]}"#,
        ] {
            assert!(parse_chart(bad).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..MAX_SERIES + 1)
            .map(|i| format!(r#"{{"name":"s{i}","values":[1]}}"#))
            .collect();
        assert!(parse_chart(&format!(
            r#"{{"labels":["a"],"series":[{}]}}"#,
            many.join(",")
        ))
        .is_err());
    }

    #[test]
    fn documents_split_around_rich_blocks() {
        let doc = "# Title\n\n```mermaid\ngraph TD\nA-->B\n```\nMiddle\n```csv\na,b\n1,2\n```\n```chart\nbroken\n```\nEnd\n";
        let b = split_blocks(doc);
        assert!(matches!(&b[0], RichBlock::Markdown { text } if text.contains("Title")));
        assert!(matches!(&b[1], RichBlock::Diagram { source } if source == "graph TD\nA-->B\n"));
        assert!(matches!(&b[2], RichBlock::Markdown { text } if text.trim() == "Middle"));
        assert!(matches!(&b[3], RichBlock::Table { .. }));
        assert!(
            matches!(&b[4], RichBlock::Broken { source, .. } if source.contains("broken")),
            "shown, with its source"
        );
        assert!(matches!(&b[5], RichBlock::Markdown { text } if text.trim() == "End"));
    }

    #[test]
    fn other_fences_stay_as_they_are() {
        let doc = "````md\n```mermaid\nnot a diagram\n```\n````\n```rust\nlet a = 1;\n```\n";
        let b = split_blocks(doc);
        assert_eq!(b.len(), 1);
        assert!(
            matches!(&b[0], RichBlock::Markdown { text } if text == doc),
            "{b:?}"
        );
        let open = "Text\n```mermaid\nnever closed";
        assert!(matches!(&split_blocks(open)[..], [RichBlock::Markdown { text }] if text == open));
        assert!(split_blocks("").is_empty());
    }

    #[test]
    fn long_diagrams_are_refused() {
        assert!(matches!(
            block_of("mermaid", &"a".repeat(MAX_DIAGRAM + 1)),
            RichBlock::Broken { .. }
        ));
        assert!(matches!(
            block_of("mermaid", "  "),
            RichBlock::Broken { .. }
        ));
    }

    #[test]
    fn cut_files_drop_the_partial_row_and_say_so() {
        let got = file_blocks("a.csv", "text/csv", "n\n1\n2\n3partial", true).unwrap();
        let RichBlock::Table { table } = &got[0] else {
            panic!()
        };
        assert_eq!(table.rows, [vec!["1"], vec!["2"]]);
        assert!(table.truncated);
        assert!(
            file_blocks("a.chart.json", "application/json", "{", true).is_none(),
            "half a chart isn't drawn"
        );
        assert!(matches!(
            &file_blocks("a.chart.json", "application/json", "{", false).unwrap()[0],
            RichBlock::Broken { .. }
        ));
        assert!(file_blocks("a.txt", "text/plain", "x", false).is_none());
    }
}
