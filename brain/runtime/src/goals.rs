//! The user's goals as the Goals panel shows them, and the edits it makes.
//!
//! Goals are mostly learned from chat (the consolidation loop's extraction,
//! `pipeline::consolidation`), so the panel exists to let the user see what
//! Brain thinks they're working on, add one by hand, and close one Brain
//! got wrong or that's finished — otherwise a mistaken goal would keep
//! earning wakeups. Everything here returns [`GoalView`], already worded
//! and sorted, so the UI only renders it.

use chrono::{DateTime, Utc};
use memory::{Goal, GoalStatus, GoalStore};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::Brain;

/// Who goals belong to; matches `pipeline::consolidation`'s subject.
pub(crate) const GOAL_SUBJECT: &str = "user";

/// Momentum below this counts as "gone quiet": the goal wakeup loop may
/// nudge it and the panel marks it. With a new goal's week-long tau this is
/// roughly ten days without a mention.
pub(crate) const QUIET_FLOOR: f64 = 0.25;

/// How many closed (completed or dropped) goals the panel lists.
const CLOSED_SHOWN: usize = 10;

/// One goal, ready to render.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GoalView {
    pub id: Uuid,
    pub title: String,
    pub status: GoalStatusView,
    /// 0–100.
    pub progress_percent: u8,
    /// "due today", "due in 3 days", "2 days overdue"; `None` without a deadline.
    pub deadline_label: Option<String>,
    /// Active and not mentioned in a while (momentum under [`QUIET_FLOOR`]):
    /// Brain may bring it up on its own.
    pub quiet: bool,
    /// When Brain last brought it up on its own.
    pub last_nudged: Option<DateTime<Utc>>,
}

/// A goal's state, as both the panel shows it and [`Brain::set_goal_status`] accepts it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GoalStatusView {
    Active,
    Completed,
    Abandoned,
}

impl From<GoalStatus> for GoalStatusView {
    fn from(status: GoalStatus) -> Self {
        match status {
            GoalStatus::Active => Self::Active,
            GoalStatus::Completed => Self::Completed,
            GoalStatus::Abandoned => Self::Abandoned,
        }
    }
}

fn deadline_label(deadline: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<String> {
    let days = (deadline?.date_naive() - now.date_naive()).num_days();
    Some(match days {
        0 => "due today".to_string(),
        1 => "due tomorrow".to_string(),
        d if d > 1 => format!("due in {d} days"),
        -1 => "1 day overdue".to_string(),
        d => format!("{} days overdue", -d),
    })
}

fn view(goal: &Goal, now: DateTime<Utc>) -> GoalView {
    GoalView {
        id: goal.id,
        title: goal.title.clone(),
        status: goal.status.into(),
        progress_percent: (goal.progress.clamp(0.0, 1.0) * 100.0).round() as u8,
        deadline_label: deadline_label(goal.deadline, now),
        quiet: goal.is_stale(QUIET_FLOOR),
        last_nudged: goal.last_nudged,
    }
}

/// Active goals first (soonest deadline, then oldest), then the most
/// recently created closed ones, capped at [`CLOSED_SHOWN`].
fn sorted_views(mut goals: Vec<Goal>, now: DateTime<Utc>) -> Vec<GoalView> {
    goals.retain(|g| g.subject == GOAL_SUBJECT);
    let (mut active, mut closed): (Vec<Goal>, Vec<Goal>) = goals.into_iter().partition(|g| g.status == GoalStatus::Active);
    active.sort_by_key(|g| (g.deadline.is_none(), g.deadline, g.created_at));
    closed.sort_by_key(|g| std::cmp::Reverse(g.created_at));
    closed.truncate(CLOSED_SHOWN);
    active.iter().chain(closed.iter()).map(|g| view(g, now)).collect()
}

impl Brain {
    /// The Goals panel's list: active goals, then recently closed ones.
    pub async fn goals(&self) -> anyhow::Result<Vec<GoalView>> {
        Ok(sorted_views(self.goal.all().await?, Utc::now()))
    }

    /// Titles of the user's active goals, for the chat system prompt.
    pub(crate) async fn active_goal_titles(&self) -> anyhow::Result<Vec<String>> {
        Ok(self.goal.active(GOAL_SUBJECT).await?.into_iter().map(|g| g.title).collect())
    }

    /// Adds a goal by hand. `deadline` is `YYYY-MM-DD` (end of that day,
    /// UTC) or `None`. A title matching an active goal (ignoring case and
    /// spacing) is rejected rather than duplicated. Returns the updated list.
    pub async fn add_goal(&self, title: &str, deadline: Option<&str>) -> anyhow::Result<Vec<GoalView>> {
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            anyhow::bail!("a goal needs a title");
        }
        if title.chars().count() > 200 {
            anyhow::bail!("keep the goal under 200 characters");
        }
        let deadline = match deadline.map(str::trim).filter(|d| !d.is_empty()) {
            Some(raw) => Some(
                chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                    .map_err(|_| anyhow::anyhow!("deadline must be a date like 2026-12-01"))?
                    .and_hms_opt(23, 59, 59)
                    .expect("valid time")
                    .and_utc(),
            ),
            None => None,
        };
        let key = title.to_lowercase();
        if self.goal.active(GOAL_SUBJECT).await?.iter().any(|g| g.title.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase() == key) {
            anyhow::bail!("you already have that goal");
        }
        // Typed in by hand: as important as a typical extracted goal.
        self.goal.insert(Goal::new(GOAL_SUBJECT, title, 0.7, deadline, None)).await?;
        self.goals().await
    }

    /// Marks a goal done, dropped, or active again (undoing a mistake).
    /// Completing sets progress to 100%; reopening warms momentum so it
    /// isn't nudged the moment it's back. Returns the updated list.
    pub async fn set_goal_status(&self, id: Uuid, status: GoalStatusView) -> anyhow::Result<Vec<GoalView>> {
        let mut goal = self.goal.get(id).await?.ok_or_else(|| anyhow::anyhow!("that goal no longer exists"))?;
        match status {
            GoalStatusView::Completed => goal.record_progress(1.0),
            GoalStatusView::Abandoned => goal.status = GoalStatus::Abandoned,
            GoalStatusView::Active => {
                goal.status = GoalStatus::Active;
                if goal.progress >= 1.0 {
                    goal.progress = 0.99;
                }
                goal.momentum = memory::Decay::new(1.0, goal.momentum.tau_hours);
            }
        }
        self.goal.save(goal).await?;
        self.goals().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use llm::FixedResponseClient;

    fn brain() -> (std::sync::Arc<Brain>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("brain-goals-test-{}", Uuid::new_v4()));
        let brain = Brain::open_with(&dir, Box::new(FixedResponseClient::new("unused")), Some("Fake")).unwrap();
        (brain, dir)
    }

    #[test]
    fn deadline_labels_are_worded() {
        let now = Utc::now();
        assert_eq!(deadline_label(Some(now), now).as_deref(), Some("due today"));
        assert_eq!(deadline_label(Some(now + Duration::days(1)), now).as_deref(), Some("due tomorrow"));
        assert_eq!(deadline_label(Some(now + Duration::days(4)), now).as_deref(), Some("due in 4 days"));
        assert_eq!(deadline_label(Some(now - Duration::days(1)), now).as_deref(), Some("1 day overdue"));
        assert_eq!(deadline_label(Some(now - Duration::days(3)), now).as_deref(), Some("3 days overdue"));
        assert_eq!(deadline_label(None, now), None);
    }

    #[test]
    fn active_goals_come_first_soonest_deadline_first() {
        let now = Utc::now();
        let later = Goal::new("user", "Later", 0.5, Some(now + Duration::days(9)), None);
        let sooner = Goal::new("user", "Sooner", 0.5, Some(now + Duration::days(2)), None);
        let open_ended = Goal::new("user", "Open ended", 0.5, None, None);
        let mut done = Goal::new("user", "Done", 0.5, None, None);
        done.record_progress(1.0);
        let other = Goal::new("person:x", "Not the user's", 0.5, None, None);
        let titles: Vec<_> = sorted_views(vec![done, open_ended, later, sooner, other], now).into_iter().map(|v| v.title).collect();
        assert_eq!(titles, ["Sooner", "Later", "Open ended", "Done"]);
    }

    #[test]
    fn a_long_quiet_goal_reads_quiet() {
        let mut goal = Goal::new("user", "Practice", 0.5, None, None);
        assert!(!view(&goal, Utc::now()).quiet);
        goal.momentum.last_touched = Utc::now() - Duration::days(14);
        assert!(view(&goal, Utc::now()).quiet);
    }

    #[tokio::test]
    async fn add_complete_and_reopen_a_goal() {
        let (brain, dir) = brain();
        let goals = brain.add_goal("  Ship   the beta ", Some("2026-12-01")).await.unwrap();
        assert_eq!(goals.len(), 1);
        assert_eq!(goals[0].title, "Ship the beta");
        assert!(brain.add_goal("ship the BETA", None).await.is_err(), "duplicates are rejected");
        assert!(brain.add_goal("x", Some("soon")).await.is_err());
        assert!(brain.add_goal("   ", None).await.is_err());

        let id = goals[0].id;
        let goals = brain.set_goal_status(id, GoalStatusView::Completed).await.unwrap();
        assert_eq!((goals[0].status, goals[0].progress_percent), (GoalStatusView::Completed, 100));
        assert!(brain.active_goal_titles().await.unwrap().is_empty());

        let goals = brain.set_goal_status(id, GoalStatusView::Active).await.unwrap();
        assert_eq!(goals[0].status, GoalStatusView::Active);
        assert!(goals[0].progress_percent < 100);
        assert_eq!(brain.active_goal_titles().await.unwrap(), ["Ship the beta"]);
        std::fs::remove_dir_all(dir).ok();
    }
}
