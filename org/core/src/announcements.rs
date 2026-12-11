//! Product announcements and experimental flags
//! (`navigation-preferences/announcements`, `developer-labs/route-gates`,
//! `instance-operations/configuration`; `ui/src/components/AnnouncementWell.tsx`,
//! `ui/src/pages/InstanceExperimentalSettings.tsx`). Pure: the announcements
//! this build ships, which one to show, and the flag registry.
//!
//! - An announcement is shipped with the app (no server), shown on Home
//!   until the person dismisses it. Dismissals are **per person, across
//!   every company** (instance-wide user preferences, unlike
//!   company data), and an announcement stops showing after 60 days anyway.
//! - A flag turns on something that isn't ready for everyone. Each says what
//!   stage it's at, so a surface's status is never a guess: `experimental`
//!   (works, may change), `dev` (for contributors: labs and fixtures). Flags
//!   are per Mac (the instance), off unless turned on.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::{OrgError, Result};

/// How long an announcement stays up without being dismissed.
const SHOW_FOR_DAYS: i64 = 60;

/// One product announcement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Announcement {
    /// Stable id; dismissals refer to it.
    pub id: String,
    pub title: String,
    pub body: String,
    pub published: NaiveDate,
    /// A Company page section it points to (e.g. `skills`), if any.
    pub section: Option<String>,
}

fn note(
    id: &str,
    published: (i32, u32, u32),
    title: &str,
    body: &str,
    section: Option<&str>,
) -> Announcement {
    Announcement {
        id: id.into(),
        title: title.into(),
        body: body.into(),
        published: NaiveDate::from_ymd_opt(published.0, published.1, published.2)
            .unwrap_or_default(),
        section: section.map(Into::into),
    }
}

/// What this build announces, newest first.
pub fn announcements() -> Vec<Announcement> {
    let mut out = vec![
        note("2026-11-skill-studio", (2026, 11, 7), "Skill Studio", "Write your own skills, keep every save as a version, and test one with an agent before relying on it. Org → Skills → My Skills.", Some("skills")),
        note("2026-11-teams", (2026, 11, 7), "Add a whole team", "Agents → Teams adds an engineering, design, content or exec team in one go, paused until you're ready.", Some("agents")),
        note("2026-11-backups", (2026, 11, 7), "Backups and health", "Settings → Diagnostics now checks the company engine and backs up every Kite database to a folder you pick.", None),
    ];
    out.sort_by(|a, b| b.published.cmp(&a.published).then(a.id.cmp(&b.id)));
    out
}

/// The announcement to show today: the newest one not dismissed and not older than 60 days.
pub fn current<'a>(
    all: &'a [Announcement],
    dismissed: &[String],
    today: NaiveDate,
) -> Option<&'a Announcement> {
    all.iter()
        .filter(|a| a.published <= today && (today - a.published).num_days() <= SHOW_FOR_DAYS)
        .find(|a| !dismissed.contains(&a.id))
}

/// A flag's stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FlagStage {
    /// Works, may still change.
    Experimental,
    /// For contributors: design guide, labs, fixtures.
    Dev,
}

/// One flag in the registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flag {
    pub id: String,
    pub label: String,
    pub description: String,
    pub stage: FlagStage,
}

/// Every flag this build knows.
pub fn flags() -> Vec<Flag> {
    let f = |id: &str, label: &str, description: &str, stage| Flag {
        id: id.into(),
        label: label.into(),
        description: description.into(),
        stage,
    };
    vec![
        f("experimental.fast-responses", "Fast responses", "Company settings → AI services can post a one-line acknowledgement in a conversation while the agent works.", FlagStage::Experimental),
        f("experimental.conference-room", "Conference room", "Work → Conference room: one thread with several agents, each answering when addressed.", FlagStage::Experimental),
        f("dev.design-guide", "Design guide", "Settings → Developer shows Kite's shared components with every variant.", FlagStage::Dev),
        f("dev.interaction-lab", "Interaction lab", "Settings → Developer shows request cards (questions, confirmations, app and secret requests) in every state, from made-up data.", FlagStage::Dev),
        f("dev.performance", "Performance fixture", "Settings → Developer renders a long made-up task thread and reports how long it took.", FlagStage::Dev),
    ]
}

/// Check that `id` is a known flag.
pub fn check_flag(id: &str) -> Result<Flag> {
    flags()
        .into_iter()
        .find(|f| f.id == id)
        .ok_or_else(|| OrgError::not_found("Flag"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn the_newest_undismissed_recent_announcement_shows() {
        let all = vec![
            note("new", (2026, 11, 7), "N", "", None),
            note("old", (2026, 9, 1), "O", "", None),
        ];
        assert_eq!(current(&all, &[], d(2026, 11, 8)).unwrap().id, "new");
        assert_eq!(
            current(&all, &["new".into()], d(2026, 11, 8)).map(|a| a.id.as_str()),
            None,
            "old is past 60 days"
        );
        assert_eq!(
            current(&all, &["new".into()], d(2026, 10, 1)).unwrap().id,
            "old"
        );
        assert!(
            current(&all, &[], d(2026, 10, 20)).is_some_and(|a| a.id == "old"),
            "new isn't shown before it's published"
        );
        assert!(current(&all, &[], d(2027, 3, 1)).is_none(), "expired");
    }

    #[test]
    fn the_shipped_list_and_flags_are_well_formed() {
        let all = announcements();
        assert!(all.windows(2).all(|w| w[0].published >= w[1].published));
        let ids: std::collections::BTreeSet<_> = all.iter().map(|a| &a.id).collect();
        assert_eq!(ids.len(), all.len());
        let flag_ids: std::collections::BTreeSet<_> = flags().into_iter().map(|f| f.id).collect();
        assert_eq!(flag_ids.len(), flags().len());
        assert!(check_flag("dev.performance").is_ok() && check_flag("nope").is_err());
    }
}
