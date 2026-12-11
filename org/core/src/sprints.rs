//! Sprint rules (design: `plan/v2/12-sprints.md`): the date window, the status
//! machine, what may change when, carry-over and the burndown. Pure rules over
//! values; `org-store::sprints` applies them with guarded SQL and writes the
//! Ledger in the same transaction.
//!
//! A sprint is planning only: joining one never changes a task's status,
//! assignment or lock, so the orchestrator keeps working exactly as before.

use chrono::{Duration, NaiveDate};
use serde::Serialize;

use crate::error::{OrgError, Result};
use crate::model::{Sprint, SprintStatus, TaskStatus, Timestamp};
use crate::{Id, Money};

/// Shortest sprint, in calendar days (inclusive).
pub const MIN_SPRINT_DAYS: i64 = 1;
/// Longest sprint, in calendar days (inclusive). Longer is a project or a goal.
pub const MAX_SPRINT_DAYS: i64 = 90;
/// Most characters in a sprint's name.
pub const MAX_SPRINT_NAME: usize = 80;
/// Most characters in the Board's sprint goal text.
pub const MAX_SPRINT_GOAL: usize = 2_000;
/// Most tasks one sprint may commit to.
pub const MAX_TASKS_PER_SPRINT: usize = 200;

/// Check a new or edited sprint's name, window, goal text and spend cap.
/// `Err` says what to fix, in words the Board can act on.
pub fn validate(
    name: &str,
    starts_on: NaiveDate,
    ends_on: NaiveDate,
    goal: Option<&str>,
    spend_cap: Option<Money>,
) -> Result<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err(OrgError::invalid("A sprint needs a name"));
    }
    if name.chars().count() > MAX_SPRINT_NAME {
        return Err(OrgError::invalid(format!(
            "A sprint name can be {MAX_SPRINT_NAME} characters at most"
        )));
    }
    if let Some(goal) = goal.filter(|g| !g.trim().is_empty()) {
        if goal.chars().count() > MAX_SPRINT_GOAL {
            return Err(OrgError::invalid(format!(
                "The sprint goal can be {MAX_SPRINT_GOAL} characters at most"
            )));
        }
    }
    if ends_on < starts_on {
        return Err(OrgError::invalid(
            "A sprint has to end on or after the day it starts",
        ));
    }
    if sprint_days(starts_on, ends_on) > MAX_SPRINT_DAYS {
        return Err(OrgError::invalid(format!(
            "A sprint can run for {MAX_SPRINT_DAYS} days at most. Make it shorter, or use a project."
        )));
    }
    if spend_cap.is_some_and(|m| m.micros() <= 0) {
        return Err(OrgError::invalid(
            "A spend cap has to be more than zero (leave it empty for no cap)",
        ));
    }
    Ok(())
}

/// Calendar days in a sprint, counting both ends.
pub fn sprint_days(starts_on: NaiveDate, ends_on: NaiveDate) -> i64 {
    (ends_on - starts_on).num_days() + 1
}

/// The only moves a sprint may make: planned → active, active → completed,
/// and planned or active → cancelled. Everything else is history.
pub fn check_transition(from: SprintStatus, to: SprintStatus) -> Result<()> {
    let ok = matches!(
        (from, to),
        (SprintStatus::Planned, SprintStatus::Active)
            | (SprintStatus::Active, SprintStatus::Completed)
            | (SprintStatus::Planned, SprintStatus::Cancelled)
            | (SprintStatus::Active, SprintStatus::Cancelled)
    );
    if ok {
        return Ok(());
    }
    Err(OrgError::invalid(format!(
        "A sprint that is {} can't become {}",
        from.as_str().replace('_', " "),
        to.as_str()
    )))
}

/// Starting needs the planned status, a window that has not already ended, and
/// at least one committed task.
pub fn check_start(
    status: SprintStatus,
    today: NaiveDate,
    ends_on: NaiveDate,
    tasks: usize,
) -> Result<()> {
    check_transition(status, SprintStatus::Active)?;
    if ends_on < today {
        return Err(OrgError::invalid(
            "This sprint's dates have already ended. Edit the dates before starting it.",
        ));
    }
    if tasks == 0 {
        return Err(OrgError::invalid(
            "Add at least one task before starting the sprint",
        ));
    }
    if tasks > MAX_TASKS_PER_SPRINT {
        return Err(OrgError::invalid(format!(
            "A sprint can hold {MAX_TASKS_PER_SPRINT} tasks at most"
        )));
    }
    Ok(())
}

/// A carry-over target must be a different sprint that has not started yet.
pub fn check_carryover(from: &Id, to: &Id, to_status: SprintStatus) -> Result<()> {
    if from == to {
        return Err(OrgError::invalid(
            "A sprint can't carry its work into itself",
        ));
    }
    if to_status != SprintStatus::Planned {
        return Err(OrgError::invalid(
            "Carry unfinished work into a sprint that hasn't started yet",
        ));
    }
    Ok(())
}

/// Work that still needs a home when a sprint closes.
pub fn is_unfinished(status: TaskStatus) -> bool {
    !status.is_terminal()
}

/// The name a sprint gets when the Board leaves it blank.
pub fn default_name(existing: usize) -> String {
    format!("Sprint {}", existing + 1)
}

/// One end-of-day point on a burndown: how much work was still open, and where
/// a straight line from the committed total to zero would be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BurndownPoint {
    pub date: NaiveDate,
    /// Committed tasks not finished and not cancelled by the end of this day.
    pub remaining: i64,
    /// The straight line from the committed total to zero.
    pub ideal: i64,
}

/// Build the burndown for a sprint from each committed task's status and close
/// time. Days run from the first to the last day inclusive; days still in the
/// future repeat today's remaining count, so the real line never predicts work.
///
/// A task completed by the end of day `D` is off the line on `D`; a cancelled
/// task leaves the committed scope on the day it was cancelled. A terminal task
/// with no close time is treated as closed on the first day (defensive: the
/// store always stamps one).
pub fn burndown(
    starts_on: NaiveDate,
    ends_on: NaiveDate,
    tasks: &[(TaskStatus, Option<Timestamp>, Option<Timestamp>)],
) -> Vec<BurndownPoint> {
    if ends_on < starts_on {
        return Vec::new();
    }
    let total = tasks.len() as i64;
    let days = sprint_days(starts_on, ends_on).max(1);
    let mut out = Vec::with_capacity(days as usize);
    for offset in 0..days {
        let date = starts_on + Duration::days(offset);
        let remaining = tasks
            .iter()
            .filter(|(status, completed, cancelled)| {
                let done = match (status, completed) {
                    (TaskStatus::Done, Some(at)) => at.date_naive() <= date,
                    (TaskStatus::Done, None) => date >= starts_on,
                    _ => false,
                };
                let cancelled = match (status, cancelled) {
                    (TaskStatus::Cancelled, Some(at)) => at.date_naive() <= date,
                    (TaskStatus::Cancelled, None) => date >= starts_on,
                    _ => false,
                };
                !done && !cancelled
            })
            .count() as i64;
        // At the end of the last day the ideal line reaches zero.
        let elapsed = offset + 1;
        let ideal = total.saturating_mul(days - elapsed) / days;
        out.push(BurndownPoint {
            date,
            remaining: remaining.clamp(0, total),
            ideal: ideal.clamp(0, total),
        });
    }
    out
}

/// The planning task's request for "Plan this sprint": the window, the goal,
/// and the open work the Board could commit. Approving the plan creates its
/// tasks in this sprint.
pub fn planner_request(sprint: &Sprint, goal_title: &str, backlog: &[(String, String)]) -> String {
    let mut out = format!(
        "Plan {} for the Board to approve.\n\nSprint: {}\nWindow: {} to {} ({} days)",
        sprint.name,
        sprint.name,
        sprint.starts_on.format("%Y-%m-%d"),
        sprint.ends_on.format("%Y-%m-%d"),
        sprint_days(sprint.starts_on, sprint.ends_on)
    );
    if let Some(goal) = sprint.goal.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
        out.push_str(&format!("\nSprint goal: {goal}"));
    }
    out.push_str(&format!("\nIt serves the goal: {goal_title}"));
    if let Some(cap) = sprint.spend_cap {
        out.push_str(&format!("\nSpend cap: {}", cap));
    }
    if !backlog.is_empty() {
        out.push_str("\n\nOpen work not in a sprint yet:");
        for (identifier, title) in backlog.iter().take(60) {
            out.push_str(&format!("\n- {identifier}: {title}"));
        }
    }
    out.push_str(
        "\n\nRead what you need, and use team_list to see who can do what. Don't change anything and don't start the work. \
Then call plan_submit once with a short summary and the tasks in order: a clear title, what done looks like, who does it, a cost estimate in USD, and which earlier tasks it waits for. \
Choose a set that fits the window and the cap, and prefer the listed open work where it fits; you may add tasks that aren't listed. \
Nothing starts until the Board approves, and every approved task lands in this sprint. If the Board asks for changes, call plan_submit again.",
    );
    out
}

/// The sprint's line in a task prompt, e.g.:
/// `Sprint 4 — Ship the paid plan (ends Fri 5 Dec; 7 of 12 done). This task is committed to it.`
pub fn prompt_line(sprint: &Sprint, today: NaiveDate, done: i64, total: i64) -> String {
    let goal = sprint
        .goal
        .as_deref()
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(|g| format!(" — {g}"))
        .unwrap_or_default();
    let days_left = (sprint.ends_on - today).num_days();
    let when = if days_left < 0 {
        "ended".to_string()
    } else if days_left == 0 {
        "ends today".to_string()
    } else {
        format!("{} day{} left", days_left, if days_left == 1 { "" } else { "s" })
    };
    format!(
        "## Sprint: {}{goal}\n{when} (ends {}). {done} of {total} committed tasks are done. This task is committed to it.",
        sprint.name,
        sprint.ends_on.format("%a %-d %b")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn date(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
    }

    fn at(day: u32) -> Timestamp {
        Utc.with_ymd_and_hms(2026, 12, day, 12, 0, 0).unwrap()
    }

    fn sprint(name: &str, status: SprintStatus, ends: NaiveDate) -> Sprint {
        Sprint {
            id: "s1".into(),
            org_id: "o".into(),
            name: name.into(),
            goal: Some("Ship the paid plan".into()),
            goal_id: None,
            status,
            starts_on: date(1),
            ends_on: ends,
            spend_cap: Some(Money::from_dollars(40)),
            started_at: None,
            completed_at: None,
            cancelled_at: None,
            result_total: None,
            result_done: None,
            result_cancelled: None,
            result_carried: None,
            result_spend: None,
            created_by: crate::Actor::Board("board".into()),
            created_at: at(1),
            updated_at: at(1),
        }
    }

    #[test]
    fn a_sprint_is_a_bounded_calendar_window() {
        assert!(validate("Sprint 4", date(1), date(14), None, None).is_ok());
        assert!(validate("  ", date(1), date(14), None, None).is_err());
        assert!(validate(
            &"x".repeat(MAX_SPRINT_NAME + 1),
            date(1),
            date(14),
            None,
            None
        )
        .is_err());
        assert!(validate("S", date(14), date(1), None, None).is_err());
        assert!(
            validate("S", date(1), date(1) + Duration::days(MAX_SPRINT_DAYS), None, None).is_err(),
            "one day past the cap"
        );
        assert!(validate(
            "S",
            date(1),
            date(1) + Duration::days(MAX_SPRINT_DAYS - 1),
            None,
            None
        )
        .is_ok());
        assert!(validate("S", date(1), date(2), Some(" "), Some(Money::from_dollars(1))).is_ok());
        assert!(validate("S", date(1), date(2), None, Some(Money(0))).is_err());
        assert!(validate("S", date(1), date(2), None, Some(Money(-1))).is_err());
        assert!(validate(
            "S",
            date(1),
            date(2),
            Some(&"g".repeat(MAX_SPRINT_GOAL + 1)),
            None
        )
        .is_err());
    }

    #[test]
    fn only_the_declared_moves_are_allowed() {
        use SprintStatus::*;
        for from in SprintStatus::ALL {
            for to in SprintStatus::ALL {
                let legal = matches!(
                    (*from, *to),
                    (Planned, Active)
                        | (Active, Completed)
                        | (Planned, Cancelled)
                        | (Active, Cancelled)
                );
                assert_eq!(check_transition(*from, *to).is_ok(), legal, "{from:?} → {to:?}");
            }
        }
    }

    #[test]
    fn starting_checks_the_window_and_the_commitment() {
        let today = date(5);
        assert!(check_start(SprintStatus::Planned, today, date(10), 1).is_ok());
        assert!(check_start(SprintStatus::Active, today, date(10), 1).is_err());
        assert!(check_start(SprintStatus::Planned, today, date(4), 1).is_err());
        assert!(check_start(SprintStatus::Planned, today, date(10), 0).is_err());
        assert!(check_start(
            SprintStatus::Planned,
            today,
            date(10),
            MAX_TASKS_PER_SPRINT + 1
        )
        .is_err());
    }

    #[test]
    fn carryover_needs_a_different_unstarted_sprint() {
        assert!(check_carryover(&"a".into(), &"b".into(), SprintStatus::Planned).is_ok());
        assert!(check_carryover(&"a".into(), &"a".into(), SprintStatus::Planned).is_err());
        assert!(check_carryover(&"a".into(), &"b".into(), SprintStatus::Active).is_err());
        assert!(check_carryover(&"a".into(), &"b".into(), SprintStatus::Completed).is_err());
    }

    #[test]
    fn a_default_name_counts_up() {
        assert_eq!(default_name(0), "Sprint 1");
        assert_eq!(default_name(4), "Sprint 5");
    }

    #[test]
    fn a_burndown_starts_at_the_commitment_and_ends_at_zero() {
        let points = burndown(
            date(1),
            date(4),
            &[
                (TaskStatus::Done, Some(at(2)), None),
                (TaskStatus::InProgress, None, None),
                (TaskStatus::Todo, None, None),
                (TaskStatus::Done, Some(at(1)), None),
            ],
        );
        assert_eq!(points.len(), 4);
        assert_eq!(points[0].remaining, 3, "one finished on day one");
        assert_eq!(points[1].remaining, 2, "two finished by day two");
        assert_eq!(points[2].remaining, 2, "nothing finished after");
        assert_eq!(points[3].remaining, 2);
        assert_eq!(points[0].ideal, 3);
        assert_eq!(points[3].ideal, 0);
        assert_eq!(points[0].date, date(1));
        assert_eq!(points[3].date, date(4));
    }

    #[test]
    fn cancellation_leaves_the_scope_and_future_days_repeat_today() {
        let points = burndown(
            date(1),
            date(3),
            &[
                (TaskStatus::Cancelled, None, Some(at(2))),
                (TaskStatus::Todo, None, None),
            ],
        );
        assert_eq!(points[0].remaining, 2, "still counted on day one");
        assert_eq!(points[1].remaining, 1, "cancelled on day two");
        assert_eq!(points[2].remaining, 1, "future day is not predicted");
    }

    #[test]
    fn a_one_day_sprint_has_one_point_at_zero_ideal() {
        let points = burndown(date(1), date(1), &[(TaskStatus::Todo, None, None)]);
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].ideal, 0);
        assert_eq!(points[0].remaining, 1);
    }

    #[test]
    fn an_empty_sprint_has_a_flat_zero_line() {
        let points = burndown(date(1), date(2), &[]);
        assert_eq!(points.len(), 2);
        assert!(points.iter().all(|p| p.remaining == 0 && p.ideal == 0));
        assert!(burndown(date(2), date(1), &[]).is_empty());
    }

    #[test]
    fn the_sprint_planner_request_carries_the_window_the_goal_and_the_backlog() {
        let s = sprint("Sprint 4", SprintStatus::Planned, date(14));
        let request = planner_request(
            &s,
            "Launch paid plans",
            &[("KITE-1".into(), "Write the pricing page".into())],
        );
        assert!(request.contains("Plan Sprint 4 for the Board"));
        assert!(request.contains("2026-12-01 to 2026-12-14"));
        assert!(request.contains("Ship the paid plan"), "the Board's words");
        assert!(request.contains("Launch paid plans"), "the goal");
        assert!(request.contains("$40.00"));
        assert!(request.contains("KITE-1: Write the pricing page"));
        assert!(request.contains("plan_submit"));
        assert!(request.contains("lands in this sprint"));
    }

    #[test]
    fn the_prompt_line_names_the_sprint_and_the_clock() {
        let s = sprint("Sprint 4", SprintStatus::Active, date(14));
        let line = prompt_line(&s, date(5), 7, 12);
        assert!(line.contains("Sprint 4 — Ship the paid plan"));
        assert!(line.contains("9 days left"));
        assert!(line.contains("7 of 12"));
        assert!(prompt_line(&s, date(14), 7, 12).contains("ends today"));
        assert!(prompt_line(&s, date(20), 7, 12).contains("ended"));
    }
}
