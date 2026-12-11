//! Goal hierarchy and alignment (`doc/GOAL.md`, feature `goals`):
//! every piece of work traces back to a goal, goals form a tree, and links
//! never cross orgs. [`ancestry`](crate::goals::ancestry) answers "why does this task exist?"
//! for the task header breadcrumb.

use std::collections::{HashMap, HashSet};

use crate::error::{OrgError, Result};
use crate::model::Id;

/// The parts of a goal the hierarchy rules need.
#[derive(Debug, Clone, PartialEq)]
pub struct GoalNode {
    pub id: Id,
    pub org_id: Id,
    pub parent_id: Option<Id>,
}

/// Check `goal_id` (`None` for a new goal) may sit under `parent_id`.
pub fn validate_parent(
    goal_id: Option<&str>,
    org_id: &str,
    parent_id: Option<&str>,
    goals: &[GoalNode],
) -> Result<()> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    let by_id: HashMap<&str, &GoalNode> = goals.iter().map(|g| (g.id.as_str(), g)).collect();
    let parent = by_id
        .get(parent_id)
        .ok_or_else(|| OrgError::not_found("Parent goal"))?;
    if parent.org_id != org_id {
        return Err(OrgError::invalid("A goal's parent must be in the same org"));
    }
    if let Some(goal_id) = goal_id {
        let mut seen = HashSet::new();
        let mut cursor = Some(parent_id);
        while let Some(id) = cursor {
            if id == goal_id {
                return Err(OrgError::invalid(
                    "A goal can't sit under one of its own sub-goals",
                ));
            }
            if !seen.insert(id) {
                break;
            }
            cursor = by_id.get(id).and_then(|g| g.parent_id.as_deref());
        }
    }
    Ok(())
}

/// Check work in `org_id` may link to this goal.
pub fn validate_link(org_id: &str, goal: &GoalNode) -> Result<()> {
    if goal.org_id == org_id {
        Ok(())
    } else {
        Err(OrgError::invalid(
            "Work can only link to a goal in the same org",
        ))
    }
}

/// The goal and its parents up to the top, top first.
pub fn ancestry(goal_id: &str, goals: &[GoalNode]) -> Vec<Id> {
    let by_id: HashMap<&str, &GoalNode> = goals.iter().map(|g| (g.id.as_str(), g)).collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = by_id.contains_key(goal_id).then_some(goal_id);
    while let Some(id) = cursor {
        if !seen.insert(id) {
            break;
        }
        out.push(id.to_string());
        cursor = by_id.get(id).and_then(|g| g.parent_id.as_deref());
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(id: &str, org: &str, parent: Option<&str>) -> GoalNode {
        GoalNode {
            id: id.into(),
            org_id: org.into(),
            parent_id: parent.map(Into::into),
        }
    }

    #[test]
    fn parents_and_cycles() {
        let goals = vec![
            g("company", "o1", None),
            g("launch", "o1", Some("company")),
            g("pricing", "o1", Some("launch")),
            g("x", "o2", None),
        ];
        assert!(validate_parent(None, "o1", Some("launch"), &goals).is_ok());
        assert!(validate_parent(Some("company"), "o1", Some("pricing"), &goals).is_err());
        assert!(validate_parent(Some("pricing"), "o1", Some("company"), &goals).is_ok());
        assert!(validate_parent(None, "o1", Some("x"), &goals).is_err());
        assert!(matches!(
            validate_parent(None, "o1", Some("nope"), &goals),
            Err(OrgError::NotFound { .. })
        ));
    }

    #[test]
    fn links_and_ancestry() {
        let goals = vec![
            g("company", "o1", None),
            g("launch", "o1", Some("company")),
            g("pricing", "o1", Some("launch")),
        ];
        assert!(validate_link("o1", &goals[2]).is_ok());
        assert!(validate_link("o2", &goals[2]).is_err());
        assert_eq!(
            ancestry("pricing", &goals),
            vec!["company", "launch", "pricing"]
        );
        assert!(ancestry("missing", &goals).is_empty());
    }
}
