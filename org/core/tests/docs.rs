//! Inline docs are mandatory in `org/` (see `org/CLAUDE.md` → Rules). This
//! test fails when any source file in the workspace lacks a `//!` module doc,
//! or any `pub` item (fn, struct, enum, trait, const, type, mod) lacks a `///`
//! doc above it (attributes may sit in between). `pub(crate)` items and
//! struct fields are not checked; document them when they aren't obvious.
//!
//! Also run `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps` so doc links stay valid.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

const ITEMS: [&str; 8] = [
    "fn ",
    "async fn ",
    "struct ",
    "enum ",
    "trait ",
    "const ",
    "type ",
    "mod ",
];

/// `pub <item>` (not `pub(crate)`, not a field), or `None`.
fn pub_item(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("pub ")?;
    ITEMS.iter().any(|k| rest.starts_with(k)).then_some(rest)
}

#[test]
fn every_module_and_public_item_is_documented() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for krate in ["core", "store", "engine", "api", "mcp"] {
        rust_files(&workspace.join(krate).join("src"), &mut files);
    }
    files.sort();
    assert!(
        files.len() > 20,
        "found only {} files; did the layout change?",
        files.len()
    );

    let mut missing = Vec::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let name = file.strip_prefix(workspace).unwrap().display().to_string();
        if !lines.first().is_some_and(|l| l.starts_with("//!")) {
            missing.push(format!("{name}: no `//!` module doc on line 1"));
        }
        for (i, line) in lines.iter().enumerate() {
            let Some(item) = pub_item(line) else { continue };
            let mut j = i;
            // In a macro, `$(#[$meta])*` passes the caller's docs through.
            let mut passthrough = false;
            loop {
                if j == 0 {
                    break;
                }
                let prev = lines[j - 1].trim_start();
                if prev.starts_with("#[") || prev.starts_with("$(#[") {
                    passthrough |= prev.starts_with("$(#[");
                    j -= 1;
                } else if prev.trim_end().ends_with(")]") {
                    // The end of an attribute rustfmt split over several lines:
                    // walk back to the `#[` that opened it.
                    match (0..j - 1).rev().take(20).find(|&k| lines[k].trim_start().starts_with("#[")) {
                        Some(k) => j = k,
                        None => break,
                    }
                } else {
                    break;
                }
            }
            if !passthrough && (j == 0 || !lines[j - 1].trim_start().starts_with("///")) {
                missing.push(format!(
                    "{name}:{}: `pub {}` has no `///` doc",
                    i + 1,
                    item.split(['(', '{', '<', ':', '='])
                        .next()
                        .unwrap_or(item)
                        .trim()
                ));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "Undocumented ({}):\n{}",
        missing.len(),
        missing.join("\n")
    );
}
