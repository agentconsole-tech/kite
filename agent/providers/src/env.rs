//! Locating CLIs the way the user's terminal would (see the crate doc for
//! why a GUI app can't just use its own `PATH`).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Marker wrapped around the printed PATH so noise from shell rc files
/// (greetings, nvm messages) can't be mistaken for it.
const MARK: &str = "__KITE_PATH__";

/// How long the user's shell gets to start. rc files that take longer are
/// unusual; we fall back to the process PATH rather than hang the UI.
const SHELL_TIMEOUT: Duration = Duration::from_secs(5);

/// Dirs agent CLIs commonly install into, searched after `PATH`.
const EXTRA_DIRS: &[&str] = &[
    "~/.claude/local",
    "~/.local/bin",
    "~/.npm-global/bin",
    "/opt/homebrew/bin",
    "/usr/local/bin",
];

/// The `PATH` an interactive login shell sees, or `None` if the shell
/// couldn't be run or didn't answer in time. Runs `$SHELL -ilc` (zsh by
/// default) so `.zprofile` *and* `.zshrc` (where nvm usually lives) load.
pub fn login_shell_path() -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let mut child = Command::new(shell)
        .args(["-ilc", &format!("printf '{MARK}%s{MARK}' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let deadline = Instant::now() + SHELL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    extract_marked(&String::from_utf8_lossy(&out.stdout))
}

/// Pull the value between the two markers.
fn extract_marked(s: &str) -> Option<String> {
    let start = s.find(MARK)? + MARK.len();
    let end = start + s[start..].find(MARK)?;
    let v = &s[start..end];
    (!v.is_empty()).then(|| v.to_string())
}

/// Best `PATH` for running CLIs: the login shell's, joined with this
/// process's own (deduplicated, login shell first).
pub fn effective_path() -> String {
    let own = std::env::var("PATH").unwrap_or_default();
    let mut dirs: Vec<String> = Vec::new();
    for d in login_shell_path()
        .unwrap_or_default()
        .split(':')
        .chain(own.split(':'))
    {
        if !d.is_empty() && !dirs.iter().any(|x| x == d) {
            dirs.push(d.to_string());
        }
    }
    dirs.join(":")
}

/// First executable named `name` in `path` or the common install dirs.
pub fn find_binary(name: &str, path: &str) -> Option<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    path.split(':')
        .map(PathBuf::from)
        .chain(
            EXTRA_DIRS
                .iter()
                .map(|d| PathBuf::from(d.replacen('~', &home, 1))),
        )
        .map(|dir| dir.join(name))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_path_between_markers_ignoring_rc_noise() {
        let out = format!("Welcome!\nnvm loaded\n{MARK}/a:/b{MARK}");
        assert_eq!(extract_marked(&out).as_deref(), Some("/a:/b"));
        assert_eq!(extract_marked("no markers"), None);
    }

    #[test]
    fn finds_executables_and_skips_plain_files() {
        let dir = std::env::temp_dir().join(format!("kite-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("tool");
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        let plain = dir.join("notes");
        std::fs::write(&plain, "x").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path = dir.to_string_lossy();
        assert_eq!(find_binary("tool", &path), Some(exe));
        assert_eq!(find_binary("notes", &path), None);
    }

    #[test]
    fn login_shell_path_is_nonempty_on_a_dev_machine() {
        // Smoke test: the real shell answers within the timeout.
        let p = login_shell_path().expect("shell should report a PATH");
        assert!(p.contains('/'), "{p}");
    }
}
