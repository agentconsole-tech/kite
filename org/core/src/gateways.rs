//! Tool gateways and access profiles (`gateways-profiles/*`;
//! `server/src/services/tool-gateway*`, `ui/src/pages/apps/gateways/*`,
//! `ui/src/pages/tools/profiles/*`). Pure: what a profile may list, how its
//! actions become MCP tools, and the activity shapes.
//!
//! - A **profile** is a named, reusable list of connected-app actions
//!   (Composio action names, e.g. `SLACK_SEND_MESSAGE`) in one company.
//! - A **gateway** is an MCP endpoint backed by one profile. Outside clients
//!   reach it with a gateway token (`org_core::cli::TokenKind::Gateway`)
//!   through `kite gateway serve`; they see and call only the profile's
//!   actions, through the company's Composio connection. Composio's own
//!   meta-tools are never listed (as for agents).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{OrgError, Result};

/// Most actions one profile lists.
pub const MAX_ACTIONS: usize = 200;

/// Clean a profile's action list: trimmed, upper-case, `APP_ACTION`-shaped,
/// no Composio meta-tools, no repeats, at most 200. Sorted.
pub fn check_actions(actions: &[String]) -> Result<Vec<String>> {
    let mut out = BTreeSet::new();
    for a in actions {
        let a = a.trim().to_uppercase();
        if a.is_empty() {
            continue;
        }
        let shaped = a.len() <= 100
            && a.contains('_')
            && a.starts_with(|c: char| c.is_ascii_uppercase())
            && a.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !shaped {
            return Err(OrgError::invalid(format!(
                "{a} isn't an app action name (like GITHUB_CREATE_ISSUE)"
            )));
        }
        if a.starts_with("COMPOSIO_") {
            return Err(OrgError::invalid(
                "Composio's own tools can't go through a gateway",
            ));
        }
        out.insert(a);
    }
    if out.is_empty() {
        return Err(OrgError::invalid("A profile needs at least one action"));
    }
    if out.len() > MAX_ACTIONS {
        return Err(OrgError::invalid(format!(
            "A profile lists at most {MAX_ACTIONS} actions"
        )));
    }
    Ok(out.into_iter().collect())
}

/// The MCP tool name for an action (`SLACK_SEND_MESSAGE` → `slack_send_message`).
pub fn tool_name(action: &str) -> String {
    action.to_lowercase()
}

/// The action behind a tool name, if the profile lists it.
pub fn action_for(tool: &str, actions: &[String]) -> Result<String> {
    let want = tool.trim().to_uppercase();
    actions
        .iter()
        .find(|a| **a == want)
        .cloned()
        .ok_or_else(|| OrgError::forbidden(format!("{tool} isn't in this gateway's profile")))
}

/// The app a tool belongs to (`SLACK_SEND_MESSAGE` → `slack`), for grouping.
pub fn app_of(action: &str) -> String {
    action.split('_').next().unwrap_or("").to_lowercase()
}

/// May a gateway run `action` under the Board's Connectors setting for it?
/// Putting an action in a profile is the Board's review, so an unset action
/// runs. `Off` never does, and `Ask` doesn't either: an outside client has no
/// Inbox to wait on, so the Board must set it to Allowed for gateway use.
pub fn gateway_allows(action: &str, policy: Option<crate::connectors::ActionPolicy>) -> Result<()> {
    use crate::connectors::ActionPolicy;
    match policy {
        Some(ActionPolicy::Off) => Err(OrgError::forbidden(format!("The Board has turned {action} off"))),
        Some(ActionPolicy::Ask) => Err(OrgError::forbidden(format!("{action} asks the Board each time, which a gateway can't do. Set it to Allowed in Org → Connectors to use it here."))),
        _ => Ok(()),
    }
}

/// What happened at a gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    /// A client listed the tools.
    Discover,
    /// A client called one.
    Call,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn profiles_take_only_app_actions() {
        assert_eq!(
            check_actions(&v(&[
                " slack_send_message",
                "GITHUB_CREATE_ISSUE",
                "SLACK_SEND_MESSAGE",
                ""
            ]))
            .unwrap(),
            ["GITHUB_CREATE_ISSUE", "SLACK_SEND_MESSAGE"]
        );
        assert!(check_actions(&v(&["COMPOSIO_SEARCH_TOOLS"]))
            .unwrap_err()
            .to_string()
            .contains("Composio"));
        assert!(check_actions(&v(&["rm -rf"])).is_err());
        assert!(check_actions(&v(&["NOUNDERSCORE"])).is_err());
        assert!(check_actions(&[]).is_err());
    }

    #[test]
    fn action_settings_still_apply() {
        use crate::connectors::ActionPolicy;
        assert!(
            gateway_allows("A_B", None).is_ok()
                && gateway_allows("A_B", Some(ActionPolicy::Allow)).is_ok()
        );
        assert!(gateway_allows("A_B", Some(ActionPolicy::Off)).is_err());
        assert!(gateway_allows("A_B", Some(ActionPolicy::Ask))
            .unwrap_err()
            .to_string()
            .contains("Allowed"));
    }

    #[test]
    fn tools_map_to_listed_actions_only() {
        let acts = v(&["SLACK_SEND_MESSAGE"]);
        assert_eq!(tool_name("SLACK_SEND_MESSAGE"), "slack_send_message");
        assert_eq!(
            action_for("slack_send_message", &acts).unwrap(),
            "SLACK_SEND_MESSAGE"
        );
        assert!(action_for("gmail_send_email", &acts).is_err());
        assert_eq!(app_of("GITHUB_CREATE_ISSUE"), "github");
    }
}
