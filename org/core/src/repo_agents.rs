//! Repo agents: an agent bound to **one repository inside a project**, keeping
//! its own knowledge of that repository across tasks. Kite-native (no V1 org
//! equivalent); built beside ordinary agents, which it never changes.
//!
//! A project can point at an umbrella folder holding several repositories (a
//! finance system with `ledger-api/`, `payments-svc/`, `web/`). A repo agent
//! owns one of them (`repo` is its path relative to the project folder, `.`
//! when the project folder is the repository): its task worktrees are made from
//! that repository only, and every prompt carries its **repo knowledge**, a
//! document it rewrites with `repo_knowledge_write` as it learns. The knowledge
//! records the commit it was written at, so a later prompt can say how far the
//! code has moved since.
//!
//! This module holds the pure parts: the path rule, the knowledge cap and
//! check, the agent's standing instructions, the study task, and the prompt
//! block. No I/O.

use crate::error::{OrgError, Result};

/// Longest repo knowledge, in characters. Over the cap is refused, never cut.
pub const MAX_KNOWLEDGE_CHARS: usize = 24_000;

/// The sections a repo agent's knowledge starts from (the study task asks for them).
pub const KNOWLEDGE_SECTIONS: &[&str] = &[
    "Purpose",
    "Architecture",
    "Commands (build, test, run, lint)",
    "Conventions",
    "Where things live",
    "Contracts with other repos",
    "Gotchas",
    "Recent changes",
];

/// Check a repository path relative to its project folder and return it
/// normalized: `.` for the project folder itself, otherwise `a/b` with no
/// leading `./`, no trailing `/`, no `..`, nothing absolute and no part that
/// starts with `-` (it's handed to git as a folder).
pub fn check_repo_path(repo: &str) -> Result<String> {
    let trimmed = repo.trim().trim_end_matches('/');
    let trimmed = trimmed.strip_prefix("./").unwrap_or(trimmed);
    if trimmed.is_empty() || trimmed == "." {
        return Ok(".".into());
    }
    if trimmed.starts_with('/') || trimmed.contains('\\') {
        return Err(OrgError::invalid(
            "Name the repository by its folder inside the project, like `ledger-api`",
        ));
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == ".." || p.starts_with('-'))
    {
        return Err(OrgError::invalid(format!(
            "`{repo}` isn't a folder inside the project"
        )));
    }
    Ok(parts.join("/"))
}

/// A short display name for a repository: its last folder, or the project's
/// name when the project folder is the repository.
pub fn repo_label<'a>(repo: &'a str, project_name: &'a str) -> &'a str {
    if repo == "." {
        project_name
    } else {
        repo.rsplit('/').next().unwrap_or(repo)
    }
}

/// Trim knowledge and refuse it over [`MAX_KNOWLEDGE_CHARS`].
pub fn clean_knowledge(body: &str) -> Result<String> {
    let body = body.trim();
    let n = body.chars().count();
    if n > MAX_KNOWLEDGE_CHARS {
        return Err(OrgError::invalid(format!(
            "Repo knowledge is limited to {MAX_KNOWLEDGE_CHARS} characters (this is {n}); keep what a newcomer needs and drop the rest"
        )));
    }
    Ok(body.to_string())
}

/// The capabilities line other agents read in `team_list`, so the router and
/// managers send this repository's work to its agent.
pub fn capabilities(repo_label: &str, project_name: &str, focus: Option<&str>) -> String {
    let mut out = format!(
        "Owns the `{repo_label}` repository in the {project_name} project: give it any work in that repository."
    );
    if let Some(f) = focus.map(str::trim).filter(|f| !f.is_empty()) {
        out.push(' ');
        out.push_str(f);
    }
    out
}

/// Standing instructions for a new repo agent, with the Board's own words
/// (if any) after them.
pub fn instructions(repo_label: &str, project_name: &str, extra: Option<&str>) -> String {
    let mut out = format!(
        "You are the engineer who owns the `{repo_label}` repository in the {project_name} project. \
Your task folders are made from this repository only. Know it better than anyone: its structure, commands, conventions and how it talks to the other repositories in {project_name}.\n\n\
Your repo knowledge is in every prompt. Keep it true: after each task, if you learned something durable (a command, a convention, a gotcha, a contract with another repo, what changed), rewrite it with `repo_knowledge_write`. \
It overwrites, so send the whole document."
    );
    if let Some(e) = extra.map(str::trim).filter(|e| !e.is_empty()) {
        out.push_str("\n\n");
        out.push_str(e);
    }
    out
}

/// The study task's title and description: read the repository, change
/// nothing, write the first knowledge.
pub fn study_task(repo_label: &str, refresh: bool) -> (String, String) {
    let title = if refresh {
        format!("Re-study the {repo_label} repository")
    } else {
        format!("Study the {repo_label} repository")
    };
    let sections = KNOWLEDGE_SECTIONS
        .iter()
        .map(|s| format!("- {s}"))
        .collect::<Vec<_>>()
        .join("\n");
    let lead = if refresh {
        "Your repo knowledge may be out of date. Read what changed (start with `git log` since the commit your knowledge was written at) and the parts it touches,"
    } else {
        "Read this repository end to end: README and docs, the build files, the entry points, the main modules and the tests,"
    };
    let description = format!(
        "{lead} then save your repo knowledge with `repo_knowledge_write`, in Markdown under these headings:\n\n{sections}\n\n\
Be concrete: real paths, real commands you checked, real names. Leave out anything a reader can't act on. \
**Don't change any files**: this task only reads. When the knowledge is saved, reply with a three-line summary of the repository."
    );
    (title, description)
}

/// The block added to a repo agent's prompt: which repository it owns, its
/// knowledge, and how far the code has moved since the knowledge was written.
pub fn knowledge_block(
    repo_label: &str,
    project_name: &str,
    knowledge: Option<&str>,
    commits_since: Option<u32>,
) -> String {
    let mut out = format!(
        "\n\n## Your repository\nYou own `{repo_label}` in the {project_name} project; your working folder is made from it."
    );
    match knowledge.map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) => {
            out.push_str("\n\n### Your repo knowledge\n");
            out.push_str(k);
            match commits_since {
                Some(0) | None => {}
                Some(1) => out.push_str("\n\n1 commit landed since you wrote this; check it before relying on details it touches."),
                Some(n) => out.push_str(&format!("\n\n{n} commits landed since you wrote this; check what changed before relying on the details.")),
            }
            out.push_str("\n\nWhen this task teaches you something durable about the repository, rewrite your knowledge with `repo_knowledge_write` before you finish.");
        }
        None => out.push_str(
            "\n\nYou have no repo knowledge yet. Before you finish, write what you learned about the repository with `repo_knowledge_write` (purpose, architecture, commands, conventions, where things live, gotchas).",
        ),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_paths_are_normalized_and_kept_inside() {
        assert_eq!(check_repo_path("").unwrap(), ".");
        assert_eq!(check_repo_path("./").unwrap(), ".");
        assert_eq!(check_repo_path("ledger-api/").unwrap(), "ledger-api");
        assert_eq!(check_repo_path("./services/pay").unwrap(), "services/pay");
        for bad in ["/etc", "../x", "a/../b", "a//b", "-rf", "a/-x", "a\\b"] {
            assert!(check_repo_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn labels_use_the_last_folder_or_the_project() {
        assert_eq!(repo_label(".", "Finance"), "Finance");
        assert_eq!(repo_label("services/pay", "Finance"), "pay");
    }

    #[test]
    fn knowledge_over_the_cap_is_refused_not_cut() {
        assert_eq!(clean_knowledge("  hi \n").unwrap(), "hi");
        let long = "x".repeat(MAX_KNOWLEDGE_CHARS + 1);
        assert!(clean_knowledge(&long).is_err());
        assert!(clean_knowledge(&"x".repeat(MAX_KNOWLEDGE_CHARS)).is_ok());
    }

    #[test]
    fn the_block_carries_knowledge_and_staleness() {
        let empty = knowledge_block("pay", "Finance", None, None);
        assert!(empty.contains("no repo knowledge yet"));
        let fresh = knowledge_block("pay", "Finance", Some("## Purpose\nPayments"), Some(0));
        assert!(fresh.contains("Payments") && !fresh.contains("landed"));
        let stale = knowledge_block("pay", "Finance", Some("x"), Some(4));
        assert!(stale.contains("4 commits landed"));
    }

    #[test]
    fn study_text_reads_only_and_names_the_sections() {
        let (title, body) = study_task("pay", false);
        assert_eq!(title, "Study the pay repository");
        assert!(body.contains("Don't change any files"));
        assert!(KNOWLEDGE_SECTIONS.iter().all(|s| body.contains(s)));
        assert!(study_task("pay", true).0.starts_with("Re-study"));
    }

    #[test]
    fn instructions_and_capabilities_name_the_repo() {
        assert!(instructions("pay", "Finance", Some("Prefer small PRs")).ends_with("Prefer small PRs"));
        assert!(capabilities("pay", "Finance", None).contains("`pay` repository in the Finance project"));
    }
}
