//! Saved view arrangements (`company_user_sidebar_preferences`; features
//! `navigation-preferences/preferences`, `tasks/organize`). One row per
//! (org, person, key). Rules and normalization are in `org_core::preferences`.
//!
//! Writing the value it already holds changes nothing and adds no Ledger
//! entry, so an idle toggle can't fill the Ledger.

use org_core::preferences::{SidebarChange, SidebarPrefs, TaskViewPrefs};
use org_core::{Actor, Id, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::orgs::load_org;
use crate::sql;
use crate::OrgStore;

const SIDEBAR: &str = "sidebar";
const TASK_VIEW: &str = "task_view";

/// The saved value, or the default if there is none or it no longer parses.
fn load<T: DeserializeOwned + Default>(
    c: &Connection,
    org_id: &str,
    user: &str,
    key: &str,
) -> Result<T> {
    let raw: Option<String> = c
        .query_row(
            "SELECT value FROM preferences WHERE org_id = ?1 AND user_id = ?2 AND key = ?3",
            params![org_id, user, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql::err)?;
    Ok(raw
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default())
}

fn save<T: Serialize>(
    tx: &Transaction<'_>,
    now: org_core::Timestamp,
    actor: &Actor,
    org_id: &str,
    key: &str,
    value: &T,
) -> Result<()> {
    load_org(tx, org_id)?;
    let text =
        serde_json::to_string(value).map_err(|e| org_core::OrgError::storage(e.to_string()))?;
    let changed = tx
        .execute(
            "INSERT INTO preferences (org_id, user_id, key, value, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (org_id, user_id, key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
             WHERE preferences.value <> excluded.value",
            params![org_id, actor.id_str(), key, text, sql::ts(now)],
        )
        .map_err(sql::err)?;
    if changed > 0 {
        ledger::record(
            tx,
            now,
            Entry::new(org_id, actor, "preference.updated", "org", org_id)
                .details(json!({ "key": key })),
        )?;
    }
    Ok(())
}

/// One sidebar shortcut (`navigation-preferences/navigation`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavLink {
    /// `task`, `agent` or `project`.
    pub kind: String,
    pub id: Id,
    /// "KITE-4 Fix login", the agent's or project's name.
    pub label: String,
}

/// The sidebar's Starred and Recent lists.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NavLinks {
    pub starred: Vec<NavLink>,
    /// Tasks I opened most recently (from Inbox read marks), newest first.
    pub recent: Vec<NavLink>,
}

/// Most recent tasks the sidebar lists.
const RECENT_LINKS: i64 = 6;
/// Most stars kept.
const MAX_STARS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Star {
    kind: String,
    id: Id,
}

/// A star's current label, or `None` when its record is gone or not in the org.
fn star_label(c: &Connection, org_id: &str, star: &Star) -> Result<Option<String>> {
    let sql = match star.kind.as_str() {
        "task" => "SELECT identifier || ' ' || title FROM tasks WHERE id = ?1 AND org_id = ?2",
        "agent" => {
            "SELECT name FROM agents WHERE id = ?1 AND org_id = ?2 AND status <> 'terminated'"
        }
        "project" => {
            "SELECT name FROM projects WHERE id = ?1 AND org_id = ?2 AND archived_at IS NULL"
        }
        _ => return Ok(None),
    };
    c.query_row(sql, params![star.id, org_id], |r| r.get(0))
        .optional()
        .map_err(sql::err)
}

fn nav_links(c: &Connection, org_id: &str, user: &str) -> Result<NavLinks> {
    let stars: Vec<Star> = load(c, org_id, user, "stars")?;
    let mut starred = Vec::new();
    for st in &stars {
        if let Some(label) = star_label(c, org_id, st)? {
            starred.push(NavLink {
                kind: st.kind.clone(),
                id: st.id.clone(),
                label,
            });
        }
    }
    let mut stmt = c
        .prepare(
            "SELECT t.id, t.identifier || ' ' || t.title FROM task_read_states r JOIN tasks t ON t.id = r.task_id
             WHERE r.user_id = ?1 AND t.org_id = ?2 AND t.conversation_agent_id IS NULL AND t.origin NOT IN ('status_card', 'skill_test', 'map_build')
             ORDER BY r.last_read_at DESC LIMIT ?3",
        )
        .map_err(sql::err)?;
    let recent = stmt
        .query_map(params![user, org_id, RECENT_LINKS], |r| {
            Ok(NavLink {
                kind: "task".into(),
                id: r.get(0)?,
                label: r.get(1)?,
            })
        })
        .map_err(sql::err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql::err)?;
    Ok(NavLinks { starred, recent })
}

impl OrgStore {
    /// `actor`'s Starred and Recent sidebar links in `org_id`. Stars whose record
    /// was deleted, archived or terminated are left out.
    pub fn nav_links(&self, actor: &Actor, org_id: &Id) -> Result<NavLinks> {
        self.read(|c| nav_links(c, org_id, actor.id_str()))
    }

    /// Star or unstar a task, agent or project for `actor`; returns the new lists.
    pub fn toggle_star(&self, actor: &Actor, org_id: &Id, kind: &str, id: &Id) -> Result<NavLinks> {
        self.write(|tx, now| {
            let star = Star {
                kind: kind.to_string(),
                id: id.clone(),
            };
            if star_label(tx, org_id, &star)?.is_none() {
                return Err(org_core::OrgError::not_found("That task, agent or project"));
            }
            let mut stars: Vec<Star> = load(tx, org_id, actor.id_str(), "stars")?;
            match stars.iter().position(|s| *s == star) {
                Some(i) => {
                    stars.remove(i);
                }
                None => {
                    if stars.len() >= MAX_STARS {
                        return Err(org_core::OrgError::invalid(format!(
                            "Up to {MAX_STARS} stars; unstar something first"
                        )));
                    }
                    stars.push(star);
                }
            }
            save(tx, now, actor, org_id, "stars", &stars)?;
            nav_links(tx, org_id, actor.id_str())
        })
    }

    /// `actor`'s primary agent in `org_id` (`agents/primary-agent`):
    /// the agent "ask anyone" goes to and new tasks default to. `None` when
    /// unset, or when that agent was terminated or moved out.
    pub fn primary_agent(&self, actor: &Actor, org_id: &Id) -> Result<Option<Id>> {
        self.read(|c| {
            let id: Option<Id> = load(c, org_id, actor.id_str(), "primary_agent")?;
            let Some(id) = id else { return Ok(None) };
            let live: bool = c
                .query_row("SELECT EXISTS (SELECT 1 FROM agents WHERE id = ?1 AND org_id = ?2 AND status <> 'terminated')", params![id, org_id], |r| r.get(0))
                .map_err(sql::err)?;
            Ok(live.then_some(id))
        })
    }

    /// Set or clear `actor`'s primary agent. The agent must be in the org and not terminated.
    pub fn set_primary_agent(
        &self,
        actor: &Actor,
        org_id: &Id,
        agent_id: Option<&Id>,
    ) -> Result<Option<Id>> {
        self.write(|tx, now| {
            if let Some(id) = agent_id {
                let ok: bool = tx
                    .query_row("SELECT EXISTS (SELECT 1 FROM agents WHERE id = ?1 AND org_id = ?2 AND status <> 'terminated')", params![id, org_id], |r| r.get(0))
                    .map_err(sql::err)?;
                if !ok {
                    return Err(org_core::OrgError::invalid("Pick an agent from this company"));
                }
            }
            save(tx, now, actor, org_id, "primary_agent", &agent_id)?;
            Ok(agent_id.cloned())
        })
    }

    /// The Company sidebar as this person arranged it, in line with today's sections.
    pub fn sidebar_prefs(&self, actor: &Actor, org_id: &Id) -> Result<SidebarPrefs> {
        self.read(|c| Ok(load::<SidebarPrefs>(c, org_id, actor.id_str(), SIDEBAR)?.normalized()))
    }

    /// Move a section or collapse a group, and return the result.
    pub fn update_sidebar(
        &self,
        actor: &Actor,
        org_id: &Id,
        change: &SidebarChange,
    ) -> Result<SidebarPrefs> {
        self.write(|tx, now| {
            let next = load::<SidebarPrefs>(tx, org_id, actor.id_str(), SIDEBAR)?
                .normalized()
                .apply(change)?;
            save(tx, now, actor, org_id, SIDEBAR, &next)?;
            Ok(next)
        })
    }

    /// How this person arranged Work → Tasks.
    pub fn task_view_prefs(&self, actor: &Actor, org_id: &Id) -> Result<TaskViewPrefs> {
        self.read(|c| Ok(load::<TaskViewPrefs>(c, org_id, actor.id_str(), TASK_VIEW)?.normalized()))
    }

    /// Save how Work → Tasks is arranged, and return what was saved.
    pub fn set_task_view_prefs(
        &self,
        actor: &Actor,
        org_id: &Id,
        prefs: TaskViewPrefs,
    ) -> Result<TaskViewPrefs> {
        let prefs = prefs.normalized();
        self.write(|tx, now| {
            save(tx, now, actor, org_id, TASK_VIEW, &prefs)?;
            Ok(prefs)
        })
    }
}
