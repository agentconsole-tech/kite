//! Scanning real file trees built in a temp folder: what's found, where it's anchored,
//! and that the same files always give the same bytes.

use std::path::{Path, PathBuf};
use std::process::Command;

use agent_map::{scan, to_json, write_map, EdgeEvidence, MapEdge, MapNode, NodeKind, RepoMap};

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn repo(name: &str, files: &[(&str, &str)]) -> Tmp {
    let root = std::env::temp_dir().join(format!("agent-map-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (f, text) in files {
        let p = root.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    Tmp(root)
}

fn node<'a>(m: &'a RepoMap, id: &str) -> &'a MapNode {
    m.nodes.iter().find(|n| n.id == id).unwrap_or_else(|| {
        panic!(
            "no {id} in {:?}",
            m.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
        )
    })
}

fn edge<'a>(m: &'a RepoMap, from: &str, to: &str) -> Option<&'a MapEdge> {
    m.edges.iter().find(|e| e.from == from && e.to == to)
}

fn routes(n: &MapNode) -> Vec<String> {
    n.routes
        .iter()
        .map(|r| {
            format!(
                "{} {} {}:{}",
                r.method, r.path, r.anchor.file, r.anchor.line
            )
        })
        .collect()
}

#[test]
fn a_next_app_with_supabase_and_stripe() {
    let t = repo(
        "next",
        &[
            ("package.json", r#"{ "name": "shop", "dependencies": { "next": "15", "@supabase/supabase-js": "2", "stripe": "16" } }"#),
            ("src/app/api/checkout/route.ts", "import Stripe from 'stripe';\n\nexport async function POST(req) {}\nexport const GET = () => {};\n"),
            ("src/app/(shop)/api/items/[id]/route.ts", "export function DELETE() {}\n"),
            ("src/app/page.tsx", "export default function Page() {}\n"),
            ("src/lib/db.ts", "\nimport { createClient } from \"@supabase/supabase-js\";\n"),
            ("supabase/migrations/001_init.sql", "create table a (id int);\n"),
        ],
    );
    let m = scan(&t.0).unwrap();
    let web = node(&m, "service:root");
    assert_eq!(
        (web.label.as_str(), web.tech.as_str(), web.kind),
        ("shop", "Next.js", NodeKind::Service)
    );
    assert_eq!(
        routes(web),
        [
            "DELETE /api/items/:id src/app/(shop)/api/items/[id]/route.ts:1",
            "GET /api/checkout src/app/api/checkout/route.ts:4",
            "POST /api/checkout src/app/api/checkout/route.ts:3"
        ]
    );
    let stripe = edge(&m, "service:root", "vendor:stripe").unwrap();
    assert_eq!(
        (
            stripe.evidence,
            stripe.anchor.file.as_str(),
            stripe.anchor.line
        ),
        (EdgeEvidence::Imported, "src/app/api/checkout/route.ts", 1)
    );
    let db = edge(&m, "service:root", "store:supabase").unwrap();
    assert_eq!(
        (db.anchor.file.as_str(), db.anchor.line),
        ("src/lib/db.ts", 2)
    );
    assert_eq!(node(&m, "vendor:stripe").kind, NodeKind::Vendor);
}

#[test]
fn a_monorepo_keeps_services_apart() {
    let t = repo(
        "mono",
        &[
            ("package.json", r#"{ "name": "root", "workspaces": ["apps/*"], "devDependencies": { "turbo": "2" } }"#),
            ("apps/web/package.json", r#"{ "name": "@acme/web", "dependencies": { "next": "15" } }"#),
            ("apps/web/pages/api/hello.ts", "export default function h() {}\n"),
            ("apps/web/pages/api/users/index.ts", "export default function h() {}\n"),
            ("apps/web/pages/api/users/[id].ts", "export default function h() {}\n"),
            ("apps/api/package.json", "{\n  \"name\": \"@acme/api\",\n  \"dependencies\": {\n    \"express\": \"5\",\n    \"pg\": \"8\",\n    \"stripe\": \"16\"\n  }\n}\n"),
            ("apps/api/src/index.js", "const { Pool } = require('pg');\nconst app = express();\napp.get('/health', h);\n// app.get('/disabled', h);\nusersRouter.post(\"/users\", h);\n"),
            ("apps/worker/requirements.txt", "fastapi==0.110\n# stripe\nasyncpg>=0.29\n"),
            ("apps/worker/main.py", "from asyncpg import connect\n\n@app.get(\"/jobs\")\nasync def jobs(): ...\n\n@router.post('/jobs/{id}')\nasync def j(): ...\n"),
        ],
    );
    let m = scan(&t.0).unwrap();
    assert_eq!(
        m.nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Service)
            .count(),
        3,
        "the workspace root isn't a service"
    );
    assert_eq!(
        routes(node(&m, "service:apps/web"))
            .iter()
            .map(|r| r.split(' ').nth(1).unwrap())
            .collect::<Vec<_>>(),
        ["/api/hello", "/api/users", "/api/users/:id"]
    );
    assert_eq!(
        routes(node(&m, "service:apps/api")),
        [
            "GET /health apps/api/src/index.js:3",
            "POST /users apps/api/src/index.js:5"
        ],
        "commented-out routes don't count"
    );
    assert_eq!(
        routes(node(&m, "service:apps/worker")),
        [
            "GET /jobs apps/worker/main.py:3",
            "POST /jobs/{id} apps/worker/main.py:6"
        ]
    );
    assert_eq!(node(&m, "service:apps/worker").tech, "FastAPI");

    assert_eq!(
        edge(&m, "service:apps/api", "store:postgres")
            .unwrap()
            .evidence,
        EdgeEvidence::Imported
    );
    let stripe = edge(&m, "service:apps/api", "vendor:stripe").unwrap();
    assert_eq!(
        (stripe.evidence, stripe.anchor.line),
        (EdgeEvidence::Declared, 6),
        "declared only, anchored at its manifest line"
    );
    assert_eq!(
        edge(&m, "service:apps/worker", "store:postgres")
            .unwrap()
            .anchor
            .file,
        "apps/worker/main.py"
    );
    assert!(
        edge(&m, "service:apps/web", "store:postgres").is_none(),
        "one service's imports aren't another's"
    );
    assert!(
        edge(&m, "service:apps/worker", "vendor:stripe").is_none(),
        "a comment in requirements isn't a dependency"
    );
}

#[test]
fn only_real_imports_count() {
    let t = repo(
        "imports",
        &[
            ("package.json", r#"{ "dependencies": { "express": "5" } }"#),
            ("a.js", "// mentions pg and stripe in words\nconst s = 'stripe';\nimport x from 'pg-promise';\nimport y from './stripe';\n"),
        ],
    );
    let m = scan(&t.0).unwrap();
    assert_eq!(m.nodes.len(), 1, "{:?}", m.nodes);
}

#[test]
fn ignored_and_dependency_files_are_skipped() {
    let t = repo(
        "ignore",
        &[
            (
                "package.json",
                r#"{ "name": "x", "dependencies": { "express": "5" } }"#,
            ),
            (".gitignore", "generated/\n"),
            (
                "node_modules/stripe/package.json",
                r#"{ "name": "stripe", "dependencies": { "next": "1" } }"#,
            ),
            ("node_modules/foo/index.js", "import 'stripe';\n"),
            ("generated/a.js", "import 'stripe';\n"),
            ("src/b.js", "app.get('/ok', h);\n"),
        ],
    );
    // In a git repo, ignore rules apply.
    Command::new("git")
        .arg("-C")
        .arg(&t.0)
        .args(["init", "-q"])
        .status()
        .unwrap();
    let m = scan(&t.0).unwrap();
    assert_eq!(m.nodes.len(), 1, "{:?}", m.nodes);
    assert_eq!(m.nodes[0].routes.len(), 1);
    // Outside git, dependency folders are still skipped.
    std::fs::remove_dir_all(t.0.join(".git")).unwrap();
    std::fs::remove_dir_all(t.0.join("generated")).unwrap();
    assert_eq!(scan(&t.0).unwrap().nodes.len(), 1);
}

#[test]
fn links_broken_files_and_no_stack_dont_stop_a_scan() {
    let t = repo(
        "odd",
        &[
            ("package.json", "{ not json"),
            ("README.md", "hi"),
            ("binary.js", ""),
        ],
    );
    std::fs::write(t.0.join("binary.js"), [0xff, 0xfe, 0x00]).unwrap();
    std::os::unix::fs::symlink("/etc/hosts", t.0.join("hosts.js")).unwrap();
    let m = scan(&t.0).unwrap();
    assert!(m.nodes.is_empty() && m.edges.is_empty());
    assert!(scan(Path::new("/definitely/not/here")).is_err());
}

#[test]
fn output_is_deterministic_and_holds_no_file_contents() {
    let secret = "sk_live_should_never_appear_4242";
    let files = [
        (
            "package.json",
            r#"{ "name": "x", "dependencies": { "express": "5", "stripe": "16" } }"#.to_string(),
        ),
        (
            "a.js",
            format!(
                "import Stripe from 'stripe';\nconst key = '{secret}';\napp.post('/pay', h);\n"
            ),
        ),
        (".env", format!("STRIPE={secret}\n")),
    ];
    let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (*a, b.as_str())).collect();
    let t = repo("det", &refs);
    let one = scan(&t.0).unwrap();
    let two = scan(&t.0).unwrap();
    assert_eq!(to_json(&one), to_json(&two));
    assert!(!to_json(&one).contains(secret));

    let state = std::env::temp_dir().join(format!("agent-map-state-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let (path, changed) = write_map(&state, &one).unwrap();
    assert!(changed && path.ends_with("map.json"));
    assert!(
        !write_map(&state, &two).unwrap().1,
        "same map: the file isn't touched"
    );
    assert_eq!(scan(&t.0).unwrap(), one, "the map doesn't scan itself");
    let back: RepoMap = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(back, one);
    std::fs::remove_dir_all(&state).unwrap();
}

#[test]
fn a_linked_state_folder_is_refused() {
    let t = repo("link", &[("package.json", "{}")]);
    let outside = t.0.join("../agent-map-outside");
    std::fs::create_dir_all(&outside).unwrap();
    let state = t.0.join("state");
    std::os::unix::fs::symlink(&outside, &state).unwrap();
    let m = scan(&t.0).unwrap();
    assert!(write_map(&state, &m).is_err());
    assert!(!outside.join("map.json").exists());
    std::fs::remove_dir_all(outside).unwrap();
}

#[test]
fn test_and_example_code_says_nothing_about_the_system() {
    let t = repo(
        "tests",
        &[
            (
                "package.json",
                r#"{ "name": "x", "dependencies": { "express": "5" } }"#,
            ),
            ("src/a.js", "app.get('/real', h);\n"),
            ("src/a.test.js", "import 'stripe';\napp.get('/fake', h);\n"),
            ("tests/b.js", "import 'pg';\n"),
            ("src/__fixtures__/c.js", "import 'pg';\n"),
            (
                "examples/demo/package.json",
                r#"{ "name": "demo", "dependencies": { "next": "15" } }"#,
            ),
            ("app/test_api.py", "import redis\n"),
        ],
    );
    let m = scan(&t.0).unwrap();
    assert_eq!(
        m.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
        ["service:root"]
    );
    assert_eq!(routes(&m.nodes[0]), ["GET /real src/a.js:1"]);
}

#[test]
fn a_service_uses_what_its_workspace_packages_use() {
    let t = repo(
        "workspace",
        &[
            (
                "apps/api/package.json",
                r#"{ "name": "api", "dependencies": { "express": "5", "@acme/core": "*" } }"#,
            ),
            ("apps/api/index.js", "app.get('/x', h);\n"),
            (
                "apps/web/package.json",
                r#"{ "name": "web", "dependencies": { "next": "15" } }"#,
            ),
            (
                "packages/core/package.json",
                r#"{ "name": "@acme/core", "dependencies": { "@acme/db": "*" } }"#,
            ),
            (
                "packages/db/package.json",
                r#"{ "name": "@acme/db", "dependencies": { "postgres": "3", "@acme/core": "*" } }"#,
            ),
            (
                "packages/db/src/client.ts",
                "\nimport postgres from 'postgres';\n",
            ),
        ],
    );
    let m = scan(&t.0).unwrap();
    let e = edge(&m, "service:apps/api", "store:postgres")
        .expect("through two packages, and a cycle ends");
    assert_eq!(
        (e.evidence, e.anchor.file.as_str(), e.anchor.line),
        (EdgeEvidence::Imported, "packages/db/src/client.ts", 2)
    );
    assert!(
        edge(&m, "service:apps/web", "store:postgres").is_none(),
        "web doesn't depend on it"
    );
}

#[test]
fn a_store_used_only_by_a_library_still_shows_up() {
    let t = repo(
        "orphan",
        &[
            (
                "packages/db/package.json",
                r#"{ "name": "db", "dependencies": { "mongoose": "8" } }"#,
            ),
            ("packages/db/i.js", "require('mongoose');\n"),
        ],
    );
    let m = scan(&t.0).unwrap();
    assert_eq!(
        node(&m, "store:mongodb").anchors[0].file,
        "packages/db/i.js"
    );
    assert!(m.edges.is_empty());
}

#[test]
fn prisma_on_postgres_counts_and_on_sqlite_doesnt() {
    let t = repo(
        "prisma",
        &[
            ("package.json", r#"{ "dependencies": { "express": "5" } }"#),
            (
                "prisma/schema.prisma",
                "datasource db {\n  provider = \"postgresql\"\n}\n",
            ),
        ],
    );
    assert_eq!(
        node(&scan(&t.0).unwrap(), "store:postgres").anchors[0].line,
        2
    );
    let s = repo(
        "prisma2",
        &[
            ("package.json", r#"{ "dependencies": { "express": "5" } }"#),
            (
                "prisma/schema.prisma",
                "datasource db {\n  provider = \"sqlite\"\n}\n",
            ),
        ],
    );
    assert_eq!(scan(&s.0).unwrap().nodes.len(), 1);
}

#[test]
fn a_link_cant_make_the_scan_read_outside_the_repo() {
    let outside = repo(
        "outside",
        &[(
            "secret.js",
            "import Stripe from 'stripe';\napp.post('/outside', h);\n",
        )],
    );
    let t = repo(
        "linked",
        &[(
            "package.json",
            r#"{ "name": "x", "dependencies": { "express": "5" } }"#,
        )],
    );
    std::os::unix::fs::symlink(outside.0.join("secret.js"), t.0.join("link.js")).unwrap();
    // In git, because `git ls-files` lists links where the plain walk skips them.
    Command::new("git")
        .arg("-C")
        .arg(&t.0)
        .args(["init", "-q"])
        .status()
        .unwrap();
    assert!(
        agent_map::repo_files(&t.0)
            .0
            .contains(&"link.js".to_string()),
        "the link really is offered to the reader"
    );
    let m = scan(&t.0).unwrap();
    assert_eq!(m.nodes.len(), 1, "{:?}", m.nodes);
    assert!(m.nodes[0].routes.is_empty());
}

#[test]
fn diff_sees_real_changes_and_ignores_moved_code() {
    let t = repo(
        "diff",
        &[
            (
                "package.json",
                r#"{ "name": "x", "dependencies": { "express": "5" } }"#,
            ),
            ("a.js", "app.post('/pay', h);\napp.get('/old', h);\n"),
        ],
    );
    let before = scan(&t.0).unwrap();
    assert!(agent_map::diff(&before, &before).is_empty());
    std::fs::write(
        t.0.join("a.js"),
        "\n\napp.post('/pay', h);\napp.get('/old', h);\n",
    )
    .unwrap();
    assert!(
        agent_map::diff(&before, &scan(&t.0).unwrap()).is_empty(),
        "moved isn't changed"
    );

    std::fs::write(
        t.0.join("package.json"),
        r#"{ "name": "x", "dependencies": { "express": "5", "stripe": "16" } }"#,
    )
    .unwrap();
    std::fs::write(
        t.0.join("a.js"),
        "import S from 'stripe';\napp.post('/pay', h);\napp.post('/new', h);\n",
    )
    .unwrap();
    let after = scan(&t.0).unwrap();
    let d = agent_map::diff(&before, &after);
    assert_eq!(d.added_nodes, ["vendor:stripe"]);
    assert_eq!(d.added_edges, [("x".to_string(), "Stripe".to_string())]);
    assert_eq!(
        d.added_routes,
        [("service:root".to_string(), "POST /new".to_string())]
    );
    assert_eq!(
        d.removed_routes,
        [("x".to_string(), "GET /old".to_string())]
    );
    let back = agent_map::diff(&after, &before);
    assert_eq!(
        (back.removed_nodes.as_slice(), back.removed_edges.len()),
        (["Stripe".to_string()].as_slice(), 1)
    );
}

#[test]
fn head_follows_commits_and_is_absent_outside_git() {
    let t = repo("head", &[("a.txt", "1")]);
    assert_eq!(agent_map::head_commit(&t.0), None);
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .arg("-C")
            .arg(&t.0)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    git(&["init", "-q"]);
    assert_eq!(agent_map::head_commit(&t.0), None, "no commit yet");
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=a",
        "-c",
        "user.email=a@b.c",
        "commit",
        "-qm",
        "one",
    ]);
    let one = agent_map::head_commit(&t.0).unwrap();
    std::fs::write(t.0.join("a.txt"), "2").unwrap();
    git(&[
        "-c",
        "user.name=a",
        "-c",
        "user.email=a@b.c",
        "commit",
        "-qam",
        "two",
    ]);
    assert_ne!(agent_map::head_commit(&t.0).unwrap(), one);
}

#[test]
fn vendors_share_the_dependency_column_so_lines_never_cross_a_box() {
    let node = |id: &str, kind| MapNode {
        id: id.into(),
        kind,
        label: id.into(),
        tech: id.into(),
        path: String::new(),
        anchors: Vec::new(),
        routes: Vec::new(),
        x: 0,
        y: 0,
    };
    let mut nodes = vec![
        node("vendor:stripe", NodeKind::Vendor),
        node("store:mongodb", NodeKind::Store),
        node("service:.", NodeKind::Service),
        node("store:postgres", NodeKind::Store),
    ];
    agent_map::lay_out(&mut nodes);
    let at: Vec<(&str, i32, i32)> = nodes.iter().map(|n| (n.id.as_str(), n.x, n.y)).collect();
    assert_eq!(
        at,
        vec![
            ("service:.", 0, 0),
            ("store:mongodb", 320, 0),
            ("store:postgres", 320, 110),
            ("vendor:stripe", 320, 220),
        ]
    );
}
