//! Guard: deterministic safety checks over a repo (plan/v2 04-roadmap M3): hard-coded
//! secrets, committed `.env` files, tables without row level security, public storage
//! buckets, write routes with no sign of auth, and wide-open CORS. No model is involved.
//!
//! - **A finding never holds what it found.** A secret is reported by kind, file and
//!   line, so Guard can't copy it into a database, a task or a prompt.
//! - **Fingerprints are stable:** check, file and a key that isn't the line number, so
//!   moving code doesn't make a finding look new.
//! - **These are pattern checks.** Severity says how sure they are: `Red` is a real
//!   problem as written, `Amber` needs a look. Test and example folders aren't read
//!   (see [`repo_files`](crate::repo_files)), so a live key in a test file isn't found.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::{line_at, read, repo_files, Anchor, NodeKind, RepoMap};

/// How serious a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    /// A real problem as written.
    Red,
    /// Worth a look: it may be intended, or handled somewhere Guard can't see.
    Amber,
}

/// One problem found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    /// Stable across scans while the problem stands.
    pub fingerprint: String,
    /// `secret`, `env_committed`, `rls`, `public_bucket`, `open_route` or `cors`.
    pub check: String,
    pub severity: Severity,
    pub title: String,
    /// What's wrong and what to do, in words.
    pub detail: String,
    pub anchor: Anchor,
    /// The map node it belongs to, when one does.
    pub node_id: Option<String>,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| {
        RegexBuilder::new(pattern)
            .case_insensitive(true)
            .multi_line(true)
            .build()
            .expect("valid pattern")
    })
}

const SECRET_KINDS: &[(&str, &str)] = &[
    ("Stripe live key", r"\b[sr]k_live_[0-9a-zA-Z]{16,}"),
    ("AWS access key", r"\bAKIA[0-9A-Z]{16}\b"),
    ("GitHub token", r"\bgh[pousr]_[A-Za-z0-9]{36,}"),
    ("Anthropic API key", r"\bsk-ant-[A-Za-z0-9_-]{20,}"),
    ("OpenAI API key", r"\bsk-(?:proj-)?[A-Za-z0-9]{32,}"),
    ("Slack token", r"\bxox[baprs]-[0-9A-Za-z-]{10,}"),
    // The key's body, not just the header: code that handles keys names the header too.
    (
        "private key",
        r"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----(?:\s|\\n|\\r)*[A-Za-z0-9+/]{40,}",
    ),
    (
        "Supabase service key",
        r#"SERVICE_ROLE(?:_KEY)?["']?\s*[=:]\s*["']?eyJ[A-Za-z0-9_-]{10,}"#,
    ),
];

fn secret_patterns() -> &'static [(&'static str, Regex)] {
    static P: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    P.get_or_init(|| {
        SECRET_KINDS
            .iter()
            .map(|(k, p)| (*k, Regex::new(p).expect("valid pattern")))
            .collect()
    })
}

/// Documented placeholders, and files meant to hold examples.
fn is_placeholder(value: &str) -> bool {
    let v = value.to_ascii_lowercase();
    [
        "example",
        "xxxx",
        "your",
        "placeholder",
        "dummy",
        "fake",
        "0000",
        "abcdef",
        "123456",
    ]
    .iter()
    .any(|w| v.contains(w))
}

fn is_template(file: &str) -> bool {
    let base = file.rsplit('/').next().unwrap_or(file).to_ascii_lowercase();
    [".example", ".sample", ".template", ".dist"]
        .iter()
        .any(|e| base.contains(e))
}

fn is_env_file(file: &str) -> bool {
    let base = file.rsplit('/').next().unwrap_or(file);
    (base == ".env" || base.starts_with(".env.")) && !is_template(file)
}

fn node_for(file: &str, map: &RepoMap) -> Option<String> {
    map.nodes
        .iter()
        .filter(|n| {
            n.kind == NodeKind::Service
                && (n.path == "." || file.starts_with(&format!("{}/", n.path)))
        })
        .max_by_key(|n| if n.path == "." { 0 } else { n.path.len() })
        .map(|n| n.id.clone())
}

fn tracked_files(root: &Path) -> Option<Vec<String>> {
    let o = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(
        String::from_utf8_lossy(&o.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// Does an env file set something named like a secret?
fn secret_names(text: &str) -> bool {
    static NAMES: OnceLock<Regex> = OnceLock::new();
    re(&NAMES, r"^\s*(?:export\s+)?\w*(?:SECRET|TOKEN|PASSWORD|PASSWD|PRIVATE|API_?KEY|CREDENTIAL)\w*\s*=\s*\S").is_match(text)
}

fn check_env_files(root: &Path, files: &[String], map: &RepoMap, out: &mut Vec<Finding>) {
    // No git, no commit: nothing to say.
    let Some(tracked) = tracked_files(root) else {
        return;
    };
    for f in tracked.iter().filter(|f| is_env_file(f)) {
        // Frameworks expect some committed env files of public settings, so the
        // names decide. The values aren't looked at, beyond being set.
        let sensitive = read(root, f).is_some_and(|t| secret_names(&t));
        out.push(Finding {
            fingerprint: format!("env_committed|{f}"),
            check: "env_committed".into(),
            severity: if sensitive { Severity::Red } else { Severity::Amber },
            title: format!("{f} is committed"),
            detail: if sensitive {
                "This file is in git and sets values named like secrets. Anyone with the repository can read them, and they stay in history after you delete the file. Replace those values, remove the file from git and add it to .gitignore.".into()
            } else {
                "This file is in git. Nothing in it is named like a secret, and some frameworks expect this for public settings. Check nothing private belongs here.".into()
            },
            anchor: Anchor { file: f.clone(), line: 1 },
            node_id: node_for(f, map),
        });
    }
    for f in files
        .iter()
        .filter(|f| is_env_file(f) && !tracked.contains(f))
    {
        out.push(Finding {
            fingerprint: format!("env_unignored|{f}"),
            check: "env_committed".into(),
            severity: Severity::Amber,
            title: format!("{f} isn't ignored by git"),
            detail: "This file isn't committed yet, but nothing stops the next `git add` from including it. Add it to .gitignore.".into(),
            anchor: Anchor { file: f.clone(), line: 1 },
            node_id: node_for(f, map),
        });
    }
}

fn check_secrets(file: &str, text: &str, map: &RepoMap, out: &mut Vec<Finding>) {
    if is_template(file)
        || file.ends_with(".lock")
        || file.ends_with("-lock.json")
        || file.ends_with("-lock.yaml")
    {
        return;
    }
    // Rust keeps tests in the same file; what follows this line doesn't ship.
    let text = if file.ends_with(".rs") {
        text.split("#[cfg(test)]").next().unwrap_or(text)
    } else {
        text
    };
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for (kind, pattern) in secret_patterns() {
        for m in pattern.find_iter(text) {
            if is_placeholder(m.as_str()) {
                continue;
            }
            // Numbered, never hashed from the value: nothing of the secret leaves this function.
            let n = seen.entry(kind).or_insert(0);
            *n += 1;
            out.push(Finding {
                fingerprint: format!("secret|{file}|{kind}|{n}"),
                check: "secret".into(),
                severity: Severity::Red,
                title: format!("{kind} in {file}"),
                detail: format!("A {kind} is written in this file. Treat it as leaked: replace it with a new one at the provider first, then move it to an environment variable. Removing it from the file doesn't remove it from git history."),
                anchor: Anchor { file: file.to_string(), line: line_at(text, m.start()) },
                node_id: node_for(file, map),
            });
        }
    }
}

fn strip_sql_comments(sql: &str) -> String {
    // Keeps line numbers: only the comment text goes.
    sql.lines()
        .map(|l| l.split("--").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Supabase exposes `public` tables through its API, so a table without row level
/// security is readable and writable by anyone with the project's public key.
fn check_rls(root: &Path, files: &[String], map: &RepoMap, out: &mut Vec<Finding>) {
    static CREATE: OnceLock<Regex> = OnceLock::new();
    static ALTER: OnceLock<Regex> = OnceLock::new();
    static DROP: OnceLock<Regex> = OnceLock::new();
    let create = re(
        &CREATE,
        r#"create\s+table\s+(?:if\s+not\s+exists\s+)?(?:"?(\w+)"?\.)?"?(\w+)"?"#,
    );
    let alter = re(
        &ALTER,
        r#"alter\s+table\s+(?:if\s+exists\s+)?(?:only\s+)?(?:"?(\w+)"?\.)?"?(\w+)"?\s+(enable|disable)\s+row\s+level\s+security"#,
    );
    let drop = re(
        &DROP,
        r#"drop\s+table\s+(?:if\s+exists\s+)?(?:"?(\w+)"?\.)?"?(\w+)"?"#,
    );
    let is_public = |schema: Option<regex::Match<'_>>| {
        schema.is_none_or(|s| s.as_str().eq_ignore_ascii_case("public"))
    };
    // Table → where it was made, and whether security is on now. Files are in name
    // order, which is the order Supabase applies migrations.
    let mut tables: BTreeMap<String, (Anchor, bool)> = BTreeMap::new();
    for f in files
        .iter()
        .filter(|f| f.starts_with("supabase/migrations/") && f.ends_with(".sql"))
    {
        let Some(raw) = read(root, f) else { continue };
        let sql = strip_sql_comments(&raw);
        let mut events: Vec<(usize, String, Option<bool>)> = Vec::new();
        for c in create.captures_iter(&sql) {
            if is_public(c.get(1)) {
                events.push((c.get(0).map_or(0, |m| m.start()), c[2].to_lowercase(), None));
            }
        }
        for c in alter.captures_iter(&sql) {
            if is_public(c.get(1)) {
                events.push((
                    c.get(0).map_or(0, |m| m.start()),
                    c[2].to_lowercase(),
                    Some(c[3].eq_ignore_ascii_case("enable")),
                ));
            }
        }
        for c in drop.captures_iter(&sql) {
            if is_public(c.get(1)) {
                tables.remove(&c[2].to_lowercase());
            }
        }
        events.sort_by_key(|e| e.0);
        for (at, table, state) in events {
            match state {
                None => {
                    tables.entry(table).or_insert((
                        Anchor {
                            file: f.clone(),
                            line: line_at(&sql, at),
                        },
                        false,
                    ));
                }
                Some(on) => {
                    if let Some(t) = tables.get_mut(&table) {
                        t.1 = on;
                    }
                }
            }
        }
    }
    let node = map
        .nodes
        .iter()
        .find(|n| n.id == "store:supabase")
        .map(|n| n.id.clone());
    for (table, (anchor, secured)) in tables {
        if !secured {
            out.push(Finding {
                fingerprint: format!("rls|{table}"),
                check: "rls".into(),
                severity: Severity::Red,
                title: format!("Table {table} has no row level security"),
                detail: "Supabase serves public tables through its API. Without row level security, anyone with your public key can read and change every row. Enable it and add policies for who may see what.".into(),
                anchor,
                node_id: node.clone(),
            });
        }
    }
}

fn check_buckets(file: &str, text: &str, map: &RepoMap, out: &mut Vec<Finding>) {
    static SQL: OnceLock<Regex> = OnceLock::new();
    static JS: OnceLock<Regex> = OnceLock::new();
    static TOML: OnceLock<Regex> = OnceLock::new();
    let mut add = |name: String, at: usize, text: &str| {
        out.push(Finding {
            fingerprint: format!("public_bucket|{name}"),
            check: "public_bucket".into(),
            severity: Severity::Amber,
            title: format!("Storage bucket {name} is public"),
            detail: "Anyone with a link can read every file in a public bucket. That's fine for things like logos, not for user uploads. Make it private if it holds anything personal.".into(),
            anchor: Anchor { file: file.to_string(), line: line_at(text, at) },
            node_id: map.nodes.iter().find(|n| n.id == "store:supabase").map(|n| n.id.clone()),
        });
    };
    if file.ends_with(".sql") {
        let sql = strip_sql_comments(text);
        let insert = re(
            &SQL,
            r"insert\s+into\s+storage\.buckets[^;]*?values\s*\(\s*'([^']+)'[^;]*?\btrue\b",
        );
        for c in insert.captures_iter(&sql) {
            add(c[1].to_string(), c.get(0).map_or(0, |m| m.start()), &sql);
        }
    } else if file == "supabase/config.toml" {
        let section = re(
            &TOML,
            r"^\[storage\.buckets\.([\w-]+)\]\s*\n(?:[^\[\n][^\n]*\n)*?\s*public\s*=\s*true",
        );
        for c in section.captures_iter(text) {
            add(c[1].to_string(), c.get(0).map_or(0, |m| m.start()), text);
        }
    } else if crate::is_js(file) {
        let call = re(
            &JS,
            r#"createBucket\(\s*["'`]([^"'`]+)["'`]\s*,\s*\{[^}]*public\s*:\s*true"#,
        );
        for c in call.captures_iter(text) {
            add(c[1].to_string(), c.get(0).map_or(0, |m| m.start()), text);
        }
    }
}

fn auth_words() -> &'static Regex {
    static AUTH: OnceLock<Regex> = OnceLock::new();
    re(
        &AUTH,
        r"auth|session|getuser|currentuser|current_user|verify_?(?:id_?)?token|jwt|clerk|login_required|requirelogin|permission|api_?key|constructevent|verify_?signature|webhooks?\.verify|svix",
    )
}

/// A service guarded as a whole, somewhere the per-file check wouldn't see it.
fn service_wide_auth(file: &str, text: &str) -> bool {
    static USE: OnceLock<Regex> = OnceLock::new();
    static DEPS: OnceLock<Regex> = OnceLock::new();
    let base = file.rsplit('/').next().unwrap_or(file);
    if base.starts_with("middleware.") && auth_words().is_match(text) {
        return true;
    }
    let express = re(&USE, r"^[^/\n]*\.use\(([^)\n]*)\)");
    if express
        .captures_iter(text)
        .any(|c| auth_words().is_match(&c[1]))
    {
        return true;
    }
    re(&DEPS, r"(?:FastAPI|APIRouter)\([^)]*dependencies\s*=[^)]*")
        .find_iter(text)
        .any(|m| auth_words().is_match(m.as_str()))
}

fn check_routes(root: &Path, files: &[String], map: &RepoMap, out: &mut Vec<Finding>) {
    for node in map.nodes.iter().filter(|n| n.kind == NodeKind::Service) {
        let inside = |f: &&String| node.path == "." || f.starts_with(&format!("{}/", node.path));
        let guarded = files
            .iter()
            .filter(inside)
            .filter(|f| crate::is_js(f) || f.ends_with(".py"))
            .any(|f| read(root, f).is_some_and(|t| service_wide_auth(f, &t)));
        if guarded {
            continue;
        }
        let mut by_file: BTreeMap<&str, Vec<&crate::Route>> = BTreeMap::new();
        for r in node
            .routes
            .iter()
            .filter(|r| r.method != "GET" && r.method != "HEAD" && r.method != "OPTIONS")
        {
            by_file.entry(r.anchor.file.as_str()).or_default().push(r);
        }
        for (file, mut routes) in by_file {
            routes.sort_by_key(|r| r.anchor.line);
            if read(root, file).is_some_and(|t| auth_words().is_match(&t)) {
                continue;
            }
            let list: Vec<String> = routes
                .iter()
                .take(5)
                .map(|r| format!("{} {}", r.method, r.path))
                .collect();
            out.push(Finding {
                fingerprint: format!("open_route|{file}"),
                check: "open_route".into(),
                severity: Severity::Amber,
                title: format!("{} write {} with no sign of auth in {file}", routes.len(), if routes.len() == 1 { "route" } else { "routes" }),
                detail: format!("{}. Guard found nothing about auth, sessions or signatures in this file or in service-wide middleware. If these are meant to be public, dismiss this; otherwise require a signed-in user.", list.join(", ")),
                anchor: routes[0].anchor.clone(),
                node_id: Some(node.id.clone()),
            });
        }
    }
}

fn check_cors(file: &str, text: &str, map: &RepoMap, out: &mut Vec<Finding>) {
    static BARE: OnceLock<Regex> = OnceLock::new();
    static WILD: OnceLock<Regex> = OnceLock::new();
    static REFLECT: OnceLock<Regex> = OnceLock::new();
    static PY: OnceLock<Regex> = OnceLock::new();
    static HEADER: OnceLock<Regex> = OnceLock::new();
    static CRED: OnceLock<Regex> = OnceLock::new();
    let python = file.ends_with(".py");
    if !python && !crate::is_js(file) {
        return;
    }
    let found = if python {
        re(&PY, r#"allow_origins\s*=\s*\[\s*["']\*["']"#).find(text)
    } else {
        re(&BARE, r"\bcors\(\s*\)")
            .find(text)
            .or_else(|| re(&WILD, r#"\borigin\s*:\s*["'`]\*["'`]"#).find(text))
            .or_else(|| re(&REFLECT, r"\borigin\s*:\s*true\b").find(text))
            .or_else(|| {
                re(
                    &HEADER,
                    r#"Access-Control-Allow-Origin["']?\s*[,:]\s*["']\*"#,
                )
                .find(text)
            })
    };
    let Some(m) = found else { return };
    let credentials = re(&CRED, r"credentials\s*[:=]\s*true").is_match(text);
    out.push(Finding {
        fingerprint: format!("cors|{file}"),
        check: "cors".into(),
        severity: if credentials { Severity::Red } else { Severity::Amber },
        title: format!("CORS allows any website in {file}"),
        detail: if credentials {
            "Any website can call this service with a visitor's cookies, and act as them. List the exact sites you trust.".into()
        } else {
            "Any website can call this service from a visitor's browser. That's fine for a public API; otherwise list the exact sites you trust.".into()
        },
        anchor: Anchor { file: file.to_string(), line: line_at(text, m.start()) },
        node_id: node_for(file, map),
    });
}

/// Run every check on a repo. Deterministic for the same files; sorted, worst first.
pub fn check(root: &Path, map: &RepoMap) -> Vec<Finding> {
    let (files, _) = repo_files(root);
    let mut out = Vec::new();
    check_env_files(root, &files, map, &mut out);
    check_rls(root, &files, map, &mut out);
    check_routes(root, &files, map, &mut out);
    for f in &files {
        let Some(text) = read(root, f) else { continue };
        check_secrets(f, &text, map, &mut out);
        check_buckets(f, &text, map, &mut out);
        check_cors(f, &text, map, &mut out);
    }
    out.sort_by(|a, b| (a.severity, &a.fingerprint).cmp(&(b.severity, &b.fingerprint)));
    out.dedup_by(|a, b| a.fingerprint == b.fingerprint);
    out
}
