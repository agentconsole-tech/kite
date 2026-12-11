//! Guard on real file trees: what it catches, what it leaves alone, and that a
//! finding never carries a secret's value.

use std::path::PathBuf;
use std::process::Command;

use agent_map::guard::{check, Finding, Severity};
use agent_map::scan;

// Assembled at run time, so these files hold nothing shaped like a real key for
// secret scanners (GitHub push protection, say) to stop on.
fn live_key() -> String {
    format!("{}_{}_{}", "sk", "live", "51Hq7xKd2mPz9LwT4vN8bRc")
}

fn aws_key() -> String {
    format!("{}{}", "AKIA", "QZ7WPL2KXN4TRM8V")
}

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn repo(name: &str, files: &[(&str, &str)]) -> Tmp {
    let root = std::env::temp_dir().join(format!("agent-guard-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (f, text) in files {
        let p = root.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    Tmp(root)
}

fn run(t: &Tmp) -> Vec<Finding> {
    check(&t.0, &scan(&t.0).unwrap())
}

fn one<'a>(f: &'a [Finding], check_name: &str) -> &'a Finding {
    let hits: Vec<&Finding> = f.iter().filter(|x| x.check == check_name).collect();
    assert_eq!(hits.len(), 1, "{check_name}: {f:#?}");
    hits[0]
}

fn git(t: &Tmp, args: &[&str]) {
    assert!(Command::new("git")
        .arg("-C")
        .arg(&t.0)
        .args(args)
        .status()
        .unwrap()
        .success());
}

#[test]
fn secrets_are_reported_without_their_value() {
    let key = live_key();
    let key = key.as_str();
    let aws = aws_key();
    let aws = aws.as_str();
    let text = format!("\nconst k = '{key}';\nconst a = '{aws}';\n");
    let t = repo(
        "secret",
        &[
            (
                "package.json",
                r#"{ "name": "x", "dependencies": { "express": "5" } }"#,
            ),
            ("src/pay.js", &text),
        ],
    );
    let f = run(&t);
    let stripe = f.iter().find(|x| x.title.starts_with("Stripe")).unwrap();
    assert_eq!(
        (
            stripe.severity,
            stripe.anchor.line,
            stripe.node_id.as_deref()
        ),
        (Severity::Red, 2, Some("service:root"))
    );
    assert_eq!(f.iter().filter(|x| x.check == "secret").count(), 2);
    let all = serde_json::to_string(&f).unwrap();
    assert!(
        !all.contains(key) && !all.contains(aws) && !all.contains(&key[8..18]),
        "{all}"
    );
}

#[test]
fn placeholders_test_keys_and_templates_are_quiet() {
    let live = live_key();
    let t = repo(
        "quiet",
        &[
            (".env.example", &format!("STRIPE={live}\n")),
            ("a.js", &format!("const a = 'sk_test_{}';\nconst b = '{}EXAMPLE';\nconst c = '{}xxxxxxxxxxxxxxxxxxxx';\nconst d = '-----BEGIN PRIVATE KEY-----';\n", "51Hq7xKd2mPz9LwT4", "AKIAIOSFODNN7", "sk_live_")),
            ("tests/fixture.js", &format!("const k = '{live}';\n")),
            ("src/lib.rs", &format!("fn f() {{}}\n#[cfg(test)]\nmod t {{ const K: &str = \"{live}\"; }}\n")),
        ],
    );
    assert_eq!(run(&t), []);
}

#[test]
fn a_real_private_key_is_found_and_a_key_in_shipped_rust_too() {
    let body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7";
    let pem = format!("-----BEGIN {} KEY-----\n{body}\n", "PRIVATE");
    let t = repo(
        "pem",
        &[
            ("k.pem", &pem),
            (
                "src/main.rs",
                &format!(
                    "const K: &str = \"{}\";\n#[cfg(test)]\nmod t {{}}\n",
                    live_key()
                ),
            ),
        ],
    );
    let f = run(&t);
    assert_eq!(
        f.iter().filter(|x| x.check == "secret").count(),
        2,
        "{f:#?}"
    );
    assert!(!serde_json::to_string(&f).unwrap().contains(body));
}

#[test]
fn committed_env_files_are_judged_by_their_names() {
    let t = repo(
        "envnames",
        &[
            (
                ".env.development",
                "VITE_APP_NAME=shop\nVITE_URL=http://x\n",
            ),
            (".env.production", "API_SECRET=abc\n"),
            (".env.staging", "# API_TOKEN=\nDB_PASSWORD=\n"),
        ],
    );
    git(&t, &["init", "-q"]);
    git(&t, &["add", "."]);
    let f = run(&t);
    let by = |file: &str| f.iter().find(|x| x.anchor.file == file).unwrap().severity;
    assert_eq!(
        (
            by(".env.development"),
            by(".env.production"),
            by(".env.staging")
        ),
        (Severity::Amber, Severity::Red, Severity::Amber)
    );
}

#[test]
fn env_files_committed_or_merely_unignored() {
    let t = repo(
        "env",
        &[
            (".env", "API_SECRET=1\n"),
            ("apps/web/.env.local", "B=2\n"),
            (".env.example", "A=\n"),
        ],
    );
    assert_eq!(run(&t), [], "outside git there is no commit to speak of");
    git(&t, &["init", "-q"]);
    git(&t, &["add", ".env"]);
    let f = run(&t);
    let committed = f.iter().find(|x| x.anchor.file == ".env").unwrap();
    assert_eq!(
        (committed.severity, committed.check.as_str()),
        (Severity::Red, "env_committed")
    );
    let loose = f
        .iter()
        .find(|x| x.anchor.file == "apps/web/.env.local")
        .unwrap();
    assert_eq!(loose.severity, Severity::Amber);
    assert_eq!(f.len(), 2, "{f:#?}");
    std::fs::write(t.0.join(".gitignore"), "apps/web/.env.local\n").unwrap();
    assert_eq!(run(&t).len(), 1, "ignored now");
}

#[test]
fn row_level_security_follows_the_migrations_in_order() {
    let t = repo(
        "rls",
        &[
            ("supabase/migrations/001.sql", "-- create table commented_out (id int);\ncreate table public.profiles (id int);\nCREATE TABLE IF NOT EXISTS orders (id int);\ncreate table private.audit (id int);\ncreate table secure (id int);\nalter table secure enable row level security;\ncreate table temp_thing (id int);\n"),
            ("supabase/migrations/002.sql", "ALTER TABLE ONLY public.orders ENABLE ROW LEVEL SECURITY;\ndrop table temp_thing;\ncreate table flipped (id int);\nalter table flipped enable row level security;\n"),
            ("supabase/migrations/003.sql", "alter table flipped disable row level security;\n"),
        ],
    );
    let f = run(&t);
    let titles: Vec<&str> = f
        .iter()
        .filter(|x| x.check == "rls")
        .map(|x| x.title.as_str())
        .collect();
    assert_eq!(
        titles,
        [
            "Table flipped has no row level security",
            "Table profiles has no row level security"
        ]
    );
    let p = f.iter().find(|x| x.fingerprint == "rls|profiles").unwrap();
    assert_eq!(
        (p.anchor.file.as_str(), p.anchor.line, p.node_id.as_deref()),
        ("supabase/migrations/001.sql", 2, Some("store:supabase"))
    );
}

#[test]
fn public_buckets_in_sql_config_and_code() {
    let t = repo(
        "bucket",
        &[
            ("supabase/migrations/001.sql", "insert into storage.buckets (id, name, public) values ('avatars', 'avatars', true);\ninsert into storage.buckets (id, name, public) values ('private', 'private', false);\n"),
            ("supabase/config.toml", "[storage.buckets.logos]\nfile_size_limit = \"5MB\"\npublic = true\n\n[storage.buckets.docs]\npublic = false\n"),
            ("src/a.js", "await s.storage.createBucket('uploads', { public: true });\nawait s.storage.createBucket('safe', { public: false });\n"),
        ],
    );
    let mut names: Vec<String> = run(&t)
        .iter()
        .filter(|x| x.check == "public_bucket")
        .map(|x| x.fingerprint.clone())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "public_bucket|avatars",
            "public_bucket|logos",
            "public_bucket|uploads"
        ]
    );
}

#[test]
fn write_routes_need_some_sign_of_auth() {
    let t = repo(
        "routes",
        &[
            (
                "package.json",
                r#"{ "name": "x", "dependencies": { "express": "5" } }"#,
            ),
            (
                "open.js",
                "app.post('/a', h);\napp.delete('/b', h);\napp.get('/c', h);\n",
            ),
            ("reads.js", "app.get('/d', h);\n"),
            ("guarded.js", "app.post('/e', requireAuth, h);\n"),
            (
                "hook.js",
                "const e = stripe.webhooks.constructEvent(b, s, k);\napp.post('/hook', h);\n",
            ),
        ],
    );
    let f = run(&t);
    let r = one(&f, "open_route");
    assert_eq!(
        (r.fingerprint.as_str(), r.severity, r.anchor.line),
        ("open_route|open.js", Severity::Amber, 1)
    );
    assert!(
        r.title.starts_with("2 write routes")
            && r.detail.contains("POST /a")
            && r.detail.contains("DELETE /b"),
        "{r:?}"
    );
}

#[test]
fn service_wide_auth_clears_the_whole_service() {
    for (file, text) in [
        ("server.js", "app.use(requireAuth);\n"),
        ("middleware.ts", "export default clerkMiddleware();\n"),
    ] {
        let t = repo(
            "wide",
            &[
                (
                    "package.json",
                    r#"{ "name": "x", "dependencies": { "express": "5" } }"#,
                ),
                ("r.js", "app.post('/a', h);\n"),
                (file, text),
            ],
        );
        assert!(!run(&t).iter().any(|x| x.check == "open_route"), "{file}");
    }
    let py = repo(
        "widepy",
        &[
            ("requirements.txt", "fastapi\n"),
            (
                "main.py",
                "app = FastAPI(dependencies=[Depends(verify_token)])\n",
            ),
            ("r.py", "@router.post('/a')\ndef a(): ...\n"),
        ],
    );
    assert!(!run(&py).iter().any(|x| x.check == "open_route"));
    let open = repo(
        "openpy",
        &[
            ("requirements.txt", "fastapi\n"),
            ("r.py", "@router.post('/a')\ndef a(): ...\n"),
        ],
    );
    assert_eq!(one(&run(&open), "open_route").anchor.line, 1);
}

#[test]
fn cors_is_worse_with_credentials() {
    let cases = [
        ("a.js", "app.use(cors());\n", Severity::Amber),
        ("a.js", "cors({ origin: '*' });\n", Severity::Amber),
        (
            "a.js",
            "cors({ origin: true, credentials: true });\n",
            Severity::Red,
        ),
        (
            "a.js",
            "res.setHeader('Access-Control-Allow-Origin', '*');\n",
            Severity::Amber,
        ),
        (
            "a.py",
            "add(CORSMiddleware, allow_origins=[\"*\"], allow_credentials=True)\n",
            Severity::Red,
        ),
    ];
    for (file, text, severity) in cases {
        let t = repo("cors", &[(file, text)]);
        assert_eq!(one(&run(&t), "cors").severity, severity, "{text}");
    }
    let t = repo(
        "cors2",
        &[("a.js", "cors({ origin: ['https://me.com'] });\n")],
    );
    assert_eq!(run(&t), []);
}

#[test]
fn fingerprints_survive_moved_code_and_output_repeats() {
    let aws = aws_key();
    let t = repo("stable", &[("a.js", &format!("const k = '{aws}';\n"))]);
    let first = run(&t);
    std::fs::write(t.0.join("a.js"), format!("\n\n\nconst k = '{aws}';\n")).unwrap();
    let second = run(&t);
    assert_eq!(first[0].fingerprint, second[0].fingerprint);
    assert_ne!(first[0].anchor.line, second[0].anchor.line);
    assert_eq!(second, run(&t));
}
