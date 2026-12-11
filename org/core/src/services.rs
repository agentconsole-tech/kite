//! Workspace services (`workspaces/services`): dev servers and
//! other long-running commands started in a task's worktree, watched, and
//! stopped. Pure: the command check, finding the URL a server prints, and
//! service states. The engine runs them through a supervised port, so a
//! service dies with Kite like every other child process.

use serde::{Deserialize, Serialize};

use crate::{OrgError, Result};

/// Longest command line, in characters.
pub const MAX_COMMAND: usize = 500;

/// Where a service stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceStatus {
    Running,
    Stopped,
    /// Exited on its own.
    Exited,
    Failed,
}

impl ServiceStatus {
    /// As stored.
    pub fn as_str(self) -> &'static str {
        match self {
            ServiceStatus::Running => "running",
            ServiceStatus::Stopped => "stopped",
            ServiceStatus::Exited => "exited",
            ServiceStatus::Failed => "failed",
        }
    }

    /// From storage.
    pub fn parse(s: &str) -> Self {
        match s {
            "running" => ServiceStatus::Running,
            "stopped" => ServiceStatus::Stopped,
            "failed" => ServiceStatus::Failed,
            _ => ServiceStatus::Exited,
        }
    }
}

/// Check a service's name and command (one line, bounded).
pub fn check_service(name: &str, command: &str) -> Result<(String, String)> {
    let n = name.trim();
    let c = command.trim();
    if n.is_empty() || n.chars().count() > 60 {
        return Err(OrgError::invalid(
            "Name the service (up to 60 characters), e.g. web",
        ));
    }
    if c.is_empty() || c.chars().count() > MAX_COMMAND || c.contains('\n') {
        return Err(OrgError::invalid(
            "The command is one line, e.g. npm run dev",
        ));
    }
    Ok((n.to_string(), c.to_string()))
}

/// The first local URL in a line of output (`http://localhost:5173/`, `http://127.0.0.1:3000`).
pub fn find_url(line: &str) -> Option<String> {
    for scheme in ["http://", "https://"] {
        let mut from = 0;
        while let Some(i) = line[from..].find(scheme).map(|i| i + from) {
            let url: String = line[i..]
                .chars()
                .take_while(|c| !c.is_whitespace() && !"\"'<>)]".contains(*c))
                .collect();
            let host = url[scheme.len()..].split(['/', ':']).next().unwrap_or("");
            if ["localhost", "127.0.0.1", "0.0.0.0", "[::1]"].contains(&host) {
                return Some(
                    url.trim_end_matches(['.', ','])
                        .replace("0.0.0.0", "localhost"),
                );
            }
            from = i + scheme.len();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_urls_are_found_in_output() {
        assert_eq!(
            find_url("  ➜  Local:   http://localhost:5173/").as_deref(),
            Some("http://localhost:5173/")
        );
        assert_eq!(
            find_url("ready on http://0.0.0.0:3000.").as_deref(),
            Some("http://localhost:3000")
        );
        assert_eq!(
            find_url("docs at https://vitejs.dev, local http://127.0.0.1:8080").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(find_url("no url here"), None);
    }

    #[test]
    fn commands_are_one_bounded_line() {
        assert!(check_service("web", "npm run dev").is_ok());
        assert!(check_service("", "x").is_err() && check_service("w", "a\nb").is_err());
        assert_eq!(ServiceStatus::parse("running"), ServiceStatus::Running);
    }
}
