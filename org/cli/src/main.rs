//! `kite`: see the `org_cli` crate doc.

fn main() {
    std::process::exit(org_cli::run(std::env::args().skip(1).collect()));
}
