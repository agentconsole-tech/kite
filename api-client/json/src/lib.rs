//! # api-json
//!
//! JSON engine: simd-json parse into a tree for the response viewer,
//! JSONPath queries, pretty-print + pre-rendered highlight HTML, and
//! structural diff. Pure functions — no I/O, no host dependency.
//!
//! Why it exists: response bodies can be multi-MB. Parsing, formatting and
//! highlighting in JS blocked the webview; doing it here with simd-json and
//! handing back render-ready output (a tree, a formatted string, pre-built
//! highlight HTML) keeps the UI a pure display layer.
//!
//! Path convention: every node carries a JSONPath-style `path` rooted at
//! `$` (`$.user.tags[0]`), so the tree viewer can copy a path or feed it
//! straight back into [`jsonpath_query`].

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ─── JSON Tree (for frontend tree viewer) ────────────────────────────────────

/// One node of a parsed JSON document, shaped for the frontend tree viewer.
///
/// Serialized with an internal `type` tag (`"null" | "bool" | "number" |
/// "string" | "array" | "object"`) so TS can switch on it directly.
/// Containers carry `length` so the viewer can show "(12 items)" without
/// walking children.
#[derive(Debug, Serialize, Clone)]
#[serde(tag = "type")]
pub enum JsonNode {
    #[serde(rename = "null")]
    Null { path: String },
    #[serde(rename = "bool")]
    Bool { path: String, value: bool },
    /// `value` is lossy (f64) for sorting/math; `raw` is the exact source
    /// text so big integers and precise decimals display unchanged.
    #[serde(rename = "number")]
    Number {
        path: String,
        value: f64,
        raw: String,
    },
    #[serde(rename = "string")]
    String {
        path: String,
        value: std::string::String,
    },
    #[serde(rename = "array")]
    Array {
        path: String,
        children: Vec<JsonNode>,
        length: usize,
    },
    #[serde(rename = "object")]
    Object {
        path: String,
        /// Key order as it appeared in the document (`children` is a map
        /// and loses order; the viewer renders in `keys` order).
        keys: Vec<std::string::String>,
        children: HashMap<std::string::String, JsonNode>,
        length: usize,
    },
}

/// Recursively convert a `serde_json::Value` into a [`JsonNode`], building
/// each child's path from its parent's (`$` → `$.key` / `$[i]`).
fn value_to_tree(value: &serde_json::Value, path: &str) -> JsonNode {
    match value {
        serde_json::Value::Null => JsonNode::Null {
            path: path.to_string(),
        },
        serde_json::Value::Bool(b) => JsonNode::Bool {
            path: path.to_string(),
            value: *b,
        },
        serde_json::Value::Number(n) => JsonNode::Number {
            path: path.to_string(),
            value: n.as_f64().unwrap_or(0.0),
            raw: n.to_string(),
        },
        serde_json::Value::String(s) => JsonNode::String {
            path: path.to_string(),
            value: s.clone(),
        },
        serde_json::Value::Array(arr) => {
            let children: Vec<JsonNode> = arr
                .iter()
                .enumerate()
                .map(|(i, v)| value_to_tree(v, &format!("{}[{}]", path, i)))
                .collect();
            let length = children.len();
            JsonNode::Array {
                path: path.to_string(),
                children,
                length,
            }
        }
        serde_json::Value::Object(map) => {
            let keys: Vec<std::string::String> = map.keys().cloned().collect();
            let children: HashMap<std::string::String, JsonNode> = map
                .iter()
                .map(|(k, v)| {
                    // Root children are `$.key`, not `$..key`.
                    let child_path = if path == "$" {
                        format!("$.{}", k)
                    } else {
                        format!("{}.{}", path, k)
                    };
                    (k.clone(), value_to_tree(v, &child_path))
                })
                .collect();
            let length = keys.len();
            JsonNode::Object {
                path: path.to_string(),
                keys,
                children,
                length,
            }
        }
    }
}

/// Parse JSON string into a structured tree for the frontend tree viewer.
/// Uses simd-json for SIMD-accelerated parsing (4-10x faster than JS JSON.parse).
pub fn parse_json(input: String) -> Result<JsonNode, String> {
    // simd-json requires a mutable buffer with padding
    let mut bytes = input.into_bytes();
    let value: serde_json::Value =
        simd_json::serde::from_slice(&mut bytes).map_err(|e| format!("JSON parse error: {}", e))?;
    Ok(value_to_tree(&value, "$"))
}

// ─── JSONPath Query ──────────────────────────────────────────────────────────

use jsonpath_rust::JsonPathQuery;

/// Run a JSONPath expression (`$.items[*].id`) against `json` and return
/// the matches as pretty-printed JSON. Used by the response "filter" box
/// and by test/extract scripts.
pub fn jsonpath_query(json: String, path: String) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(&json).map_err(|e| format!("JSON parse error: {}", e))?;

    let result = value
        .path(&path)
        .map_err(|e| format!("Invalid JSONPath: {}", e))?;

    serde_json::to_string_pretty(&result).map_err(|e| format!("Serialization error: {}", e))
}

// ─── JSON Format / Pretty-Print ──────────────────────────────────────────────

/// Options for [`json_format`] / [`format_json_internal`].
#[derive(Debug, Deserialize)]
pub struct FormatOptions {
    /// `"2"` (default), `"4"` or `"tab"`.
    pub indent: Option<String>,
    /// When true, also return syntax-highlighted HTML in `FormatResult::html`.
    pub highlight: Option<bool>,
}

/// Output of a format pass.
#[derive(Debug, Serialize)]
pub struct FormatResult {
    /// Pretty-printed JSON text.
    pub formatted: String,
    /// `<span class="json-…">` markup for `formatted`, only when requested.
    /// Class names (`json-key`, `json-string`, `json-number`,
    /// `json-boolean`, `json-null`, `json-bracket`) are styled by the app.
    pub html: Option<String>,
}

/// Borrowing variant of [`json_format`] for other crates (`api-http`
/// pretty-prints every JSON response body through this).
pub fn format_json_internal(json: &str, options: &FormatOptions) -> Result<FormatResult, String> {
    let mut bytes = json.as_bytes().to_vec();
    let value: serde_json::Value =
        simd_json::serde::from_slice(&mut bytes).map_err(|e| format!("JSON parse error: {}", e))?;

    // Unknown indent values fall back to two spaces rather than erroring.
    let indent_str = match options.indent.as_deref() {
        Some("tab") => "\t".to_string(),
        Some("4") => "    ".to_string(),
        _ => "  ".to_string(),
    };

    let formatted = format_value(&value, &indent_str, 0);

    let html = if options.highlight.unwrap_or(false) {
        Some(highlight_json(&formatted))
    } else {
        None
    };

    Ok(FormatResult { formatted, html })
}

/// Pretty-print `json` (and optionally highlight it). Owned-arg form that
/// maps 1:1 onto the `rust_json_format` Tauri command.
pub fn json_format(json: String, options: FormatOptions) -> Result<FormatResult, String> {
    format_json_internal(&json, &options)
}

/// Hand-rolled pretty printer so indent width is configurable (serde_json's
/// `to_string_pretty` is fixed at two spaces). Empty containers stay inline.
fn format_value(value: &serde_json::Value, indent: &str, depth: usize) -> String {
    match value {
        serde_json::Value::Null => "null".to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => format!("\"{}\"", escape_json_string(s)),
        serde_json::Value::Array(arr) => {
            if arr.is_empty() {
                return "[]".to_string();
            }
            let inner_indent = indent.repeat(depth + 1);
            let outer_indent = indent.repeat(depth);
            let items: Vec<String> = arr
                .iter()
                .map(|v| format!("{}{}", inner_indent, format_value(v, indent, depth + 1)))
                .collect();
            format!("[\n{}\n{}]", items.join(",\n"), outer_indent)
        }
        serde_json::Value::Object(map) => {
            if map.is_empty() {
                return "{}".to_string();
            }
            let inner_indent = indent.repeat(depth + 1);
            let outer_indent = indent.repeat(depth);
            let items: Vec<String> = map
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}\"{}\": {}",
                        inner_indent,
                        escape_json_string(k),
                        format_value(v, indent, depth + 1)
                    )
                })
                .collect();
            format!("{{\n{}\n{}}}", items.join(",\n"), outer_indent)
        }
    }
}

/// Minimal re-escaping for strings being written back out as JSON text.
fn escape_json_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

/// Pre-render syntax-highlighted JSON as HTML spans for the frontend.
///
/// Single left-to-right scan over already-formatted text (so the input is
/// known-valid JSON). A string is classified as a key if the next
/// non-whitespace char is `:`.
fn highlight_json(formatted: &str) -> String {
    let mut html = String::with_capacity(formatted.len() * 2);
    let chars: Vec<char> = formatted.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        match chars[i] {
            '"' => {
                // Find end of string — skip escaped quotes (`\"`).
                let start = i;
                i += 1;
                while i < len && !(chars[i] == '"' && chars[i - 1] != '\\') {
                    i += 1;
                }
                i += 1; // closing quote
                let s: String = chars[start..i].iter().collect();

                // Check if this is a key (followed by colon)
                let rest: String = chars[i..].iter().collect();
                let trimmed = rest.trim_start();
                if trimmed.starts_with(':') {
                    html.push_str(&format!(
                        "<span class=\"json-key\">{}</span>",
                        html_escape(&s)
                    ));
                } else {
                    html.push_str(&format!(
                        "<span class=\"json-string\">{}</span>",
                        html_escape(&s)
                    ));
                }
            }
            c if c.is_ascii_digit() || c == '-' => {
                let start = i;
                while i < len
                    && (chars[i].is_ascii_digit()
                        || chars[i] == '.'
                        || chars[i] == 'e'
                        || chars[i] == 'E'
                        || chars[i] == '+'
                        || chars[i] == '-')
                {
                    i += 1;
                    if i > start + 1
                        && (chars[i - 1] == '-' || chars[i - 1] == '+')
                        && !(chars[i - 2] == 'e' || chars[i - 2] == 'E')
                    {
                        break;
                    }
                }
                let num: String = chars[start..i].iter().collect();
                html.push_str(&format!(
                    "<span class=\"json-number\">{}</span>",
                    html_escape(&num)
                ));
            }
            't' | 'f' => {
                let word_len = if chars[i] == 't' { 4 } else { 5 };
                if i + word_len <= len {
                    let word: String = chars[i..i + word_len].iter().collect();
                    if word == "true" || word == "false" {
                        html.push_str(&format!("<span class=\"json-boolean\">{}</span>", word));
                        i += word_len;
                        continue;
                    }
                }
                html.push(chars[i]);
                i += 1;
            }
            'n' => {
                if i + 4 <= len {
                    let word: String = chars[i..i + 4].iter().collect();
                    if word == "null" {
                        html.push_str("<span class=\"json-null\">null</span>");
                        i += 4;
                        continue;
                    }
                }
                html.push(chars[i]);
                i += 1;
            }
            '{' | '}' | '[' | ']' => {
                html.push_str(&format!("<span class=\"json-bracket\">{}</span>", chars[i]));
                i += 1;
            }
            _ => {
                html.push(chars[i]);
                i += 1;
            }
        }
    }

    html
}

/// Escape the three characters that matter inside element text.
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

// ─── JSON Diff ───────────────────────────────────────────────────────────────

/// One difference between two JSON documents.
#[derive(Debug, Serialize)]
pub struct DiffEntry {
    /// JSONPath-style location of the change (`$.a.b[2]`).
    pub path: String,
    /// `"added"`, `"removed"` or `"changed"`.
    pub op: String,
    /// Short preview of the left-hand value (see `value_preview`).
    pub old_value: Option<String>,
    /// Short preview of the right-hand value.
    pub new_value: Option<String>,
}

/// Structural diff of `a` → `b` (response comparison, history diff).
/// Objects diff by key, arrays by index; any other mismatch is `changed`.
pub fn json_diff(a: String, b: String) -> Result<Vec<DiffEntry>, String> {
    let val_a: serde_json::Value = serde_json::from_str(&a)
        .map_err(|e| format!("JSON parse error in first argument: {}", e))?;
    let val_b: serde_json::Value = serde_json::from_str(&b)
        .map_err(|e| format!("JSON parse error in second argument: {}", e))?;

    let mut diffs = Vec::new();
    diff_values(&val_a, &val_b, "$", &mut diffs);
    Ok(diffs)
}

/// Recursive worker for [`json_diff`]; appends into `diffs`. Equal subtrees
/// short-circuit immediately so unchanged regions cost one comparison.
fn diff_values(
    a: &serde_json::Value,
    b: &serde_json::Value,
    path: &str,
    diffs: &mut Vec<DiffEntry>,
) {
    if a == b {
        return;
    }

    match (a, b) {
        (serde_json::Value::Object(map_a), serde_json::Value::Object(map_b)) => {
            // Keys removed
            for key in map_a.keys() {
                if !map_b.contains_key(key) {
                    diffs.push(DiffEntry {
                        path: format!("{}.{}", path, key),
                        op: "removed".to_string(),
                        old_value: Some(value_preview(&map_a[key])),
                        new_value: None,
                    });
                }
            }
            // Keys added
            for key in map_b.keys() {
                if !map_a.contains_key(key) {
                    diffs.push(DiffEntry {
                        path: format!("{}.{}", path, key),
                        op: "added".to_string(),
                        old_value: None,
                        new_value: Some(value_preview(&map_b[key])),
                    });
                }
            }
            // Keys in both — recurse
            for key in map_a.keys() {
                if let Some(val_b) = map_b.get(key) {
                    diff_values(&map_a[key], val_b, &format!("{}.{}", path, key), diffs);
                }
            }
        }
        (serde_json::Value::Array(arr_a), serde_json::Value::Array(arr_b)) => {
            let max_len = arr_a.len().max(arr_b.len());
            for i in 0..max_len {
                let child_path = format!("{}[{}]", path, i);
                match (arr_a.get(i), arr_b.get(i)) {
                    (Some(va), Some(vb)) => diff_values(va, vb, &child_path, diffs),
                    (Some(va), None) => {
                        diffs.push(DiffEntry {
                            path: child_path,
                            op: "removed".to_string(),
                            old_value: Some(value_preview(va)),
                            new_value: None,
                        });
                    }
                    (None, Some(vb)) => {
                        diffs.push(DiffEntry {
                            path: child_path,
                            op: "added".to_string(),
                            old_value: None,
                            new_value: Some(value_preview(vb)),
                        });
                    }
                    (None, None) => unreachable!(),
                }
            }
        }
        // Type changed or primitive value changed
        _ => {
            diffs.push(DiffEntry {
                path: path.to_string(),
                op: "changed".to_string(),
                old_value: Some(value_preview(a)),
                new_value: Some(value_preview(b)),
            });
        }
    }
}

/// Compact one-line rendering for diff output: long strings truncated at
/// 100 chars, containers summarized by size instead of dumped.
fn value_preview(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => {
            if s.len() > 100 {
                format!("\"{}...\"", &s[..97])
            } else {
                format!("\"{}\"", s)
            }
        }
        serde_json::Value::Array(arr) => format!("[...] ({} items)", arr.len()),
        serde_json::Value::Object(map) => format!("{{...}} ({} keys)", map.len()),
        other => other.to_string(),
    }
}
