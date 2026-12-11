//! Personal task Inbox (`inbox-search/views` and `triage`): which
//! tasks are "mine", which are unread, and when an archived or snoozed task
//! comes back. Pure rules; `org-store::inbox` gathers the signals with SQL
//! and the Company Inbox page shows the result.
//!
//! Ported from `issues.ts` (`touchedByUserCondition`,
//! `unreadForUserCondition`, `inboxVisibleForUserCondition`) for Kite's one
//! person per local Board:
//!
//! - **Mine**: I created it, it's assigned to me, I commented on it, or a
//!   request on it is waiting on me.
//! - **Unread**: mine, and since I last read or commented there's a comment
//!   from someone else or a new request for me.
//! - **Archived** hides a task from my views (never changes the task) until
//!   something needs me again after the archive: a new request, a move to
//!   review, blocked or done, or a comment that mentions `@board`. Agents'
//!   ordinary comments don't bring it back.
//! - **Snoozed** is an archive that ends on its own at a set time
//!   ([`snooze_until`](crate::inbox::snooze_until)).

use chrono::{DateTime, Datelike, Duration, Local, NaiveTime, TimeZone, Utc, Weekday};
use serde::{Deserialize, Serialize};

use crate::model::{TaskStatus, Timestamp};

/// How far back the Recent view looks.
pub const RECENT_DAYS: i64 = 7;

str_enum!(
    /// A saved Inbox view.
    InboxView {
        /// Tasks I'm part of.
        Mine => "mine",
        /// Mine, with something new since I last looked.
        Unread => "unread",
        /// Mine, touched in the last [`RECENT_DAYS`] days.
        Recent => "recent",
        /// Every blocked task in the company.
        Blocked => "blocked",
        /// Every task in the company.
        All => "all",
        /// What I archived or snoozed, to bring back.
        Archived => "archived",
    }
);

impl InboxView {
    /// Tab label.
    pub fn label(self) -> &'static str {
        match self {
            InboxView::Mine => "Mine",
            InboxView::Unread => "Unread",
            InboxView::Recent => "Recent",
            InboxView::Blocked => "Blocked",
            InboxView::All => "All",
            InboxView::Archived => "Archived",
        }
    }
}

/// Everything the rules need to know about one task, for one person.
#[derive(Debug, Clone, Default)]
pub struct TaskSignals {
    pub status: Option<TaskStatus>,
    pub created_by_me: bool,
    pub assigned_to_me: bool,
    pub my_last_comment_at: Option<Timestamp>,
    /// Newest comment by anyone else.
    pub other_last_comment_at: Option<Timestamp>,
    /// Newest comment by someone else that mentions `@board`.
    pub mentioned_at: Option<Timestamp>,
    /// Newest open request addressed to me.
    pub pending_request_at: Option<Timestamp>,
    /// Newest move to in review, blocked or done.
    pub attention_status_at: Option<Timestamp>,
    pub last_read_at: Option<Timestamp>,
    pub archived_at: Option<Timestamp>,
    pub snoozed_until: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

/// Where a task stands in my Inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InboxFlags {
    pub mine: bool,
    pub unread: bool,
    /// Archived or snoozed and nothing has brought it back.
    pub hidden: bool,
    /// Hidden by a snooze that hasn't ended.
    pub snoozed: bool,
}

fn after(t: Option<Timestamp>, since: Option<Timestamp>) -> bool {
    match (t, since) {
        (Some(t), Some(s)) => t > s,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// The flags for one task at `now`.
pub fn flags(s: &TaskSignals, now: Timestamp) -> InboxFlags {
    let mine = s.created_by_me
        || s.assigned_to_me
        || s.my_last_comment_at.is_some()
        || s.pending_request_at.is_some();
    let seen = s.last_read_at.max(s.my_last_comment_at);
    let unread =
        mine && (after(s.other_last_comment_at, seen) || after(s.pending_request_at, seen));
    let (hidden, snoozed) = match s.archived_at {
        None => (false, false),
        Some(at) => {
            let back = after(s.pending_request_at, Some(at))
                || after(s.attention_status_at, Some(at))
                || after(s.mentioned_at, Some(at));
            let snooze_over = s.snoozed_until.is_some_and(|until| until <= now);
            let hidden = !back && !snooze_over;
            (hidden, hidden && s.snoozed_until.is_some())
        }
    };
    InboxFlags {
        mine,
        unread,
        hidden,
        snoozed,
    }
}

/// Is the task in `view`?
pub fn in_view(view: InboxView, s: &TaskSignals, f: InboxFlags, now: Timestamp) -> bool {
    match view {
        InboxView::Archived => f.hidden,
        _ if f.hidden => false,
        InboxView::Mine => f.mine,
        InboxView::Unread => f.mine && f.unread,
        InboxView::Recent => {
            f.mine
                && s.updated_at
                    .is_some_and(|u| now - u <= Duration::days(RECENT_DAYS))
        }
        InboxView::Blocked => s.status == Some(TaskStatus::Blocked),
        InboxView::All => true,
    }
}

/// Why a task is in my Inbox, newest reason first. `None` when it isn't mine.
pub fn reason(s: &TaskSignals, f: InboxFlags) -> Option<&'static str> {
    if !f.mine {
        return None;
    }
    Some(if s.pending_request_at.is_some() {
        "Waiting on you"
    } else if f.unread {
        "New comment"
    } else if s.assigned_to_me {
        "Assigned to you"
    } else if s.my_last_comment_at.is_some() {
        "You commented"
    } else {
        "You created it"
    })
}

str_enum!(
    /// When a snooze ends.
    SnoozePreset {
        /// Three hours from now.
        LaterToday => "later_today",
        /// 9 AM tomorrow.
        Tomorrow => "tomorrow",
        /// 9 AM next Monday.
        NextWeek => "next_week",
    }
);

fn at_nine<Tz: TimeZone>(day: DateTime<Tz>) -> Timestamp {
    let tz = day.timezone();
    let naive = day
        .date_naive()
        .and_time(NaiveTime::from_hms_opt(9, 0, 0).expect("valid"));
    tz.from_local_datetime(&naive)
        .earliest()
        .unwrap_or(day)
        .with_timezone(&Utc)
}

/// When a snooze set at `now` (in the person's local time zone `local`) ends.
pub fn snooze_until<Tz: TimeZone>(preset: SnoozePreset, local: DateTime<Tz>) -> Timestamp {
    match preset {
        SnoozePreset::LaterToday => (local + Duration::hours(3)).with_timezone(&Utc),
        SnoozePreset::Tomorrow => at_nine(local + Duration::days(1)),
        SnoozePreset::NextWeek => {
            let weekday = local.weekday();
            let ahead = if weekday == Weekday::Mon {
                7
            } else {
                7 - weekday.num_days_from_monday() as i64
            };
            at_nine(local + Duration::days(ahead))
        }
    }
}

/// [`snooze_until`] in this machine's time zone.
pub fn snooze_until_local(preset: SnoozePreset, now: Timestamp) -> Timestamp {
    snooze_until(preset, now.with_timezone(&Local))
}

/// One task row in an Inbox view, ready to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxTask {
    pub task_id: String,
    pub identifier: String,
    pub title: String,
    pub status: TaskStatus,
    /// "In review", "Blocked", …
    pub status_label: String,
    pub assignee: Option<String>,
    pub unread: bool,
    /// Why it's here ("Waiting on you", "New comment", …); `None` outside Mine.
    pub reason: Option<String>,
    pub archived: bool,
    pub snoozed_until: Option<Timestamp>,
    pub updated_at: Timestamp,
}

/// A view's rows plus every tab's count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxTasksView {
    pub view: InboxView,
    pub tabs: Vec<InboxTab>,
    pub rows: Vec<InboxTask>,
}

/// One tab and how many tasks it holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxTab {
    pub view: InboxView,
    pub label: String,
    pub count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t(m: i64) -> Option<Timestamp> {
        Some(Utc.with_ymd_and_hms(2026, 11, 7, 12, 0, 0).unwrap() + Duration::minutes(m))
    }

    fn now() -> Timestamp {
        t(1000).unwrap()
    }

    #[test]
    fn mine_needs_a_personal_link() {
        let none = TaskSignals::default();
        assert!(!flags(&none, now()).mine);
        for s in [
            TaskSignals {
                created_by_me: true,
                ..Default::default()
            },
            TaskSignals {
                assigned_to_me: true,
                ..Default::default()
            },
            TaskSignals {
                my_last_comment_at: t(0),
                ..Default::default()
            },
            TaskSignals {
                pending_request_at: t(0),
                ..Default::default()
            },
        ] {
            assert!(flags(&s, now()).mine, "{s:?}");
        }
        // Only someone else's activity doesn't make it mine.
        assert!(
            !flags(
                &TaskSignals {
                    other_last_comment_at: t(5),
                    ..Default::default()
                },
                now()
            )
            .mine
        );
    }

    #[test]
    fn unread_is_news_since_i_last_read_or_wrote() {
        let mut s = TaskSignals {
            created_by_me: true,
            other_last_comment_at: t(10),
            ..Default::default()
        };
        assert!(flags(&s, now()).unread);
        s.last_read_at = t(11);
        assert!(!flags(&s, now()).unread);
        s.other_last_comment_at = t(12);
        assert!(flags(&s, now()).unread);
        s.my_last_comment_at = t(13);
        assert!(!flags(&s, now()).unread, "replying counts as reading");
        s.pending_request_at = t(14);
        assert!(flags(&s, now()).unread, "a new request is news");
    }

    #[test]
    fn archive_hides_until_something_needs_me_again() {
        let base = TaskSignals {
            created_by_me: true,
            archived_at: t(20),
            ..Default::default()
        };
        assert!(flags(&base, now()).hidden);
        // An agent's ordinary comment doesn't bring it back.
        assert!(
            flags(
                &TaskSignals {
                    other_last_comment_at: t(30),
                    ..base.clone()
                },
                now()
            )
            .hidden
        );
        for back in [
            TaskSignals {
                pending_request_at: t(30),
                ..base.clone()
            },
            TaskSignals {
                attention_status_at: t(30),
                ..base.clone()
            },
            TaskSignals {
                mentioned_at: t(30),
                ..base.clone()
            },
        ] {
            assert!(!flags(&back, now()).hidden, "{back:?}");
        }
        // Things from before the archive don't count.
        assert!(
            flags(
                &TaskSignals {
                    attention_status_at: t(10),
                    ..base
                },
                now()
            )
            .hidden
        );
    }

    #[test]
    fn a_snooze_ends_on_its_own() {
        let s = TaskSignals {
            created_by_me: true,
            archived_at: t(0),
            snoozed_until: t(2000),
            ..Default::default()
        };
        let f = flags(&s, now());
        assert!(f.hidden && f.snoozed);
        assert!(!flags(&s, t(2000).unwrap()).hidden);
    }

    #[test]
    fn views_and_reasons() {
        let n = now();
        let blocked = TaskSignals {
            status: Some(TaskStatus::Blocked),
            updated_at: t(0),
            ..Default::default()
        };
        let f = flags(&blocked, n);
        assert!(
            in_view(InboxView::Blocked, &blocked, f, n) && in_view(InboxView::All, &blocked, f, n)
        );
        assert!(!in_view(InboxView::Mine, &blocked, f, n));
        let mine_old = TaskSignals {
            assigned_to_me: true,
            updated_at: Some(n - Duration::days(RECENT_DAYS + 1)),
            ..Default::default()
        };
        let f = flags(&mine_old, n);
        assert!(
            in_view(InboxView::Mine, &mine_old, f, n)
                && !in_view(InboxView::Recent, &mine_old, f, n)
        );
        assert_eq!(reason(&mine_old, f), Some("Assigned to you"));
        let archived = TaskSignals {
            assigned_to_me: true,
            archived_at: t(0),
            ..Default::default()
        };
        let f = flags(&archived, n);
        assert!(
            in_view(InboxView::Archived, &archived, f, n)
                && !in_view(InboxView::All, &archived, f, n)
        );
        let waiting = TaskSignals {
            pending_request_at: t(0),
            ..Default::default()
        };
        assert_eq!(reason(&waiting, flags(&waiting, n)), Some("Waiting on you"));
    }

    #[test]
    fn snooze_presets_land_on_sensible_local_times() {
        let tz = chrono::FixedOffset::east_opt(5 * 3600 + 1800).unwrap();
        let fri = tz.with_ymd_and_hms(2026, 11, 6, 22, 30, 0).unwrap(); // a Friday night
        assert_eq!(
            snooze_until(SnoozePreset::LaterToday, fri),
            (fri + Duration::hours(3)).with_timezone(&Utc)
        );
        assert_eq!(
            snooze_until(SnoozePreset::Tomorrow, fri),
            tz.with_ymd_and_hms(2026, 11, 7, 9, 0, 0)
                .unwrap()
                .with_timezone(&Utc)
        );
        assert_eq!(
            snooze_until(SnoozePreset::NextWeek, fri),
            tz.with_ymd_and_hms(2026, 11, 9, 9, 0, 0)
                .unwrap()
                .with_timezone(&Utc)
        );
        let mon = tz.with_ymd_and_hms(2026, 11, 9, 8, 0, 0).unwrap();
        assert_eq!(
            snooze_until(SnoozePreset::NextWeek, mon),
            tz.with_ymd_and_hms(2026, 11, 16, 9, 0, 0)
                .unwrap()
                .with_timezone(&Utc)
        );
    }
}
