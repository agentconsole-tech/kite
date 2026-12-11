//! Print a repo's map, or its Guard findings with `--guard`, without writing anything:
//! `cargo run -p agent-map --example scan -- <repo> [--guard]`.

fn main() {
    let root = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let path = std::path::Path::new(&root);
    match agent_map::scan(path) {
        Ok(map) if std::env::args().any(|a| a == "--guard") => {
            println!(
                "{}",
                serde_json::to_string_pretty(&agent_map::guard::check(path, &map))
                    .unwrap_or_default()
            );
        }
        Ok(map) => print!("{}", agent_map::to_json(&map)),
        Err(e) => eprintln!("{e}"),
    }
}
