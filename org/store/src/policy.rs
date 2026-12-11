//! "Always allow" rules for the policy gate (`org_core::policy`). Only the
//! Board creates or removes them (an agent can't widen its own permissions
//! or edit its own principal permission grants).

use org_core::policy::Rule;
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::params;
use serde::Serialize;
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

/// A saved "always allow" rule.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyRule {
    pub id: Id,
    pub agent_id: Id,
    pub tool: String,
    /// Shell rules: command prefix; other tools: empty (whole tool).
    pub pattern: String,
    pub created_at: Timestamp,
}

impl OrgStore {
    /// Save an "always allow" rule (Board only).
    pub fn add_policy_rule(
        &self,
        actor: &Actor,
        agent_id: &Id,
        tool: &str,
        pattern: &str,
    ) -> Result<PolicyRule> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board can add an always-allow rule",
            ));
        }
        let tool = tool.trim();
        if tool.is_empty() {
            return Err(OrgError::invalid("A rule needs a tool"));
        }
        if tool == "Bash" && pattern.trim().is_empty() {
            return Err(OrgError::invalid(
                "A shell rule needs a command prefix; allowing every command isn't a rule",
            ));
        }
        self.write(|tx, now| {
            let agent = load_agent(tx, agent_id)?;
            tx.execute(
                "INSERT OR IGNORE INTO policy_rules (id, org_id, agent_id, tool, pattern, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![sql::new_id(), agent.org_id, agent_id, tool, pattern.trim(), actor.id_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            let rule = tx
                .query_row("SELECT id, created_at FROM policy_rules WHERE agent_id = ?1 AND tool = ?2 AND pattern = ?3", params![agent_id, tool, pattern.trim()], |r| {
                    Ok(PolicyRule { id: r.get(0)?, agent_id: agent_id.clone(), tool: tool.to_string(), pattern: pattern.trim().to_string(), created_at: sql::get_ts(r, "created_at")? })
                })
                .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&agent.org_id, actor, "policy.rule_added", "agent", agent_id).agent(agent_id).details(json!({ "tool": tool, "pattern": rule.pattern })))?;
            Ok(rule)
        })
    }

    /// Delete an "always allow" rule (Board only).
    pub fn remove_policy_rule(&self, actor: &Actor, rule_id: &Id) -> Result<()> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board can remove a rule"));
        }
        self.write(|tx, now| {
            let (org_id, agent_id, tool): (String, String, String) = tx
                .query_row(
                    "SELECT org_id, agent_id, tool FROM policy_rules WHERE id = ?1",
                    [rule_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|_| OrgError::not_found("Rule"))?;
            tx.execute("DELETE FROM policy_rules WHERE id = ?1", [rule_id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&org_id, actor, "policy.rule_removed", "agent", &agent_id)
                    .agent(&agent_id)
                    .details(json!({ "tool": tool })),
            )?;
            Ok(())
        })
    }

    /// An agent's "always allow" rules.
    pub fn policy_rules(&self, agent_id: &str) -> Result<Vec<PolicyRule>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM policy_rules WHERE agent_id = ?1 ORDER BY tool, pattern")
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([agent_id], |r| {
                    Ok(PolicyRule {
                        id: r.get("id")?,
                        agent_id: r.get("agent_id")?,
                        tool: r.get("tool")?,
                        pattern: r.get("pattern")?,
                        created_at: sql::get_ts(r, "created_at")?,
                    })
                })
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Rules in the form the gate uses.
    pub fn gate_rules(&self, agent_id: &str) -> Result<Vec<Rule>> {
        Ok(self
            .policy_rules(agent_id)?
            .into_iter()
            .map(|r| Rule {
                tool: r.tool,
                pattern: r.pattern,
            })
            .collect())
    }
}
