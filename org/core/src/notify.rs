//! Who gets told what (`server/src/realtime/task-toast-eligibility.ts`; feature
//! `inbox-search/toasts`). Toasts are personal feedback, not an activity feed.
//!
//! Rules, on Ledger entries, for the one local Board:
//! - The Board's own actions are always quiet.
//! - Requests addressed to the Board (approvals, questions, budget incidents,
//!   escalated recoveries) always notify: the Inbox counts them too.
//! - An explicit `@board` in an agent's comment or task description notifies.
//! - Other comments and status changes notify only on tasks the Board takes
//!   part in (the store decides that). Being able to see a task doesn't count.
//! - Retries, run starts and successful runs are quiet. A failed run reaches the
//!   Board only as `recovery.escalated`, after retries are used up.
//!
//! Kite adds **`NeedsYou`** to the toast rule, because a desktop founder may
//! not have the Inbox open. A `@board` token replaces the
//! `[Name](user://ID)` link: there is one local person and no user picker yet.
//! A sprint past its last day notifies once ("review it"), from a System
//! Ledger entry the engine writes at most once per sprint.

use std::collections::HashMap;

use chrono::Duration;
use serde::Serialize;

use crate::model::{Actor, Id, TaskStatus, Timestamp};

/// How long a repeat of the same kind stays quiet on one task.
pub const REPEAT_QUIET_SECS: i64 = 20;

str_enum! {
    /// Why the Board is being told, strongest first.
    NotifyKind {
        Mention => "mention",
        NeedsYou => "needs_you",
        Status => "status",
        Comment => "comment",
        /// The morning brief.
        Brief => "brief",
    }
}

impl NotifyKind {
    /// Lower wins when several events on one task are combined.
    fn rank(self) -> u8 {
        match self {
            NotifyKind::Mention => 0,
            NotifyKind::NeedsYou => 1,
            NotifyKind::Status => 2,
            NotifyKind::Comment => 3,
            NotifyKind::Brief => 4,
        }
    }
}

/// Where clicking a notification goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum NotifyTarget {
    /// The task panel.
    Task(Id),
    /// The conversation with this agent.
    Chat(Id),
    /// The Inbox.
    Inbox,
    /// The dashboard.
    Home,
    /// One sprint's page.
    Sprint(Id),
}

/// One toast or native notification, worded and ready to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    pub org_id: Id,
    pub kind: NotifyKind,
    pub title: String,
    pub body: String,
    /// The task it concerns, so a window already showing it can stay quiet.
    pub task_id: Option<Id>,
    pub target: NotifyTarget,
}

/// What a Ledger entry asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Nothing to say.
    Quiet,
    /// Always notify: addressed to the Board.
    NeedsYou,
    /// Always notify: explicit `@board`.
    Mention,
    /// The morning brief went out.
    Brief,
    /// Notify only if the Board takes part in the task.
    IfParticipating(NotifyKind),
}

/// Does `text` contain `@board` as a whole token (any case)? `me@board.com`
/// and `@boardroom` don't count.
pub fn mentions_board(text: &str) -> bool {
    const TOKEN: &str = "@board";
    let lower = text.to_ascii_lowercase();
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    lower.match_indices(TOKEN).any(|(i, _)| {
        let before_ok = !lower[..i].chars().next_back().is_some_and(is_word);
        let mut after = lower[i + TOKEN.len()..].chars();
        let after_ok = match after.next() {
            None => true,
            Some('.') => !after.next().is_some_and(char::is_alphanumeric),
            Some(c) => !is_word(c),
        };
        before_ok && after_ok
    })
}

/// Decide what one Ledger entry asks for. `text` is the comment body or task
/// description when the action has one; `to_status` is a status change's target.
pub fn classify(
    action: &str,
    actor: &Actor,
    text: Option<&str>,
    to_status: Option<TaskStatus>,
) -> Decision {
    if matches!(actor, Actor::Board(_)) {
        return Decision::Quiet;
    }
    if action == "brief.sent" {
        return Decision::Brief;
    }
    let mentioned = matches!(actor, Actor::Agent(_)) && text.is_some_and(mentions_board);
    match action {
        "approval.requested"
        | "interaction.created"
        | "budget.incident_opened"
        | "recovery.escalated"
        | "guard.new_red"
        | "flow.failed"
        | "sprint.ended" => Decision::NeedsYou,
        "task.commented" if mentioned => Decision::Mention,
        // Kite's own recovery notes are system comments; the escalation covers them.
        "task.commented" if matches!(actor, Actor::Agent(_)) => {
            Decision::IfParticipating(NotifyKind::Comment)
        }
        "task.created" if mentioned => Decision::Mention,
        "annotation.replied" | "annotation.created" if matches!(actor, Actor::Agent(_)) => {
            Decision::IfParticipating(NotifyKind::Comment)
        }
        "task.status_changed" => match to_status {
            Some(
                TaskStatus::InReview
                | TaskStatus::Blocked
                | TaskStatus::Done
                | TaskStatus::Cancelled,
            ) => Decision::IfParticipating(NotifyKind::Status),
            _ => Decision::Quiet,
        },
        _ => Decision::Quiet,
    }
}

/// The title for a status notification.
pub fn status_title(identifier: &str, to: TaskStatus) -> String {
    match to {
        TaskStatus::InReview => format!("{identifier} is ready for review"),
        TaskStatus::Blocked => format!("{identifier} is blocked"),
        TaskStatus::Done => format!("{identifier} is done"),
        TaskStatus::Cancelled => format!("{identifier} was cancelled"),
        other => format!("{identifier} is now {other}"),
    }
}

/// Combine one batch so each task speaks once, with its strongest reason.
/// A task's agent commenting and moving it to review is one notification.
/// Notifications without a task are kept as they are, in order.
pub fn coalesce(batch: Vec<Notification>) -> Vec<Notification> {
    let mut out: Vec<Notification> = Vec::with_capacity(batch.len());
    for n in batch {
        let same_task = n
            .task_id
            .as_ref()
            .and_then(|t| out.iter().position(|o| o.task_id.as_ref() == Some(t)));
        match same_task {
            Some(i) if n.kind.rank() < out[i].kind.rank() => out[i] = n,
            Some(i) if n.kind == out[i].kind => out[i] = n,
            Some(_) => {}
            None => out.push(n),
        }
    }
    out
}

/// Holds back repeats of the same kind on a task for [`REPEAT_QUIET_SECS`].
/// Mentions and requests are never held back: each one asks for something new.
#[derive(Debug, Default)]
pub struct Throttle {
    last: HashMap<(Id, NotifyKind), Timestamp>,
}

impl Throttle {
    /// True if this notification should be delivered now (and records it).
    pub fn allow(&mut self, n: &Notification, now: Timestamp) -> bool {
        let Some(task) = n
            .task_id
            .clone()
            .filter(|_| matches!(n.kind, NotifyKind::Comment | NotifyKind::Status))
        else {
            return true;
        };
        let window = Duration::seconds(REPEAT_QUIET_SECS);
        self.last.retain(|_, at| now - *at < window);
        let key = (task, n.kind);
        if self.last.contains_key(&key) {
            return false;
        }
        self.last.insert(key, now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn agent() -> Actor {
        Actor::Agent("a".into())
    }

    fn note(kind: NotifyKind, task: Option<&str>, title: &str) -> Notification {
        Notification {
            org_id: "o".into(),
            kind,
            title: title.into(),
            body: String::new(),
            task_id: task.map(Into::into),
            target: task.map_or(NotifyTarget::Inbox, |t| NotifyTarget::Task(t.into())),
        }
    }

    #[test]
    fn mention_needs_a_whole_token() {
        for yes in [
            "@board please look",
            "ping @Board.",
            "(@BOARD)",
            "@board",
            "hi @board, thanks",
        ] {
            assert!(mentions_board(yes), "{yes}");
        }
        for no in [
            "me@board.com",
            "@boardroom",
            "@board-member",
            "@board.io",
            "board",
            "",
        ] {
            assert!(!mentions_board(no), "{no}");
        }
    }

    #[test]
    fn the_boards_own_actions_are_always_quiet() {
        let b = Actor::Board("board".into());
        for action in [
            "approval.requested",
            "task.commented",
            "task.status_changed",
            "recovery.escalated",
        ] {
            assert_eq!(
                classify(action, &b, Some("@board"), Some(TaskStatus::Done)),
                Decision::Quiet,
                "{action}"
            );
        }
    }

    #[test]
    fn requests_always_notify_and_mentions_beat_participation() {
        assert_eq!(
            classify("approval.requested", &agent(), None, None),
            Decision::NeedsYou
        );
        assert_eq!(
            classify("recovery.escalated", &Actor::System, None, None),
            Decision::NeedsYou
        );
        assert_eq!(
            classify("task.commented", &agent(), Some("done @board"), None),
            Decision::Mention
        );
        assert_eq!(
            classify("task.commented", &agent(), Some("done"), None),
            Decision::IfParticipating(NotifyKind::Comment)
        );
        assert_eq!(
            classify("task.created", &agent(), Some("for @board"), None),
            Decision::Mention
        );
        assert_eq!(
            classify("task.created", &agent(), Some("subtask"), None),
            Decision::Quiet
        );
    }

    #[test]
    fn the_brief_notifies() {
        assert_eq!(
            classify("brief.sent", &Actor::System, None, None),
            Decision::Brief
        );
    }

    #[test]
    fn progress_and_system_notes_are_quiet() {
        assert_eq!(
            classify(
                "task.status_changed",
                &agent(),
                None,
                Some(TaskStatus::InProgress)
            ),
            Decision::Quiet
        );
        assert_eq!(
            classify(
                "task.status_changed",
                &Actor::System,
                None,
                Some(TaskStatus::InReview)
            ),
            Decision::IfParticipating(NotifyKind::Status)
        );
        assert_eq!(
            classify("task.commented", &Actor::System, Some("Retrying"), None),
            Decision::Quiet
        );
        for action in [
            "run.started",
            "run.finished",
            "run.queued",
            "recovery.scheduled",
            "task.checked_out",
        ] {
            assert_eq!(
                classify(action, &Actor::System, None, None),
                Decision::Quiet,
                "{action}"
            );
        }
    }

    #[test]
    fn a_batch_speaks_once_per_task_with_its_strongest_reason() {
        let out = coalesce(vec![
            note(NotifyKind::Comment, Some("t1"), "comment"),
            note(NotifyKind::Status, Some("t1"), "review"),
            note(NotifyKind::Comment, Some("t1"), "later comment"),
            note(NotifyKind::NeedsYou, None, "budget"),
            note(NotifyKind::NeedsYou, None, "approval"),
            note(NotifyKind::Comment, Some("t2"), "other"),
        ]);
        assert_eq!(
            out.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(),
            ["review", "budget", "approval", "other"]
        );
    }

    #[test]
    fn repeats_are_held_back_but_requests_are_not() {
        let t0 = Utc.with_ymd_and_hms(2026, 10, 31, 12, 0, 0).unwrap();
        let mut th = Throttle::default();
        let c = note(NotifyKind::Comment, Some("t"), "c");
        assert!(th.allow(&c, t0));
        assert!(!th.allow(&c, t0 + Duration::seconds(REPEAT_QUIET_SECS - 1)));
        assert!(
            th.allow(&note(NotifyKind::Status, Some("t"), "s"), t0),
            "another kind"
        );
        assert!(
            th.allow(&note(NotifyKind::Comment, Some("u"), "c"), t0),
            "another task"
        );
        assert!(
            th.allow(&c, t0 + Duration::seconds(REPEAT_QUIET_SECS)),
            "window over"
        );
        let m = note(NotifyKind::Mention, Some("t"), "m");
        assert!(th.allow(&m, t0) && th.allow(&m, t0));
    }
}
