//! Orgs (`companies`, features `companies/selection`,
//! `companies/identity`). Every other record is org-scoped. The task
//! prefix (`KIT` in `KIT-42`) is derived from the name and unique across
//! orgs, matching the `issue_prefix` shape.

use org_core::{Actor, Id, Org, OrgError, Result};
use rusqlite::{params, OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};

use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

/// What creating an org takes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewOrg {
    pub name: String,
    pub description: Option<String>,
    /// Optional; derived from the name when missing.
    pub task_prefix: Option<String>,
    pub repo_path: Option<String>,
    pub require_board_approval_for_new_agents: bool,
}

/// Org fields to change (`None` = leave alone).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OrgPatch {
    pub name: Option<String>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub description: Option<Option<String>>,
    #[serde(deserialize_with = "org_core::serde_util::double_option")]
    pub repo_path: Option<Option<String>>,
    pub require_board_approval_for_new_agents: Option<bool>,
}

pub(crate) fn row_to_org(r: &Row<'_>) -> rusqlite::Result<Org> {
    Ok(Org {
        id: r.get("id")?,
        name: r.get("name")?,
        description: r.get("description")?,
        task_prefix: r.get("task_prefix")?,
        task_counter: r.get("task_counter")?,
        repo_path: r.get("repo_path")?,
        require_board_approval_for_new_agents: sql::get_bool(
            r,
            "require_board_approval_for_new_agents",
        )?,
        paused_at: sql::get_ts_opt(r, "paused_at")?,
        archived_at: sql::get_ts_opt(r, "archived_at")?,
        created_at: sql::get_ts(r, "created_at")?,
        updated_at: sql::get_ts(r, "updated_at")?,
    })
}

pub(crate) fn load_org(conn: &rusqlite::Connection, id: &str) -> Result<Org> {
    conn.query_row("SELECT * FROM orgs WHERE id = ?1", [id], row_to_org)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Org"))
}

/// Up to 4 uppercase letters: initials of a multi-word name, otherwise the
/// first letters. `Northwind Labs` → `NL`, `Kite` → `KITE`.
pub fn derive_prefix(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let raw: String = if words.len() >= 2 {
        words.iter().filter_map(|w| w.chars().next()).collect()
    } else {
        words.first().copied().unwrap_or("").chars().collect()
    };
    let p: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .take(4)
        .collect::<String>()
        .to_ascii_uppercase();
    if p.is_empty() {
        "ORG".into()
    } else {
        p
    }
}

fn validate_prefix(p: &str) -> Result<String> {
    let p = p.trim().to_ascii_uppercase();
    if p.is_empty()
        || p.len() > 8
        || !p.chars().all(|c| c.is_ascii_alphanumeric())
        || !p.starts_with(|c: char| c.is_ascii_alphabetic())
    {
        return Err(OrgError::invalid(
            "A task prefix is 1–8 letters or digits and starts with a letter",
        ));
    }
    Ok(p)
}

fn prefix_taken(tx: &Transaction<'_>, p: &str) -> Result<bool> {
    tx.query_row("SELECT 1 FROM orgs WHERE task_prefix = ?1", [p], |_| Ok(()))
        .optional()
        .map(|o| o.is_some())
        .map_err(sql::err)
}

fn require_board(actor: &Actor, what: &str) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden(format!("Only the Board can {what}")))
    }
}

/// Insert an org in an open transaction, deriving its prefix and writing its Ledger entry.
pub(crate) fn insert_org(
    tx: &Transaction<'_>,
    now: org_core::Timestamp,
    actor: &Actor,
    name: &str,
    new: &NewOrg,
) -> Result<Org> {
    let prefix = match &new.task_prefix {
        Some(p) => {
            let p = validate_prefix(p)?;
            if prefix_taken(tx, &p)? {
                return Err(OrgError::conflict(
                    format!("Another org already uses the prefix {p}"),
                    None,
                ));
            }
            p
        }
        None => {
            let base = derive_prefix(name);
            let mut p = base.clone();
            let mut n = 2;
            while prefix_taken(tx, &p)? {
                p = format!("{base}{n}");
                n += 1;
            }
            p
        }
    };
    let id = sql::new_id();
    tx.execute(
        "INSERT INTO orgs (id, name, description, task_prefix, repo_path, require_board_approval_for_new_agents, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        params![id, name, new.description, prefix, new.repo_path, new.require_board_approval_for_new_agents as i64, sql::ts(now)],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(&id, actor, "org.created", "org", &id)
            .details(serde_json::json!({ "name": name, "taskPrefix": prefix })),
    )?;
    // Every company starts with a warn-only monthly budget, so spend is never
    // unwatched; nothing pauses until the Board turns the hard stop on.
    let policy = sql::new_id();
    let amount = org_core::budget::DEFAULT_ORG_BUDGET;
    tx.execute(
        "INSERT INTO budget_policies (id, org_id, scope, scope_id, amount_micros, warn_percent, hard_stop, active, created_at, updated_at)
         VALUES (?1, ?2, 'org', ?2, ?3, ?4, 0, 1, ?5, ?5)",
        params![policy, id, amount.micros(), org_core::budget::DEFAULT_WARN_PERCENT as i64, sql::ts(now)],
    )
    .map_err(sql::err)?;
    ledger::record(
        tx,
        now,
        Entry::new(&id, actor, "budget.set", "budget_policy", &policy)
            .details(serde_json::json!({ "scope": "org", "scopeId": id, "amount": amount, "warnPercent": org_core::budget::DEFAULT_WARN_PERCENT, "hardStop": false, "default": true })),
    )?;
    load_org(tx, &id)
}

impl OrgStore {
    /// Create an org; its task prefix is derived from the name and kept unique.
    pub fn create_org(&self, actor: &Actor, new: NewOrg) -> Result<Org> {
        require_board(actor, "create an org")?;
        let name = new.name.trim().to_string();
        if name.is_empty() {
            return Err(OrgError::invalid("An org needs a name"));
        }
        self.write(|tx, now| insert_org(tx, now, actor, &name, &new))
    }

    /// One org.
    pub fn org(&self, id: &str) -> Result<Org> {
        self.read(|c| load_org(c, id))
    }

    /// Active orgs first, then archived; each by name.
    pub fn orgs(&self) -> Result<Vec<Org>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT * FROM orgs ORDER BY archived_at IS NOT NULL, name COLLATE NOCASE")
                .map_err(sql::err)?;
            let rows = stmt.query_map([], row_to_org).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// The company's logo: its asset hash and content type, or `None`.
    pub fn org_logo(&self, org_id: &Id) -> Result<Option<(String, String)>> {
        self.read(|c| {
            load_org(c, org_id)?;
            c.query_row(
                "SELECT logo_sha256, logo_type FROM orgs WHERE id = ?1",
                [org_id],
                |r| {
                    Ok(
                        match (
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, Option<String>>(1)?,
                        ) {
                            (Some(sha), Some(kind)) => Some((sha, kind)),
                            _ => None,
                        },
                    )
                },
            )
            .map_err(sql::err)
        })
    }

    /// Set (an asset hash and content type, already stored) or clear the company logo. Board only.
    pub fn set_org_logo(
        &self,
        actor: &Actor,
        org_id: &Id,
        logo: Option<(&str, &str)>,
    ) -> Result<()> {
        require_board(actor, "change the company logo")?;
        self.write(|tx, now| {
            load_org(tx, org_id)?;
            tx.execute(
                "UPDATE orgs SET logo_sha256 = ?2, logo_type = ?3, updated_at = ?4 WHERE id = ?1",
                params![org_id, logo.map(|l| l.0), logo.map(|l| l.1), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    org_id,
                    actor,
                    if logo.is_some() {
                        "org.logo_set"
                    } else {
                        "org.logo_removed"
                    },
                    "org",
                    org_id,
                ),
            )?;
            Ok(())
        })
    }

    /// Change an org's settings.
    pub fn update_org(&self, actor: &Actor, id: &Id, patch: OrgPatch) -> Result<Org> {
        require_board(actor, "change org settings")?;
        self.write(|tx, now| {
            let before = load_org(tx, id)?;
            let mut changed = serde_json::Map::new();
            let name = match patch.name {
                Some(n) if n.trim().is_empty() => return Err(OrgError::invalid("An org needs a name")),
                Some(n) if n.trim() != before.name => {
                    changed.insert("name".into(), n.trim().into());
                    n.trim().to_string()
                }
                _ => before.name.clone(),
            };
            let description = patch.description.unwrap_or(before.description.clone());
            if description != before.description {
                changed.insert("description".into(), serde_json::json!(description));
            }
            let repo_path = patch.repo_path.unwrap_or(before.repo_path.clone());
            if repo_path != before.repo_path {
                changed.insert("repoPath".into(), serde_json::json!(repo_path));
            }
            let approval = patch.require_board_approval_for_new_agents.unwrap_or(before.require_board_approval_for_new_agents);
            if approval != before.require_board_approval_for_new_agents {
                changed.insert("requireBoardApprovalForNewAgents".into(), approval.into());
            }
            if changed.is_empty() {
                return Ok(before);
            }
            tx.execute(
                "UPDATE orgs SET name = ?2, description = ?3, repo_path = ?4, require_board_approval_for_new_agents = ?5, updated_at = ?6 WHERE id = ?1",
                params![id, name, description, repo_path, approval as i64, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(id, actor, "org.updated", "org", id).details(serde_json::Value::Object(changed)))?;
            load_org(tx, id)
        })
    }

    /// Archive or restore (`companies/archive`); data is kept.
    pub fn set_org_archived(&self, actor: &Actor, id: &Id, archived: bool) -> Result<Org> {
        require_board(actor, "archive an org")?;
        self.write(|tx, now| {
            let org = load_org(tx, id)?;
            if org.archived_at.is_some() == archived {
                return Ok(org);
            }
            tx.execute(
                "UPDATE orgs SET archived_at = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, archived.then(|| sql::ts(now)), sql::ts(now)],
            )
            .map_err(sql::err)?;
            let action = if archived {
                "org.archived"
            } else {
                "org.restored"
            };
            ledger::record(tx, now, Entry::new(id, actor, action, "org", id))?;
            load_org(tx, id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::derive_prefix;

    #[test]
    fn prefixes() {
        assert_eq!(derive_prefix("Kite"), "KITE");
        assert_eq!(derive_prefix("Northwind Labs"), "NL");
        assert_eq!(derive_prefix("acme-corp inc"), "ACI");
        assert_eq!(derive_prefix("Zero260"), "ZERO");
        assert_eq!(derive_prefix("  !!  "), "ORG");
        assert_eq!(derive_prefix("Very Long Company Name Here"), "VLCN");
    }
}
