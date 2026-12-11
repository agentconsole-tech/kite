// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Org agents get Kite's tools from this same (signed) executable: the
    // engine's per-run MCP config launches `Kite --kite-mcp`, which serves
    // MCP on stdio and exits without starting the app.
    if std::env::args().nth(1).as_deref() == Some("--kite-mcp") {
        kite_mcp::run_stdio();
        return;
    }
    // The kite CLI from the same executable: `Kite --kite task list`.
    if std::env::args().nth(1).as_deref() == Some("--kite") {
        std::process::exit(org_cli::run(std::env::args().skip(2).collect()));
    }
    app_lib::run()
}
