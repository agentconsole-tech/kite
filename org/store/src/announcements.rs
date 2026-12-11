//! Announcement dismissals and experimental flags, store v33
//! (`navigation-preferences/announcements`, `developer-labs/route-gates`).
//! Rules (which announcement shows, which flags exist) are
//! `org_core::announcements`.
//!
//! Neither writes a Ledger row: the Ledger is per company, and these aren't
//! company data. A dismissal is one person's view across every company, and
//! a flag is a setting of this Mac (like read marks, they're preferences).

use org_core::announcements::{check_flag, Flag};
use org_core::{Actor, OrgError, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::{sql, OrgStore};

/// A flag with whether it's on here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlagState {
    #[serde(flatten)]
    pub flag: Flag,
    pub enabled: bool,
}

impl OrgStore {
    /// Announcement ids this person dismissed.
    pub fn dismissed_announcements(&self, user_id: &str) -> Result<Vec<String>> {
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT announcement_id FROM announcement_dismissals WHERE user_id = ?1")
                .map_err(sql::err)?;
            let rows = stmt.query_map([user_id], |r| r.get(0)).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Dismiss an announcement for this person, in every company. Dismissing twice is fine.
    pub fn dismiss_announcement(&self, user_id: &str, announcement_id: &str) -> Result<()> {
        if !org_core::announcements::announcements()
            .iter()
            .any(|a| a.id == announcement_id)
        {
            return Err(OrgError::not_found("Announcement"));
        }
        let now = sql::ts(self.now());
        self.read(|c| c.execute("INSERT OR IGNORE INTO announcement_dismissals (user_id, announcement_id, dismissed_at) VALUES (?1, ?2, ?3)", params![user_id, announcement_id, now]).map(|_| ()).map_err(sql::err))
    }

    /// Every known flag with its state here (off unless turned on).
    pub fn flag_states(&self) -> Result<Vec<FlagState>> {
        let on: Vec<String> = self.read(|c| {
            let mut stmt = c
                .prepare("SELECT flag_id FROM instance_flags WHERE enabled = 1")
                .map_err(sql::err)?;
            let rows = stmt.query_map([], |r| r.get(0)).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })?;
        Ok(org_core::announcements::flags()
            .into_iter()
            .map(|f| FlagState {
                enabled: on.contains(&f.id),
                flag: f,
            })
            .collect())
    }

    /// Refuse unless the flag is on here (what a gated surface checks first).
    pub fn require_flag(&self, flag_id: &str) -> Result<()> {
        let on = self
            .flag_states()?
            .into_iter()
            .any(|f| f.flag.id == flag_id && f.enabled);
        if on {
            Ok(())
        } else {
            Err(OrgError::forbidden(format!(
                "Turn on {} in Settings → Experimental first",
                check_flag(flag_id)?.label
            )))
        }
    }

    /// Turn a known flag on or off for this Mac (Board only).
    pub fn set_flag(&self, actor: &Actor, flag_id: &str, enabled: bool) -> Result<FlagState> {
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board changes experimental settings",
            ));
        }
        let flag = check_flag(flag_id)?;
        let now = sql::ts(self.now());
        self.read(|c| {
            c.execute(
                "INSERT INTO instance_flags (flag_id, enabled, updated_at) VALUES (?1, ?2, ?3) ON CONFLICT (flag_id) DO UPDATE SET enabled = excluded.enabled, updated_at = excluded.updated_at",
                params![flag_id, enabled, now],
            )
            .map(|_| ())
            .map_err(sql::err)
        })?;
        Ok(FlagState { flag, enabled })
    }
}
