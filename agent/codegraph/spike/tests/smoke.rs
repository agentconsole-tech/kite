//! CG1 smoke test: run the spike binary on a temporary workspace with a nested
//! repository, ignored directories and a minified file, and assert the report.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_root() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!("codegraph-spike-{}-{nanos}", std::process::id()))
}

#[test]
fn scans_nested_repos_and_skips_ignored_files() {
    let root = temp_root();
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::create_dir_all(root.join("nested/.git")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("node_modules")).unwrap();

    fs::write(
        root.join("src/app.ts"),
        r#"
import { db } from "./db";
export class User {
  save() { db.write(this); }
}
"#,
    )
    .unwrap();
    fs::write(
        root.join("nested/Program.cs"),
        r#"
namespace Shop {
  public class Order {
    public void Save() { repo.Write(this); }
  }
}
"#,
    )
    .unwrap();
    fs::write(root.join("node_modules/skip.js"), "function skipped() {}").unwrap();
    fs::write(root.join("src/app.min.js"), "function minified() {}").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_codegraph-spike"))
        .arg(&root)
        .arg("--json")
        .arg("--max-files")
        .arg("100")
        .output()
        .expect("run spike");
    assert!(
        output.status.success(),
        "spike failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json report");
    assert_eq!(report["filesSeen"], 2);
    assert_eq!(report["filesParsed"], 2);
    assert_eq!(report["parseErrors"], 0);
    assert_eq!(report["truncated"], false);

    let repos: Vec<&str> = report["repos"]
        .as_array()
        .expect("repos")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(repos.contains(&"."), "root repo missing: {repos:?}");
    assert!(repos.contains(&"nested"), "nested repo missing: {repos:?}");

    assert!(report["nodes"].as_u64().unwrap_or(0) > 0);
    assert!(report["edges"].as_u64().unwrap_or(0) > 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn diagnostics_lists_all_enabled_languages() {
    let output = Command::new(env!("CARGO_BIN_EXE_codegraph-spike"))
        .arg("--diagnostics")
        .output()
        .expect("run diagnostics");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    for language in ["typescript", "ruby", "cobol", "perl"] {
        assert!(text.contains(language), "missing {language} in diagnostics");
    }
}
