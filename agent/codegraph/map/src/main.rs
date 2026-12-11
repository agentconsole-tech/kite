//! `codegraph-map` CLI: project an indexed repository into the Map shape.

use std::path::{Path, PathBuf};

use codegraph_map::project_repo;
use codegraph_store::SqliteStore;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(db) = flag(&args, "--db") else {
        eprintln!("usage: codegraph-map --db <db> --org <id> --root <repo> [--write DIR]");
        std::process::exit(2);
    };
    let Some(org) = flag(&args, "--org") else {
        std::process::exit(2);
    };
    let Some(root) = flag(&args, "--root") else {
        std::process::exit(2);
    };
    // `DIR` is the repository's Kite state folder, never the checkout.
    let write = flag(&args, "--write");
    let store = SqliteStore::open(&PathBuf::from(db)).unwrap_or_else(|error| {
        eprintln!("open store: {error}");
        std::process::exit(1);
    });
    let root = PathBuf::from(root);
    match project_repo(&store, &org, &root) {
        Ok(map) => {
            if let Some(dir) = write {
                match agent_map::write_map(Path::new(&dir), &map) {
                    Ok((path, changed)) => eprintln!("wrote {} ({changed})", path.display()),
                    Err(error) => {
                        eprintln!("write map: {error}");
                        std::process::exit(1);
                    }
                }
            }
            println!("{}", serde_json::to_string_pretty(&map).unwrap_or_default());
        }
        Err(error) => {
            eprintln!("project: {error}");
            std::process::exit(1);
        }
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
}
