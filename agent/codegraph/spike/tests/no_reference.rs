//! Guard: the engine must never reference the local upstream clone.
//!
//! The upstream checkout is a read-only behaviour reference. No crate, build
//! script or test may point at it. This test walks the `agent/codegraph` tree and
//! fails if a `.rs` or `.toml` file mentions the path.

use std::fs;
use std::path::{Path, PathBuf};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if entry.file_name() == "target" {
                continue;
            }
            walk(&path, out);
        } else if file_type.is_file() {
            out.push(path);
        }
    }
}

#[test]
fn engine_does_not_reference_the_upstream_clone() {
    // Split so this test file itself does not contain the literal it forbids.
    let needle = ["reference", "CodeGraph"].join("/");
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = crate_root.parent().expect("workspace root");
    let mut files = Vec::new();
    walk(workspace, &mut files);

    for path in files {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext != "rs" && ext != "toml" {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap_or_default();
        assert!(
            !text.contains(&needle),
            "{} references the upstream clone; the engine must be self-contained",
            path.display()
        );
    }
}
