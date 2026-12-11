//! The `kite` command line's contract (`access/cli-auth`,
//! `cli-operations/*`; `cli/src/commands/client/*`). Pure: CLI token and
//! login-code shapes, login states, and the registry of Board methods the CLI
//! may call over `org-api`, each marked read or write.
//!
//! **Sign-in is a device flow where the secret never reaches the database.**
//! `kite login` makes a random token itself and sends only its SHA-256 with
//! the request; Kite shows a short code; the Board approves that code in
//! Settings → CLI access; from then the CLI sends the token and Kite matches
//! its hash. Revoking a token ends it at once. A login request lapses after
//! 10 minutes.
//!
//! **Assistant connections** (`assistant-connections/*`) use the same
//! tokens with a kind, a company and a scope: an outside assistant (Claude
//! Desktop, Cursor, …) gets only that company, and with `read` scope only the
//! methods that don't write. The consent the Board gives names both.

use serde::{Deserialize, Serialize};

use crate::{OrgError, Result};

/// Every CLI token starts with this.
pub const TOKEN_PREFIX: &str = "kc_";
/// Minutes a login request waits for approval.
pub const LOGIN_TTL_MINUTES: i64 = 10;
/// Letters a login code uses: no 0/O, 1/I/L.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

/// Is this shaped like a CLI token (prefix + 64 hex)?
pub fn is_token(token: &str) -> bool {
    token
        .strip_prefix(TOKEN_PREFIX)
        .is_some_and(|rest| rest.len() == 64 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A token from 32 random bytes (the caller supplies the randomness).
pub fn token_from(bytes: &[u8; 32]) -> String {
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{TOKEN_PREFIX}{hex}")
}

/// The code people compare between terminal and app: `ABCD-EFGH`, from 8 random bytes.
pub fn user_code(bytes: &[u8; 8]) -> String {
    let c: String = bytes
        .iter()
        .map(|b| CODE_ALPHABET[*b as usize % CODE_ALPHABET.len()] as char)
        .collect();
    format!("{}-{}", &c[..4], &c[4..])
}

/// Accept a code however it was typed: case and the dash don't matter.
pub fn normalize_code(input: &str) -> Result<String> {
    let c: String = input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if c.len() != 8 || !c.bytes().all(|b| CODE_ALPHABET.contains(&b)) {
        return Err(OrgError::invalid(
            "That isn't a login code (it looks like ABCD-EFGH)",
        ));
    }
    Ok(format!("{}-{}", &c[..4], &c[4..]))
}

/// Where a login request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LoginStatus {
    Pending,
    Approved,
    Denied,
    Expired,
}

/// What a token may do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    /// Only methods that don't write.
    Read,
    /// Everything registered.
    #[default]
    Write,
}

impl Scope {
    /// As stored.
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Write => "write",
        }
    }

    /// From storage; anything unknown reads as the narrower `read`.
    pub fn parse(s: &str) -> Self {
        if s == "write" {
            Scope::Write
        } else {
            Scope::Read
        }
    }
}

/// Who holds a token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TokenKind {
    /// The `kite` command line: every company, write.
    #[default]
    Cli,
    /// An outside assistant: one company, its scope.
    Assistant,
    /// A client of one tool gateway: only that gateway's tools.
    Gateway,
}

impl TokenKind {
    /// As stored.
    pub fn as_str(self) -> &'static str {
        match self {
            TokenKind::Cli => "cli",
            TokenKind::Assistant => "assistant",
            TokenKind::Gateway => "gateway",
        }
    }

    /// From storage.
    pub fn parse(s: &str) -> Self {
        match s {
            "assistant" => TokenKind::Assistant,
            "gateway" => TokenKind::Gateway,
            _ => TokenKind::Cli,
        }
    }
}

/// May a token with `scope` call `method`?
pub fn scope_allows(scope: Scope, method: &Method) -> bool {
    scope == Scope::Write || !method.write
}

/// Methods an assistant never gets, whatever its scope: exporting files to
/// this Mac and starting a pass over every company.
pub const NOT_FOR_ASSISTANTS: [&str; 2] = ["feedback.export", "run.start"];

/// An MCP tool for an assistant: the method, as a tool name (`task_list`), with its input schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantTool {
    pub name: String,
    pub description: String,
    pub method: &'static str,
    /// JSON Schema of the arguments (`orgId` is filled in by Kite, never asked for).
    pub input_schema: serde_json::Value,
}

fn schema(method: &str) -> serde_json::Value {
    use serde_json::json;
    let task = json!({ "type": "string", "description": "Task id or identifier, e.g. KIT-12" });
    let s = |props: serde_json::Value, required: &[&str]| json!({ "type": "object", "properties": props, "required": required });
    match method {
        "task.list" => s(
            json!({ "statuses": { "type": "array", "items": { "type": "string" } }, "search": { "type": "string" }, "limit": { "type": "integer" } }),
            &[],
        ),
        "task.get" | "task.comments" | "document.list" | "diagram.list" | "attachment.list" | "run.stop" => {
            s(json!({ "task": task }), &["task"])
        }
        "task.create" => s(
            json!({ "title": { "type": "string" }, "description": { "type": "string" }, "assignee": { "type": "string", "description": "Agent name or id" } }),
            &["title"],
        ),
        "task.comment" => s(
            json!({ "task": task, "body": { "type": "string" } }),
            &["task", "body"],
        ),
        "task.status" => s(
            json!({ "task": task, "status": { "type": "string", "enum": ["backlog", "todo", "in_progress", "in_review", "blocked", "done", "cancelled"] } }),
            &["task", "status"],
        ),
        "agent.pause" | "agent.resume" => {
            s(json!({ "agentId": { "type": "string" } }), &["agentId"])
        }
        "sprint.list" => s(json!({}), &[]),
        "sprint.get" | "sprint.start" | "sprint.cancel" | "sprint.plan" => s(
            json!({ "sprint": { "type": "string", "description": "Sprint id or name" } }),
            &["sprint"],
        ),
        "sprint.create" => s(
            json!({
                "name": { "type": "string" },
                "goal": { "type": "string" },
                "goalId": { "type": "string" },
                "startsOn": { "type": "string", "description": "YYYY-MM-DD" },
                "endsOn": { "type": "string", "description": "YYYY-MM-DD" },
                "spendCap": { "type": "integer", "description": "Micro-dollars; omit for no cap" }
            }),
            &["startsOn", "endsOn"],
        ),
        "sprint.update" => s(
            json!({
                "sprint": { "type": "string" },
                "name": { "type": "string" },
                "goal": { "type": "string" },
                "startsOn": { "type": "string" },
                "endsOn": { "type": "string" },
                "spendCap": { "type": "integer" }
            }),
            &["sprint"],
        ),
        "sprint.complete" => s(
            json!({
                "sprint": { "type": "string" },
                "carryTo": { "type": "string", "description": "A planned sprint for the open tasks" }
            }),
            &["sprint"],
        ),
        "sprint.add" => s(
            json!({
                "sprint": { "type": "string" },
                "tasks": { "type": "string", "description": "Comma-separated task ids or identifiers" }
            }),
            &["sprint", "tasks"],
        ),
        "sprint.remove" => s(
            json!({ "tasks": { "type": "string", "description": "Comma-separated task ids or identifiers" } }),
            &["tasks"],
        ),
        "approval.list" => s(json!({ "all": { "type": "boolean" } }), &[]),
        "approval.decide" => s(
            json!({ "approvalId": { "type": "string" }, "decision": { "type": "string", "enum": ["approve", "reject"] }, "note": { "type": "string" } }),
            &["approvalId", "decision"],
        ),
        "routine.run" => s(json!({ "routineId": { "type": "string" } }), &["routineId"]),
        "activity.list" => s(json!({ "limit": { "type": "integer" } }), &[]),
        "document.get" | "diagram.get" => s(
            json!({ "documentId": { "type": "string" } }),
            &["documentId"],
        ),
        "run.list" => s(
            json!({ "taskId": { "type": "string" }, "limit": { "type": "integer" } }),
            &[],
        ),
        "run.get" => s(json!({ "runId": { "type": "string" } }), &["runId"]),
        "feedback.trace" => s(json!({ "voteId": { "type": "string" } }), &["voteId"]),
        _ => s(json!({}), &[]),
    }
}

/// The tools an assistant with `scope` gets (no `org.list`: its company is fixed).
pub fn assistant_tools(scope: Scope) -> Vec<AssistantTool> {
    methods()
        .into_iter()
        .filter(|m| {
            scope_allows(scope, m) && !NOT_FOR_ASSISTANTS.contains(&m.name) && m.name != "org.list"
        })
        .map(|m| AssistantTool {
            name: m.name.replace('.', "_"),
            description: format!(
                "Kite: {}{}",
                m.summary,
                if m.write { " (changes things)" } else { "" }
            ),
            method: m.name,
            input_schema: schema(m.name),
        })
        .collect()
}

/// The method behind an assistant tool name, if that scope has it.
pub fn assistant_method(tool: &str, scope: Scope) -> Result<&'static str> {
    assistant_tools(scope)
        .into_iter()
        .find(|t| t.name == tool)
        .map(|t| t.method)
        .ok_or_else(|| OrgError::forbidden(format!("{tool} isn't available to this assistant")))
}

/// One Board method the CLI may call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Method {
    pub name: &'static str,
    /// Changes something (the rest only read).
    pub write: bool,
    pub summary: &'static str,
}

const fn m(name: &'static str, write: bool, summary: &'static str) -> Method {
    Method {
        name,
        write,
        summary,
    }
}

/// Every method, by area.
pub fn methods() -> Vec<Method> {
    vec![
        m("org.list", false, "Companies"),
        m(
            "cli.whoami",
            false,
            "What this token is: kind, company and scope",
        ),
        m(
            "task.list",
            false,
            "Tasks, filtered by status, assignee, project or text",
        ),
        m("task.get", false, "One task by id or identifier"),
        m("task.create", true, "Create a task"),
        m("task.comment", true, "Comment on a task"),
        m("task.comments", false, "A task's discussion"),
        m("task.status", true, "Move a task to a status"),
        m("agent.list", false, "Agents"),
        m("agent.pause", true, "Pause an agent (stops its run)"),
        m("agent.resume", true, "Resume an agent"),
        m("project.list", false, "Projects"),
        m("goal.list", false, "Goals"),
        m("sprint.list", false, "Sprints, with dates and progress"),
        m("sprint.get", false, "One sprint"),
        m("sprint.create", true, "Create a sprint"),
        m("sprint.update", true, "Change a planned or active sprint"),
        m("sprint.start", true, "Start a sprint"),
        m("sprint.complete", true, "Complete a sprint, carrying open work"),
        m("sprint.cancel", true, "Cancel a sprint"),
        m("sprint.add", true, "Commit tasks to a sprint"),
        m("sprint.remove", true, "Take tasks out of their sprint"),
        m("sprint.plan", true, "Ask an agent to plan a sprint"),
        m("approval.list", false, "Approvals (open ones by default)"),
        m("approval.decide", true, "Approve or reject"),
        m("routine.list", false, "Routines"),
        m("routine.run", true, "Run a routine now"),
        m("cost.summary", false, "Spend and budgets this month"),
        m("activity.list", false, "The Ledger, newest first"),
        m("document.list", false, "A task's documents"),
        m("document.get", false, "One document"),
        m("diagram.list", false, "A task's diagrams"),
        m("diagram.get", false, "One diagram (counts and outline)"),
        m("attachment.list", false, "A task's attachments"),
        m("skill.list", false, "Skills the company can use"),
        m("run.list", false, "Runs, by company or task"),
        m("run.get", false, "One run"),
        m(
            "run.start",
            true,
            "Look for work now (a task assigned and ready starts)",
        ),
        m("run.stop", true, "Stop a task's run in flight"),
        m("feedback.report", false, "Feedback votes and totals"),
        m("feedback.trace", false, "One vote's redacted trace"),
        m(
            "feedback.export",
            true,
            "Export feedback to a new local folder",
        ),
    ]
}

/// The method named `name`.
pub fn method(name: &str) -> Result<Method> {
    methods()
        .into_iter()
        .find(|x| x.name == name)
        .ok_or_else(|| OrgError::not_found("Method"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_codes_have_their_shapes() {
        let t = token_from(&[7u8; 32]);
        assert!(is_token(&t) && t.starts_with("kc_") && t.len() == 67);
        assert!(!is_token("kc_short") && !is_token(&t.replace("kc_", "ka_")));
        let code = user_code(&[0, 1, 2, 3, 250, 251, 252, 253]);
        assert_eq!(code.len(), 9);
        assert_eq!(
            normalize_code(&code.to_lowercase().replace('-', " ")).unwrap(),
            code
        );
        assert!(
            normalize_code("ABCD-EFG0").is_err(),
            "0 isn't in the alphabet"
        );
    }

    #[test]
    fn read_scope_gets_only_reading_tools() {
        let read = assistant_tools(Scope::Read);
        assert!(
            read.iter().any(|t| t.name == "task_list")
                && !read.iter().any(|t| t.name == "task_create")
        );
        assert!(assistant_tools(Scope::Write)
            .iter()
            .any(|t| t.name == "task_create"));
        assert!(!assistant_tools(Scope::Write)
            .iter()
            .any(|t| t.name == "feedback_export" || t.name == "run_start" || t.name == "org_list"));
        assert_eq!(
            assistant_method("task_get", Scope::Read).unwrap(),
            "task.get"
        );
        assert!(assistant_method("task_create", Scope::Read).is_err());
        assert_eq!(Scope::parse("bogus"), Scope::Read, "unknown narrows");
    }

    #[test]
    fn methods_are_unique_and_found() {
        let all = methods();
        let names: std::collections::BTreeSet<_> = all.iter().map(|m| m.name).collect();
        assert_eq!(names.len(), all.len());
        assert!(method("task.create").unwrap().write && !method("task.list").unwrap().write);
        assert!(method("db.drop").is_err());
    }
}
