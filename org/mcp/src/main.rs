//! Standalone `kite-mcp` binary (tests and development). The app serves the
//! same thing from its own executable with `--kite-mcp`.

fn main() {
    kite_mcp::run_stdio();
}
