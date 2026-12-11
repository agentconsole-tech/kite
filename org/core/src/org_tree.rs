//! The reporting tree (`doc/SPEC-implementation.md` §3: "strict
//! tree, `reports_to` nullable root, no multi-manager reporting"). `None`
//! means the agent reports to the Board, so every chain ends at the Board.
//!
//! The tree is computed here, sorted and ready to draw, so the org chart
//! never rebuilds it in TS.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::error::{OrgError, Result};
use crate::model::{AgentStatus, Id};

/// The fields the tree needs from an agent.
#[derive(Debug, Clone, PartialEq)]
pub struct OrgNode {
    pub id: Id,
    pub org_id: Id,
    pub name: String,
    pub reports_to: Option<Id>,
    pub status: AgentStatus,
}

/// Longest chain we accept. Anything deeper is a corrupted tree, not a real org.
pub const MAX_DEPTH: usize = 64;

/// Check `agent_id` may report to `manager_id` (`None` = the Board).
pub fn validate_reports_to(
    agent_id: &str,
    manager_id: Option<&str>,
    nodes: &[OrgNode],
) -> Result<()> {
    let by_id: HashMap<&str, &OrgNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let agent = by_id
        .get(agent_id)
        .ok_or_else(|| OrgError::not_found("Agent"))?;
    let Some(manager_id) = manager_id else {
        return Ok(());
    };

    if manager_id == agent_id {
        return Err(OrgError::invalid("An agent can't report to itself"));
    }
    let manager = by_id
        .get(manager_id)
        .ok_or_else(|| OrgError::not_found("Manager"))?;
    if manager.org_id != agent.org_id {
        return Err(OrgError::invalid(
            "An agent can only report to someone in the same org",
        ));
    }
    if manager.status == AgentStatus::Terminated {
        return Err(OrgError::invalid(format!(
            "{} was terminated and can't have reports",
            manager.name
        )));
    }
    // Walk up from the new manager; reaching the agent means a cycle.
    let mut cursor = Some(manager_id);
    let mut steps = 0;
    while let Some(id) = cursor {
        if id == agent_id {
            return Err(OrgError::invalid(format!(
                "{} can't report to {}: {} already reports up to {}",
                agent.name, manager.name, manager.name, agent.name
            )));
        }
        steps += 1;
        if steps > MAX_DEPTH {
            return Err(OrgError::invalid(
                "The reporting chain is too deep or already has a loop",
            ));
        }
        cursor = by_id.get(id).and_then(|n| n.reports_to.as_deref());
    }
    Ok(())
}

/// Managers from the agent upward, nearest first. Empty = reports to the Board.
pub fn chain_of_command(agent_id: &str, nodes: &[OrgNode]) -> Vec<Id> {
    let by_id: HashMap<&str, &OrgNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut out = Vec::new();
    let mut seen = HashSet::from([agent_id]);
    let mut cursor = by_id.get(agent_id).and_then(|n| n.reports_to.as_deref());
    while let Some(id) = cursor {
        if !seen.insert(id) || out.len() >= MAX_DEPTH {
            break;
        }
        out.push(id.to_string());
        cursor = by_id.get(id).and_then(|n| n.reports_to.as_deref());
    }
    out
}

/// Is `ancestor_id` somewhere above `agent_id`? (Delegation stays inside
/// one's own reporting line: plan/v2 03-architecture §3.6.)
pub fn is_above(ancestor_id: &str, agent_id: &str, nodes: &[OrgNode]) -> bool {
    chain_of_command(agent_id, nodes)
        .iter()
        .any(|id| id == ancestor_id)
}

/// Direct reports of `manager_id` (`None` = the Board's).
pub fn direct_reports<'a>(manager_id: Option<&str>, nodes: &'a [OrgNode]) -> Vec<&'a OrgNode> {
    nodes
        .iter()
        .filter(|n| n.reports_to.as_deref() == manager_id)
        .collect()
}

/// A node in the drawn org chart.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeNode {
    pub id: Id,
    pub name: String,
    pub status: AgentStatus,
    /// Everyone below, recursively.
    pub headcount: usize,
    pub children: Vec<TreeNode>,
}

/// The whole org under the Board, children sorted by name. Terminated
/// agents are left out. Agents whose manager is missing or terminated are
/// shown under the Board rather than disappearing.
pub fn build_tree(nodes: &[OrgNode]) -> Vec<TreeNode> {
    let live: Vec<&OrgNode> = nodes
        .iter()
        .filter(|n| n.status != AgentStatus::Terminated)
        .collect();
    let live_ids: HashSet<&str> = live.iter().map(|n| n.id.as_str()).collect();
    let mut children: HashMap<Option<&str>, Vec<&OrgNode>> = HashMap::new();
    for n in &live {
        let parent = n.reports_to.as_deref().filter(|p| live_ids.contains(p));
        children.entry(parent).or_default().push(n);
    }
    fn build(
        parent: Option<&str>,
        children: &HashMap<Option<&str>, Vec<&OrgNode>>,
        depth: usize,
    ) -> Vec<TreeNode> {
        if depth > MAX_DEPTH {
            return Vec::new();
        }
        let mut kids: Vec<&OrgNode> = children.get(&parent).cloned().unwrap_or_default();
        kids.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        });
        kids.into_iter()
            .map(|n| {
                let sub = build(Some(&n.id), children, depth + 1);
                let headcount = sub.iter().map(|c| 1 + c.headcount).sum();
                TreeNode {
                    id: n.id.clone(),
                    name: n.name.clone(),
                    status: n.status,
                    headcount,
                    children: sub,
                }
            })
            .collect()
    }
    build(None, &children, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, reports_to: Option<&str>) -> OrgNode {
        OrgNode {
            id: id.into(),
            org_id: "o1".into(),
            name: id.to_uppercase(),
            reports_to: reports_to.map(Into::into),
            status: AgentStatus::Idle,
        }
    }

    fn org() -> Vec<OrgNode> {
        // ceo → cto → eng1, eng2 ; ceo → cmo
        vec![
            node("ceo", None),
            node("cto", Some("ceo")),
            node("eng1", Some("cto")),
            node("eng2", Some("cto")),
            node("cmo", Some("ceo")),
        ]
    }

    #[test]
    fn rejects_self_cycles_and_cross_org() {
        let mut nodes = org();
        assert!(validate_reports_to("cto", Some("cto"), &nodes).is_err());
        let err = validate_reports_to("ceo", Some("eng1"), &nodes).unwrap_err();
        assert!(err.to_string().contains("already reports up to"), "{err}");
        assert!(validate_reports_to("eng1", Some("cmo"), &nodes).is_ok());
        assert!(validate_reports_to("eng1", None, &nodes).is_ok());

        nodes.push(OrgNode {
            org_id: "o2".into(),
            ..node("other", None)
        });
        assert!(validate_reports_to("eng1", Some("other"), &nodes).is_err());

        nodes.push(OrgNode {
            status: AgentStatus::Terminated,
            ..node("gone", None)
        });
        assert!(validate_reports_to("eng1", Some("gone"), &nodes).is_err());
        assert!(matches!(
            validate_reports_to("eng1", Some("missing"), &nodes),
            Err(OrgError::NotFound { .. })
        ));
    }

    #[test]
    fn chain_and_reports() {
        let nodes = org();
        assert_eq!(chain_of_command("eng1", &nodes), vec!["cto", "ceo"]);
        assert!(chain_of_command("ceo", &nodes).is_empty());
        assert!(is_above("ceo", "eng2", &nodes) && !is_above("cmo", "eng2", &nodes));
        let names: Vec<_> = direct_reports(Some("cto"), &nodes)
            .iter()
            .map(|n| n.id.as_str())
            .collect();
        assert_eq!(names, vec!["eng1", "eng2"]);
    }

    #[test]
    fn chain_survives_a_corrupted_loop() {
        let nodes = vec![node("a", Some("b")), node("b", Some("a"))];
        assert_eq!(chain_of_command("a", &nodes), vec!["b"]);
    }

    #[test]
    fn tree_is_sorted_counts_headcount_and_rehomes_orphans() {
        let mut nodes = org();
        nodes.push(node("ops", Some("vanished")));
        nodes.push(OrgNode {
            status: AgentStatus::Terminated,
            ..node("old", Some("ceo"))
        });
        let tree = build_tree(&nodes);
        let roots: Vec<_> = tree.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(roots, vec!["ceo", "ops"]);
        let ceo = &tree[0];
        assert_eq!(ceo.headcount, 4);
        let kids: Vec<_> = ceo.children.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(kids, vec!["cmo", "cto"]);
        assert_eq!(ceo.children[1].children.len(), 2);
    }
}
