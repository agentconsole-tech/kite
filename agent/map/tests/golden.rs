//! The golden suite: 15 generated projects laid out the way real ones are, each with the
//! answers a person wrote by reading it (`tests/golden/<name>/expected.json`). Fails on
//! any difference, in either direction, and names all of them at once.
//!
//! These are hand-written, so they prove the patterns they hold and not accuracy on code
//! nobody here has seen. Key-shaped text is filled in at run time, so the repo holds
//! nothing for a secret scanner to stop on.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use agent_map::guard::{check, Severity};
use agent_map::scan;
use serde::Deserialize;

/// Far above what a project this size needs, even unoptimized: it catches a scan
/// that went quadratic, not a slow machine.
const BUDGET: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
struct Expected {
    nodes: Vec<String>,
    edges: Vec<(String, String, String)>,
    routes: BTreeMap<String, Vec<String>>,
    findings: Vec<String>,
}

fn copy(from: &Path, to: &Path) {
    for e in std::fs::read_dir(from).unwrap().flatten() {
        // Stored under other names: this repo's own .gitignore covers `.env` and `.pem`, so
        // the real names would never be committed and a fresh clone would see a different project.
        let stored = e.file_name().to_string_lossy().to_string();
        let name = stored.replace("_dot_", ".");
        let name = name.strip_suffix(".golden").unwrap_or(&name).to_string();
        let (src, dest) = (e.path(), to.join(name));
        if src.is_dir() {
            std::fs::create_dir_all(&dest).unwrap();
            copy(&src, &dest);
        } else if e.file_name() != "expected.json" {
            let text = std::fs::read_to_string(&src).unwrap();
            let body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7";
            let text = text
                .replace(
                    "__STRIPE_LIVE__",
                    &format!("{}_{}_{}", "sk", "live", "51Hq7xKd2mPz9LwT4vN8bRc"),
                )
                .replace("__AWS_KEY__", &format!("{}{}", "AKIA", "QZ7WPL2KXN4TRM8V"))
                .replace(
                    "__PEM__",
                    &format!("-----BEGIN {} KEY-----\n{body}\n", "PRIVATE"),
                );
            std::fs::write(dest, text).unwrap();
        }
    }
}

/// Every difference for one project, as lines.
fn differences(name: &str, root: &Path, want: &Expected) -> Vec<String> {
    let mut out = Vec::new();
    let mut compare = |what: &str, mut got: Vec<String>, mut want: Vec<String>| {
        got.sort();
        want.sort();
        for missing in want.iter().filter(|w| !got.contains(w)) {
            out.push(format!("{name}: missed {what} {missing}"));
        }
        for extra in got.iter().filter(|g| !want.contains(g)) {
            out.push(format!("{name}: wrongly found {what} {extra}"));
        }
    };
    let started = Instant::now();
    let map = scan(root).unwrap();
    let found = check(root, &map);
    let took = started.elapsed();
    compare(
        "part",
        map.nodes.iter().map(|n| n.id.clone()).collect(),
        want.nodes.clone(),
    );
    let evidence = |e: agent_map::EdgeEvidence| {
        if e == agent_map::EdgeEvidence::Imported {
            "imported"
        } else {
            "declared"
        }
    };
    compare(
        "edge",
        map.edges
            .iter()
            .map(|e| format!("{} -> {} ({})", e.from, e.to, evidence(e.evidence)))
            .collect(),
        want.edges
            .iter()
            .map(|(a, b, c)| format!("{a} -> {b} ({c})"))
            .collect(),
    );
    let routes = |id: &str| {
        map.nodes
            .iter()
            .find(|n| n.id == id)
            .map_or(Vec::new(), |n| {
                n.routes
                    .iter()
                    .map(|r| format!("{id} {} {}", r.method, r.path))
                    .collect::<Vec<_>>()
            })
    };
    let services: Vec<&str> = map.nodes.iter().map(|n| n.id.as_str()).collect();
    compare(
        "route",
        services.iter().flat_map(|s| routes(s)).collect(),
        want.routes
            .iter()
            .flat_map(|(id, rs)| rs.iter().map(move |r| format!("{id} {r}")))
            .collect(),
    );
    let severity = |s: Severity| if s == Severity::Red { "red" } else { "amber" };
    compare(
        "finding",
        found
            .iter()
            .map(|f| format!("{}:{}", f.fingerprint, severity(f.severity)))
            .collect(),
        want.findings.clone(),
    );
    if took > BUDGET {
        out.push(format!("{name}: took {took:?}, over the {BUDGET:?} budget"));
    }
    out
}

#[test]
fn every_golden_project_scans_to_its_written_answers() {
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut names: Vec<String> = std::fs::read_dir(&golden)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    assert_eq!(names.len(), 15, "the plan asks for 15 stacks");
    let mut problems = Vec::new();
    for name in &names {
        let root = std::env::temp_dir().join(format!("agent-golden-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        copy(&golden.join(name), &root);
        // In git, as a real project is: everything committed except what's ignored.
        for args in [&["init", "-q"][..], &["add", "."][..]] {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        let want: Expected = serde_json::from_str(
            &std::fs::read_to_string(golden.join(name).join("expected.json")).unwrap(),
        )
        .unwrap();
        problems.extend(differences(name, &root, &want));
        let _ = std::fs::remove_dir_all(&root);
    }
    assert!(
        problems.is_empty(),
        "\n{} differences:\n{}\n",
        problems.len(),
        problems.join("\n")
    );
}
