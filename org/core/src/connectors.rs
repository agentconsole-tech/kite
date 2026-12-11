//! Connected apps through Composio: pure rules (`doc/plans/2026-10-02-composio-connection-model.md`,
//! `server/src/services/composio-app-setup.ts`; features `connection-setup/*`, `app-permissions/*`).
//!
//! Composio holds each app's sign-in and offers broad tools: run a batch of anything, a
//! remote shell, a workbench. A policy sees only those broad tools, so the notes here
//! say per-app limits aren't real.
//!
//! **Kite differs:** agents never see Composio's tools. They get `app_search` and `app_run`,
//! which runs exactly one named action, and [`crate::connectors::decide_action`] judges that action:
//! - No grant on its app, an action set to Off, or Shadow autonomy: refused.
//! - Set to Allowed, or always-allowed for this agent: runs.
//! - Otherwise it asks the Board, except at Autonomous. An action nobody has reviewed
//!   asks by default, which also covers actions a provider adds later.
//! - `COMPOSIO_*` tools are never runnable by an agent, whatever is granted.

use serde::Serialize;
use serde_json::{json, Value};

use crate::error::{OrgError, Result};

/// Tools Composio serves that a working connection must have.
pub const COMPOSIO_RUN_TOOL: &str = "COMPOSIO_MULTI_EXECUTE_TOOL";
/// Finds actions for a use case.
pub const COMPOSIO_SEARCH_TOOL: &str = "COMPOSIO_SEARCH_TOOLS";
/// Lists an app's accounts and makes sign-in links.
pub const COMPOSIO_MANAGE_TOOL: &str = "COMPOSIO_MANAGE_CONNECTIONS";
/// The name a connection's key is stored under in Secrets.
pub const COMPOSIO_SECRET_NAME: &str = "COMPOSIO_API_KEY";

str_enum! {
    /// What an action may do, set by the Board.
    ActionPolicy { Off => "off", Ask => "ask", Allow => "allow" }
}

str_enum! {
    /// Whether the connection's key last worked.
    ConnectionStatus { Active => "active", Failed => "failed" }
}

/// The answer for one action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionDecision {
    Allow,
    Ask { reason: String },
    Deny { reason: String },
}

/// An app's name as Composio spells it: `google_calendar`.
pub fn clean_toolkit(t: &str) -> Result<String> {
    let t = t.trim().to_lowercase().replace([' ', '-'], "_");
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(OrgError::invalid(
            "An app name uses letters, digits and spaces, like google calendar",
        ));
    }
    if t == "composio" || t.starts_with("composio_") {
        return Err(OrgError::invalid("Composio's own tools can't be granted"));
    }
    Ok(t)
}

/// An action's name as Composio spells it: `GMAIL_SEND_EMAIL`.
pub fn clean_action(a: &str) -> Result<String> {
    let a = a.trim();
    if a.is_empty()
        || !a
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(OrgError::invalid(
            "An action name looks like GMAIL_SEND_EMAIL",
        ));
    }
    Ok(a.to_string())
}

/// The granted app this action belongs to: its name is `<APP>_<ACTION>`. The longest
/// match wins, so a grant on `google` doesn't read as `google_calendar`'s.
pub fn toolkit_of<'a>(action: &str, toolkits: &'a [String]) -> Option<&'a str> {
    toolkits
        .iter()
        .filter(|t| action.starts_with(&format!("{}_", t.to_uppercase())))
        .max_by_key(|t| t.len())
        .map(String::as_str)
}

/// Decide one action for one agent. `granted` are the apps this agent may use,
/// `policy` the Board's setting for this action, `always` a saved "always allow".
pub fn decide_action(
    autonomy: u8,
    action: &str,
    granted: &[String],
    policy: Option<ActionPolicy>,
    always: bool,
) -> ActionDecision {
    let deny = |reason: String| ActionDecision::Deny { reason };
    if action.starts_with("COMPOSIO_") {
        return deny(format!(
            "{action} isn't available to agents. Use one named app action."
        ));
    }
    if toolkit_of(action, granted).is_none() {
        return deny(format!(
            "You don't have access to the app {action} belongs to. Ask the Board to grant it."
        ));
    }
    if autonomy == 0 {
        return deny("Agents in Shadow don't act on connected apps.".into());
    }
    match policy {
        Some(ActionPolicy::Off) => deny(format!("The Board has turned {action} off.")),
        Some(ActionPolicy::Allow) => ActionDecision::Allow,
        _ if always => ActionDecision::Allow,
        Some(ActionPolicy::Ask) => ActionDecision::Ask {
            reason: format!("wants to run {action}"),
        },
        // An action nobody has reviewed asks first at every autonomy, including
        // Autonomous. That also covers actions a provider adds later.
        None => ActionDecision::Ask {
            reason: format!("wants to run {action}, which hasn't been reviewed"),
        },
    }
}

/// What an MCP tool result carries, as JSON. An error result or a body saying it
/// failed is an error: plain text proves nothing, so it comes back as a string value.
pub fn mcp_payload(result: &Value) -> std::result::Result<Value, String> {
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|c| c.iter().find_map(|b| b.get("text").and_then(Value::as_str)));
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(text
            .unwrap_or("The app's tool reported an error")
            .chars()
            .take(500)
            .collect());
    }
    let body = result
        .get("structuredContent")
        .filter(|v| v.is_object())
        .cloned()
        .or_else(|| text.map(|t| serde_json::from_str(t).unwrap_or_else(|_| json!(t))))
        .unwrap_or(Value::Null);
    if body.get("successful").and_then(Value::as_bool) == Some(false)
        || body.get("success").and_then(Value::as_bool) == Some(false)
    {
        let why = body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("The app's tool reported a failure");
        return Err(why.chars().take(500).collect());
    }
    Ok(body)
}

/// What a search returns to an agent: only actions of apps it has, with their schemas
/// and the session to continue. Composio's plans and workbench snippets are left out,
/// since they point at tools agents don't have here.
pub fn trim_search(body: &Value, granted: &[String]) -> Value {
    let data = body.get("data").unwrap_or(body);
    let mut actions: Vec<String> = Vec::new();
    for r in data
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for key in ["primary_tool_slugs", "related_tool_slugs"] {
            for s in r
                .get(key)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if toolkit_of(s, granted).is_some() && !actions.iter().any(|a| a == s) {
                    actions.push(s.to_string());
                }
            }
        }
    }
    let schemas: serde_json::Map<String, Value> = actions
        .iter()
        .filter_map(|a| {
            data.pointer(&format!("/tool_schemas/{a}"))
                .map(|s| (a.clone(), s.clone()))
        })
        .collect();
    let session = data.pointer("/session/id").cloned().unwrap_or(Value::Null);
    json!({ "actions": actions, "schemas": schemas, "sessionId": session, "next": "Run one with app_run, using a name from `actions`." })
}

/// The request that runs one action.
pub fn run_request(action: &str, arguments: &Value, session_id: Option<&str>) -> Value {
    let mut req = json!({ "tools": [{ "tool_slug": action, "arguments": arguments }], "sync_response_to_workbench": false });
    if let Some(s) = session_id {
        req["session_id"] = json!(s);
    }
    req
}

/// One signed-in account of an app. Identity and status only, never provider data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppAccount {
    pub id: String,
    pub alias: Option<String>,
    pub status: String,
}

fn walk_app(
    v: &Value,
    toolkit: &str,
    matched: bool,
    depth: u32,
    f: &mut dyn FnMut(&serde_json::Map<String, Value>),
) {
    if depth > 12 {
        return;
    }
    match v {
        Value::Array(a) => a
            .iter()
            .for_each(|x| walk_app(x, toolkit, matched, depth + 1, f)),
        Value::Object(o) => {
            let named = o
                .get("toolkit")
                .or_else(|| o.get("toolkit_name"))
                .or_else(|| o.get("toolkit_slug"));
            let here = matched
                || named.and_then(Value::as_str) == Some(toolkit)
                || named.and_then(|n| n.get("slug")).and_then(Value::as_str) == Some(toolkit);
            if here {
                f(o);
            }
            for (k, x) in o {
                walk_app(x, toolkit, here || k == toolkit, depth + 1, f);
            }
        }
        _ => {}
    }
}

/// Accounts of `toolkit` in a manage-connections answer. Other apps' accounts don't count.
pub fn app_accounts(body: &Value, toolkit: &str) -> Vec<AppAccount> {
    let mut out: Vec<AppAccount> = Vec::new();
    walk_app(body, toolkit, false, 0, &mut |o| {
        for a in o
            .get("accounts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let id = a
                .get("id")
                .or_else(|| a.get("account_id"))
                .or_else(|| a.get("connected_account_id"))
                .and_then(Value::as_str);
            if let Some(id) = id.filter(|i| !i.is_empty() && !out.iter().any(|x| x.id == *i)) {
                out.push(AppAccount {
                    id: id.chars().take(200).collect(),
                    alias: a
                        .get("alias")
                        .and_then(Value::as_str)
                        .map(|s| s.chars().take(100).collect()),
                    status: a
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("UNKNOWN")
                        .to_uppercase()
                        .chars()
                        .take(40)
                        .collect(),
                });
            }
        }
    });
    out
}

/// The sign-in link for `toolkit` in a manage-connections answer. Only Composio's own
/// `https` links count, so a tool result can't send the Board somewhere else.
pub fn app_link(body: &Value, toolkit: &str) -> Option<String> {
    let mut link = None;
    walk_app(body, toolkit, false, 0, &mut |o| {
        let url = ["redirect_url", "authorization_url", "redirectUrl"]
            .iter()
            .find_map(|k| o.get(*k).and_then(Value::as_str));
        if let Some(u) = url.filter(|u| {
            u.starts_with("https://connect.composio.dev/")
                || u.starts_with("https://app.composio.dev/")
                || u.starts_with("https://backend.composio.dev/")
        }) {
            link.get_or_insert(u.to_string());
        }
    });
    link
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }
    fn is_allow(d: &ActionDecision) -> bool {
        *d == ActionDecision::Allow
    }
    fn is_ask(d: &ActionDecision) -> bool {
        matches!(d, ActionDecision::Ask { .. })
    }
    fn is_deny(d: &ActionDecision) -> bool {
        matches!(d, ActionDecision::Deny { .. })
    }

    #[test]
    fn every_path_to_an_app_action_is_judged() {
        let g = apps(&["gmail"]);
        let act = "GMAIL_SEND_EMAIL";
        assert!(
            is_deny(&decide_action(3, act, &[], Some(ActionPolicy::Allow), true)),
            "no grant beats everything"
        );
        assert!(
            is_deny(&decide_action(3, "SLACK_POST", &g, None, false)),
            "another app"
        );
        assert!(
            is_deny(&decide_action(0, act, &g, Some(ActionPolicy::Allow), false)),
            "Shadow"
        );
        assert!(
            is_deny(&decide_action(3, act, &g, Some(ActionPolicy::Off), true)),
            "Off beats always-allow"
        );
        assert!(is_allow(&decide_action(
            1,
            act,
            &g,
            Some(ActionPolicy::Allow),
            false
        )));
        assert!(is_allow(&decide_action(1, act, &g, None, true)));
        assert!(
            is_ask(&decide_action(3, act, &g, Some(ActionPolicy::Ask), false)),
            "an explicit Ask holds at Autonomous"
        );
        assert!(
            is_ask(&decide_action(1, act, &g, None, false)),
            "unreviewed asks"
        );
        assert!(is_ask(&decide_action(2, act, &g, None, false)));
        assert!(
            is_ask(&decide_action(3, act, &g, None, false)),
            "unreviewed still asks at Autonomous"
        );
    }

    #[test]
    fn composios_own_tools_never_run() {
        for t in [
            COMPOSIO_RUN_TOOL,
            "COMPOSIO_REMOTE_BASH_TOOL",
            "COMPOSIO_REMOTE_WORKBENCH",
            "COMPOSIO_PROXY_EXECUTE",
        ] {
            assert!(
                is_deny(&decide_action(
                    3,
                    t,
                    &apps(&["composio"]),
                    Some(ActionPolicy::Allow),
                    true
                )),
                "{t}"
            );
        }
        assert!(clean_toolkit("composio").is_err() && clean_toolkit("composio_search").is_err());
    }

    #[test]
    fn names_are_checked_and_apps_match_by_prefix() {
        assert_eq!(
            clean_toolkit(" Google Calendar ").unwrap(),
            "google_calendar"
        );
        assert!(clean_toolkit("a/b").is_err() && clean_toolkit("").is_err());
        assert!(clean_action("gmail_send").is_err());
        let g = apps(&["google", "google_calendar"]);
        assert_eq!(
            toolkit_of("GOOGLE_CALENDAR_CREATE", &g),
            Some("google_calendar")
        );
        assert_eq!(
            toolkit_of("GMAILX_SEND", &apps(&["gmail"])),
            None,
            "the whole app name"
        );
    }

    #[test]
    fn results_that_failed_are_errors() {
        let text = |t: &str| json!({ "content": [{ "type": "text", "text": t }] });
        assert_eq!(mcp_payload(&text(r#"{"a":1}"#)).unwrap(), json!({ "a": 1 }));
        assert_eq!(mcp_payload(&text("plain")).unwrap(), json!("plain"));
        assert!(mcp_payload(&json!({ "isError": true, "content": [] })).is_err());
        assert_eq!(
            mcp_payload(&text(r#"{"successful":false,"error":"nope"}"#)).unwrap_err(),
            "nope"
        );
    }

    #[test]
    fn search_only_shows_apps_the_agent_has() {
        let body = json!({ "data": { "results": [{ "primary_tool_slugs": ["GMAIL_SEND_EMAIL", "SLACK_POST"], "related_tool_slugs": ["GMAIL_CREATE_DRAFT", "COMPOSIO_REMOTE_WORKBENCH"], "reference_workbench_snippets": [{ "code": "x" }] }], "tool_schemas": { "GMAIL_SEND_EMAIL": { "x": 1 }, "SLACK_POST": { "y": 1 } }, "session": { "id": "s1" } } });
        let out = trim_search(&body, &apps(&["gmail"]));
        assert_eq!(
            out["actions"],
            json!(["GMAIL_SEND_EMAIL", "GMAIL_CREATE_DRAFT"])
        );
        assert_eq!(out["schemas"], json!({ "GMAIL_SEND_EMAIL": { "x": 1 } }));
        assert_eq!(out["sessionId"], "s1");
        assert!(!out.to_string().contains("workbench_snippets"));
    }

    #[test]
    fn one_action_goes_in_one_request() {
        let r = run_request("GMAIL_SEND_EMAIL", &json!({ "to": "a" }), Some("s"));
        assert_eq!(
            r,
            json!({ "tools": [{ "tool_slug": "GMAIL_SEND_EMAIL", "arguments": { "to": "a" } }], "sync_response_to_workbench": false, "session_id": "s" })
        );
    }

    #[test]
    fn accounts_and_links_belong_to_the_app_asked_about() {
        let body = json!({ "results": { "gmail": { "accounts": [{ "id": "a1", "alias": "work", "status": "active", "token": "NOPE" }] }, "slack": { "accounts": [{ "id": "s1", "status": "ACTIVE" }] } } });
        let got = app_accounts(&body, "gmail");
        assert_eq!(
            got,
            [AppAccount {
                id: "a1".into(),
                alias: Some("work".into()),
                status: "ACTIVE".into()
            }]
        );
        assert!(!serde_json::to_string(&got).unwrap().contains("NOPE"));
        assert!(app_accounts(&body, "notion").is_empty());
        let link = json!({ "results": { "gmail": { "redirect_url": "https://connect.composio.dev/link/x" }, "slack": { "redirect_url": "https://connect.composio.dev/link/y" } } });
        assert_eq!(
            app_link(&link, "gmail").as_deref(),
            Some("https://connect.composio.dev/link/x")
        );
        assert_eq!(
            app_link(
                &json!({ "results": { "gmail": { "redirect_url": "https://evil.example/x" } } }),
                "gmail"
            ),
            None
        );
    }
}
