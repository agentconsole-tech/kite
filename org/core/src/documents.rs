//! Task documents, their annotations, attachments and work products: the
//! pure rules (`server/src/services/{documents,document-annotations,
//! work-products,assets}.ts`, `packages/shared/src/document-anchors.ts`;
//! features `documents-artifacts/*`).
//!
//! - **Documents** are keyed per task (`plan`, `spec`, `release-notes`…),
//!   markdown or plain text, and every save is a revision. A save names the
//!   revision it was based on, so two writers can't silently overwrite each
//!   other ([`check_base`](crate::documents::check_base)).
//! - **Annotations** anchor a comment thread to a quote in a revision. When
//!   the document changes, [`remap`](crate::documents::remap) finds the quote
//!   again: one exact match is `active/exact`; several with a clear winner by
//!   surrounding text and position are `active/duplicate`; a tie is
//!   `stale/ambiguous`; a close rewording is `stale/fuzzy`; nothing close is
//!   `orphaned/missing`.
//! - **Attachments** and **work products** are checked here (size, names,
//!   kinds, URLs); the engine stores the files.
//!
//! Kite difference: anchors are on the document's text with whitespace
//! collapsed (what the viewer shows and selects), not on a markdown-stripped
//! projection, so a quote that spans formatting marks matches as written.

use serde::{Deserialize, Serialize};

use crate::error::{OrgError, Result};

/// Longest document body, in characters.
pub const MAX_BODY: usize = 1_000_000;
/// Largest attachment, in bytes (25 MB).
pub const MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
/// Largest image pasted into a Canvas diagram (5 MB).
pub const MAX_CANVAS_IMAGE_BYTES: u64 = 5 * 1024 * 1024;
/// Characters of surrounding text kept on each side of an anchor.
pub const CONTEXT: usize = 48;

str_enum!(
    /// How a document's body is shown.
    DocFormat {
        Markdown => "markdown",
        Text => "text",
        /// An agent-drawn diagram: the body is `diagram::DiagramBody` JSON, written only by `diagram_put`.
        Excalidraw => "excalidraw",
    }
);

str_enum!(
    /// An annotation thread's state.
    ThreadStatus {
        Open => "open",
        Resolved => "resolved",
    }
);

str_enum!(
    /// Whether a thread's quote is still where it was.
    AnchorState {
        /// Found as written.
        Active => "active",
        /// Found, but not for certain (reworded, or several equal matches).
        Stale => "stale",
        /// Not found in the current revision.
        Orphaned => "orphaned",
    }
);

str_enum!(
    /// How the quote was found again.
    AnchorConfidence {
        Exact => "exact",
        /// Several matches; the surrounding text picked one.
        Duplicate => "duplicate",
        /// Close rewording.
        Fuzzy => "fuzzy",
        /// Several equally good matches.
        Ambiguous => "ambiguous",
        Missing => "missing",
    }
);

str_enum!(
    /// What a work product is.
    WorkProductKind {
        /// The task's git branch with its change size.
        Branch => "branch",
        /// The merge commit when the Board accepted the result.
        Merge => "merge",
        /// A link the agent or Board recorded (pull request, deploy, preview).
        Link => "link",
    }
);

/// Largest company logo, in bytes (1 MB).
pub const MAX_LOGO_BYTES: u64 = 1024 * 1024;

/// A company logo file is acceptable: PNG, JPEG, WebP or GIF up to
/// [`MAX_LOGO_BYTES`]. Returns its content type. SVG is refused, since an
/// SVG can carry script.
pub fn check_logo(file_name: &str, bytes: u64) -> Result<&'static str> {
    let ext = file_name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let kind = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => {
            return Err(OrgError::invalid(
                "A logo must be a PNG, JPEG, WebP or GIF image",
            ))
        }
    };
    if bytes > MAX_LOGO_BYTES {
        return Err(OrgError::invalid("A logo is limited to 1 MB"));
    }
    Ok(kind)
}

/// A Canvas image must be PNG, JPEG, WebP or GIF up to
/// [`MAX_CANVAS_IMAGE_BYTES`]; SVG is refused (it can carry script). Returns
/// the canonical MIME type.
pub fn check_canvas_image(mime: &str, bytes: u64) -> Result<&'static str> {
    let kind = match mime.to_ascii_lowercase().as_str() {
        "image/png" => "image/png",
        "image/jpeg" | "image/jpg" => "image/jpeg",
        "image/webp" => "image/webp",
        "image/gif" => "image/gif",
        _ => {
            return Err(OrgError::invalid(
                "A canvas image must be a PNG, JPEG, WebP or GIF image",
            ))
        }
    };
    if bytes > MAX_CANVAS_IMAGE_BYTES {
        return Err(OrgError::invalid("A canvas image is limited to 5 MB"));
    }
    Ok(kind)
}

/// A document key: lowercase letters, digits, `-` and `_`, 1–64 characters, starting with a letter or digit.
pub fn check_key(key: &str) -> Result<()> {
    let ok = !key.is_empty()
        && key.len() <= 64
        && key
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(OrgError::invalid(format!(
            "`{key}` isn't a valid document key (lowercase letters, digits, - and _, up to 64)"
        )))
    }
}

/// A body fits.
pub fn check_body(body: &str) -> Result<()> {
    if body.chars().count() > MAX_BODY {
        return Err(OrgError::invalid(format!(
            "A document is limited to {MAX_BODY} characters"
        )));
    }
    Ok(())
}

/// A save based on `base` may go on top of `latest` (`None` base = create or "I don't care", only for a new document).
pub fn check_base(latest: Option<i64>, base: Option<i64>) -> Result<()> {
    match (latest, base) {
        (None, _) => Ok(()),
        (Some(l), Some(b)) if l == b => Ok(()),
        (Some(l), Some(b)) => Err(OrgError::conflict(
            format!(
                "This document changed since revision {b} (now {l}); reload and merge your edit"
            ),
            None,
        )),
        (Some(l), None) => Err(OrgError::conflict(
            format!("This document already exists (revision {l}); pass the revision you edited"),
            None,
        )),
    }
}

/// An attachment fits (size, a usable name).
pub fn check_attachment(name: &str, bytes: u64) -> Result<()> {
    if name.trim().is_empty() || name.contains('/') || name.contains('\\') {
        return Err(OrgError::invalid("An attachment needs a plain file name"));
    }
    if bytes > MAX_ATTACHMENT_BYTES {
        return Err(OrgError::invalid(format!(
            "Attachments are limited to {} MB",
            MAX_ATTACHMENT_BYTES / (1024 * 1024)
        )));
    }
    Ok(())
}

/// Content type from a file name (what previews and downloads need).
pub fn content_type(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "tsv" => "text/tab-separated-values",
        "mmd" | "mermaid" => "text/vnd.mermaid",
        "md" | "markdown" => "text/markdown",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "java" | "rb" | "sh" | "toml"
        | "yaml" | "yml" | "sql" | "css" => "text/plain",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// A link work product needs an http(s) URL and a title.
pub fn check_link(title: &str, url: &str) -> Result<()> {
    if title.trim().is_empty() {
        return Err(OrgError::invalid("A work product needs a title"));
    }
    if !(url.starts_with("https://") || url.starts_with("http://"))
        || url.len() > 2_000
        || url.contains(char::is_whitespace)
    {
        return Err(OrgError::invalid("Give an http(s) link"));
    }
    Ok(())
}

// ─── Anchors ─────────────────────────────────────────────────────────────────

/// A quote's place in one revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    /// The quote, whitespace collapsed.
    pub selected_text: String,
    /// Up to [`CONTEXT`] characters before and after it.
    pub prefix_text: String,
    pub suffix_text: String,
    /// Character range in the collapsed text.
    pub start: usize,
    pub end: usize,
    /// Character range in the raw body (what the viewer highlights).
    pub source_start: usize,
    pub source_end: usize,
}

/// The body with whitespace collapsed, and where each character came from.
struct Projection {
    text: Vec<char>,
    /// For each projected character, its (start, end) char offsets in the body.
    pos: Vec<(usize, usize)>,
}

fn project(body: &str) -> Projection {
    let mut text = Vec::new();
    let mut pos = Vec::new();
    let mut pending: Option<(usize, usize)> = None;
    for (i, c) in body.chars().enumerate() {
        if c.is_whitespace() {
            if !text.is_empty() && pending.is_none() {
                pending = Some((i, i + 1));
            }
            continue;
        }
        if let Some(p) = pending.take() {
            text.push(' ');
            pos.push(p);
        }
        text.push(c);
        pos.push((i, i + 1));
    }
    Projection { text, pos }
}

/// Collapse whitespace runs to one space and trim.
pub fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn slice(v: &[char], a: usize, b: usize) -> String {
    v[a.min(v.len())..b.min(v.len())].iter().collect()
}

fn build(p: &Projection, start: usize, end: usize) -> Anchor {
    Anchor {
        selected_text: slice(&p.text, start, end),
        prefix_text: slice(&p.text, start.saturating_sub(CONTEXT), start),
        suffix_text: slice(&p.text, end, end + CONTEXT),
        start,
        end,
        source_start: p.pos.get(start).map(|x| x.0).unwrap_or(0),
        source_end: if end > start {
            p.pos.get(end - 1).map(|x| x.1).unwrap_or(0)
        } else {
            0
        },
    }
}

/// Anchor a selection of the raw body (char offsets `[from, to)`).
pub fn anchor_at(body: &str, from: usize, to: usize) -> Result<Anchor> {
    let p = project(body);
    // Projected characters whose source lies inside the selection.
    let inside: Vec<usize> = (0..p.pos.len())
        .filter(|&i| p.pos[i].0 >= from && p.pos[i].1 <= to && p.text[i] != ' ')
        .collect();
    let (Some(&s), Some(&e)) = (inside.first(), inside.last()) else {
        return Err(OrgError::invalid("Select some text to comment on"));
    };
    Ok(build(&p, s, e + 1))
}

/// The result of finding an anchor in a new revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remapped {
    pub state: AnchorState,
    pub confidence: AnchorConfidence,
    /// `None` when orphaned.
    pub anchor: Option<Anchor>,
}

fn prefix_overlap(expected: &str, actual: &str) -> f64 {
    let (e, a): (Vec<char>, Vec<char>) = (
        normalize(expected).chars().collect(),
        normalize(actual).chars().collect(),
    );
    if e.is_empty() {
        return 0.5;
    }
    for size in (1..=e.len().min(a.len())).rev() {
        if e[..size] == a[..size] {
            return size as f64 / e.len() as f64;
        }
    }
    0.0
}

fn suffix_overlap(expected: &str, actual: &str) -> f64 {
    let (e, a): (Vec<char>, Vec<char>) = (
        normalize(expected).chars().collect(),
        normalize(actual).chars().collect(),
    );
    if e.is_empty() {
        return 0.5;
    }
    for size in (1..=e.len().min(a.len())).rev() {
        if e[e.len() - size..] == a[a.len() - size..] {
            return size as f64 / e.len() as f64;
        }
    }
    0.0
}

fn score(p: &Projection, start: usize, end: usize, prev: &Anchor) -> f64 {
    let before = slice(&p.text, start.saturating_sub(CONTEXT), start);
    let after = slice(&p.text, end, end + CONTEXT);
    let distance = start.abs_diff(prev.start) as f64;
    suffix_overlap(&prev.prefix_text, &before) * 0.35
        + prefix_overlap(&prev.suffix_text, &after) * 0.35
        + (1.0 / (1.0 + distance / 200.0)) * 0.3
}

fn similarity(left: &str, right: &str) -> f64 {
    if left == right {
        return 1.0;
    }
    let lw: std::collections::HashSet<String> = left
        .to_lowercase()
        .split_whitespace()
        .map(String::from)
        .collect();
    let rw: std::collections::HashSet<String> = right
        .to_lowercase()
        .split_whitespace()
        .map(String::from)
        .collect();
    let inter = lw.intersection(&rw).count() as f64;
    let union = lw.union(&rw).count().max(1) as f64;
    let (ll, rl) = (left.chars().count() as f64, right.chars().count() as f64);
    (inter / union) * 0.75 + (ll.min(rl) / ll.max(rl).max(1.0)) * 0.25
}

/// Find `prev` again in `next_body` (the `remapDocumentAnchor` shape).
pub fn remap(prev: &Anchor, next_body: &str) -> Remapped {
    let p = project(next_body);
    let quote: Vec<char> = normalize(&prev.selected_text).chars().collect();
    let missing = Remapped {
        state: AnchorState::Orphaned,
        confidence: AnchorConfidence::Missing,
        anchor: None,
    };
    if quote.is_empty() {
        return missing;
    }
    let mut exact: Vec<(usize, f64)> = (0..p.text.len().saturating_sub(quote.len() - 1))
        .filter(|&i| p.text[i..i + quote.len()] == quote[..])
        .map(|i| (i, score(&p, i, i + quote.len(), prev)))
        .collect();
    if !exact.is_empty() {
        exact.sort_by(|a, b| b.1.total_cmp(&a.1));
        let best = exact[0].0;
        let anchor = Some(build(&p, best, best + quote.len()));
        if exact.len() > 1 && (exact[0].1 - exact[1].1).abs() < 0.05 {
            return Remapped {
                state: AnchorState::Stale,
                confidence: AnchorConfidence::Ambiguous,
                anchor,
            };
        }
        let confidence = if exact.len() == 1 {
            AnchorConfidence::Exact
        } else {
            AnchorConfidence::Duplicate
        };
        return Remapped {
            state: AnchorState::Active,
            confidence,
            anchor,
        };
    }

    // Fuzzy: word windows around the quote's length.
    let words = normalize(&prev.selected_text).split(' ').count();
    let spans: Vec<(usize, usize)> = {
        let mut out = Vec::new();
        let mut i = 0;
        while i < p.text.len() {
            if p.text[i] == ' ' {
                i += 1;
                continue;
            }
            let s = i;
            while i < p.text.len() && p.text[i] != ' ' {
                i += 1;
            }
            out.push((s, i));
        }
        out
    };
    let quote_text = normalize(&prev.selected_text);
    let mut best: Option<(usize, usize, f64)> = None;
    for size in [words.saturating_sub(1), words, words + 1, words + 2]
        .into_iter()
        .filter(|n| *n > 0)
    {
        for w in spans.windows(size) {
            let (s, e) = (w[0].0, w[size - 1].1);
            let candidate = slice(&p.text, s, e);
            let sim = similarity(&quote_text, &candidate);
            if sim < 0.45 {
                continue;
            }
            let total = score(&p, s, e, prev) * 0.35 + sim * 0.65;
            if best.is_none_or(|b| total > b.2) {
                best = Some((s, e, total));
            }
        }
    }
    match best {
        Some((s, e, total)) if total >= 0.58 => Remapped {
            state: AnchorState::Stale,
            confidence: AnchorConfidence::Fuzzy,
            anchor: Some(build(&p, s, e)),
        },
        _ => missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logos_are_small_raster_images() {
        assert_eq!(check_logo("Acme.PNG", 10).unwrap(), "image/png");
        assert_eq!(check_logo("a.jpeg", 10).unwrap(), "image/jpeg");
        assert!(check_logo("a.svg", 10).is_err(), "svg can carry script");
        assert!(check_logo("a.png", MAX_LOGO_BYTES + 1).is_err());
    }

    const DOC: &str = "# Plan\n\nWe will  migrate the users table first.\nThen we move orders.\n";

    fn quote(body: &str, q: &str) -> Anchor {
        let start = body.find(q).unwrap();
        let from = body[..start].chars().count();
        anchor_at(body, from, from + q.chars().count()).unwrap()
    }

    #[test]
    fn anchors_keep_the_quote_context_and_source_range() {
        let a = quote(DOC, "migrate the users table");
        assert_eq!(a.selected_text, "migrate the users table");
        assert!(a.prefix_text.ends_with("We will "));
        assert!(a.suffix_text.starts_with(" first."));
        let src: String = DOC
            .chars()
            .skip(a.source_start)
            .take(a.source_end - a.source_start)
            .collect();
        assert_eq!(src, "migrate the users table");
        assert!(anchor_at(DOC, 0, 0).is_err());
        assert!(anchor_at("   \n  ", 0, 4).is_err(), "only whitespace");
        // Leading/trailing whitespace in a selection is dropped.
        let w = DOC.find("  migrate").unwrap();
        assert_eq!(anchor_at(DOC, w, w + 9).unwrap().selected_text, "migrate");
    }

    #[test]
    fn remap_states() {
        let a = quote(DOC, "migrate the users table");
        // Unchanged, or only whitespace changed: exact.
        let same = remap(
            &a,
            "# Plan\n\nWe will migrate the users\ntable first.\nThen we move orders.\n",
        );
        assert_eq!(
            (same.state, same.confidence),
            (AnchorState::Active, AnchorConfidence::Exact)
        );
        assert_eq!(
            same.anchor.unwrap().selected_text,
            "migrate the users table"
        );

        // Text added before it: still exact, new offsets.
        let moved = remap(&a, &format!("Intro paragraph.\n\n{DOC}"));
        assert_eq!(moved.confidence, AnchorConfidence::Exact);
        assert!(moved.anchor.unwrap().start > a.start);

        // Reworded: fuzzy, stale.
        let fuzzy = remap(
            &a,
            "# Plan\n\nWe will migrate the user table first.\nThen we move orders.\n",
        );
        assert_eq!(
            (fuzzy.state, fuzzy.confidence),
            (AnchorState::Stale, AnchorConfidence::Fuzzy)
        );

        // Gone: orphaned.
        let gone = remap(&a, "# Plan\n\nWe ship orders only.\n");
        assert_eq!(
            (gone.state, gone.confidence, gone.anchor),
            (AnchorState::Orphaned, AnchorConfidence::Missing, None)
        );
    }

    #[test]
    fn duplicates_pick_the_better_context_or_admit_a_tie() {
        let body = "Alpha says ok. Then beta says ok. Finally gamma says ok.";
        let a = quote(body, "beta says ok");
        // The same quote twice; surrounding text picks the original.
        let two = remap(&a, "Then beta says ok. Later beta says ok again.");
        assert_eq!(two.state, AnchorState::Active);
        let tie = remap(
            &Anchor {
                prefix_text: String::new(),
                suffix_text: String::new(),
                ..quote("x ok x", "ok")
            },
            "ok ok",
        );
        assert_eq!(
            (tie.state, tie.confidence),
            (AnchorState::Stale, AnchorConfidence::Ambiguous)
        );
    }

    #[test]
    fn keys_bodies_bases_attachments_links() {
        assert!(check_key("release-notes").is_ok() && check_key("plan_v2").is_ok());
        assert!(
            check_key("Plan").is_err()
                && check_key("-x").is_err()
                && check_key("").is_err()
                && check_key(&"a".repeat(65)).is_err()
        );
        assert!(check_base(None, None).is_ok());
        assert!(check_base(Some(3), Some(3)).is_ok());
        assert!(matches!(
            check_base(Some(4), Some(3)),
            Err(OrgError::Conflict { .. })
        ));
        assert!(matches!(
            check_base(Some(1), None),
            Err(OrgError::Conflict { .. })
        ));
        assert!(check_attachment("shot.png", 10).is_ok());
        assert!(
            check_attachment("../x", 10).is_err()
                && check_attachment("big.zip", MAX_ATTACHMENT_BYTES + 1).is_err()
        );
        assert_eq!(content_type("Report.PDF"), "application/pdf");
        assert_eq!(content_type("notes"), "application/octet-stream");
        assert!(check_link("PR #12", "https://github.com/x/y/pull/12").is_ok());
        assert!(
            check_link("PR", "javascript:alert(1)").is_err()
                && check_link(" ", "https://x").is_err()
        );
    }
}
