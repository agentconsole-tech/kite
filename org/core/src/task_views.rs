//! Arranging tasks for Work → Tasks (`ui/src/components/IssuesList.tsx`,
//! `ui/src/components/timeline/WorkTimelineChart.tsx`; feature `tasks/organize`):
//! sort, group and lay out on a timeline. Pure, so screens render what Rust sends.
//!
//! Kite's timeline is one bar per task, from when work started to when it
//! finished, not a chart that counts work per day. A founder reading it
//! asks "what ran when, and what is still open", and bars answer that directly.

use std::cmp::Ordering;

use chrono::Duration;
use serde::Serialize;

use crate::model::{Task, TaskPriority, TaskStatus, Timestamp};
use crate::preferences::{TaskGrouping, TaskLayout, TaskSort};

/// A bar is never drawn narrower than this share of the window, so short tasks stay visible.
const MIN_BAR_PERCENT: f64 = 0.8;
/// Vertical guides on the timeline.
const TICKS: i32 = 5;

/// A task with the names a row shows, resolved by the store.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRow {
    #[serde(flatten)]
    pub task: Task,
    /// Agent name, `Board`, or `Unassigned`.
    pub assignee_name: String,
    pub project_name: Option<String>,
    /// The sprint this task is committed to, when it has one.
    pub sprint_name: Option<String>,
    pub parent_identifier: Option<String>,
    /// Agent name, `Board` or `Kite`.
    pub created_by_name: String,
}

/// A task's place on the timeline, as percentages of the window.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineBar {
    pub left: f64,
    pub width: f64,
    /// Work hasn't started: the bar marks when the task was created.
    pub not_started: bool,
    /// Still open: the bar runs to now.
    pub open: bool,
}

/// A row in a group.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskViewRow {
    #[serde(flatten)]
    pub row: TaskRow,
    /// Present in the timeline layout.
    pub bar: Option<TimelineBar>,
}

/// One titled group of tasks.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskGroup {
    /// Status or priority text, or the assignee/project name. Empty when ungrouped.
    pub key: String,
    pub label: String,
    pub rows: Vec<TaskViewRow>,
}

/// The timeline's time axis.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineAxis {
    pub start: Timestamp,
    pub end: Timestamp,
    /// Evenly spaced guides, oldest first, each `left` percent across.
    pub ticks: Vec<TimelineTick>,
}

/// One vertical guide on the timeline.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineTick {
    pub at: Timestamp,
    pub left: f64,
}

fn priority_rank(p: TaskPriority) -> usize {
    TaskPriority::ALL
        .iter()
        .position(|x| *x == p)
        .unwrap_or(usize::MAX)
}

fn status_rank(s: TaskStatus) -> usize {
    TaskStatus::ALL
        .iter()
        .position(|x| *x == s)
        .unwrap_or(usize::MAX)
}

fn compare(a: &TaskRow, b: &TaskRow, sort: TaskSort) -> Ordering {
    let (x, y) = (&a.task, &b.task);
    let first = match sort {
        TaskSort::Updated => y.updated_at.cmp(&x.updated_at),
        TaskSort::Created => y.created_at.cmp(&x.created_at),
        TaskSort::Priority => priority_rank(x.priority).cmp(&priority_rank(y.priority)),
        TaskSort::Status => status_rank(x.status).cmp(&status_rank(y.status)),
        TaskSort::Title => x.title.to_lowercase().cmp(&y.title.to_lowercase()),
        TaskSort::Identifier => y.number.cmp(&x.number),
    };
    // Newest change breaks ties, so equal rows don't shuffle between reads.
    first
        .then_with(|| y.updated_at.cmp(&x.updated_at))
        .then_with(|| y.id.cmp(&x.id))
}

fn title_case(s: &str) -> String {
    let text = s.replace('_', " ");
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Sort `rows` and split them into groups.
///
/// The board always groups by status and keeps empty columns for the statuses
/// in `statuses`, so a card always has a column to appear in. Status and
/// priority groups follow their workflow order. Named groups are alphabetical
/// with the "nobody" group (`Unassigned`, `No project`) last.
pub fn arrange(
    mut rows: Vec<TaskRow>,
    layout: TaskLayout,
    group: TaskGrouping,
    sort: TaskSort,
    statuses: &[TaskStatus],
) -> Vec<TaskGroup> {
    rows.sort_by(|a, b| compare(a, b, sort));
    let view = |row: TaskRow| TaskViewRow { row, bar: None };
    let group = if layout == TaskLayout::Board {
        TaskGrouping::Status
    } else {
        group
    };
    match group {
        TaskGrouping::None => vec![TaskGroup {
            key: String::new(),
            label: String::new(),
            rows: rows.into_iter().map(view).collect(),
        }],
        TaskGrouping::Status => {
            let keep_empty = layout == TaskLayout::Board;
            TaskStatus::ALL
                .iter()
                .filter(|s| statuses.contains(s))
                .filter_map(|s| {
                    let matching: Vec<TaskViewRow> = rows
                        .iter()
                        .filter(|r| r.task.status == *s)
                        .cloned()
                        .map(view)
                        .collect();
                    (keep_empty || !matching.is_empty()).then(|| TaskGroup {
                        key: s.as_str().into(),
                        label: title_case(s.as_str()),
                        rows: matching,
                    })
                })
                .collect()
        }
        TaskGrouping::Priority => TaskPriority::ALL
            .iter()
            .filter_map(|p| {
                let matching: Vec<TaskViewRow> = rows
                    .iter()
                    .filter(|r| r.task.priority == *p)
                    .cloned()
                    .map(view)
                    .collect();
                (!matching.is_empty()).then(|| TaskGroup {
                    key: p.as_str().into(),
                    label: title_case(p.as_str()),
                    rows: matching,
                })
            })
            .collect(),
        TaskGrouping::Assignee => named_groups(
            rows,
            |r| {
                (r.task.assignee_agent_id.is_some() || r.task.assignee_user_id.is_some())
                    .then(|| r.assignee_name.clone())
            },
            "Unassigned",
        ),
        TaskGrouping::Project => named_groups(rows, |r| r.project_name.clone(), "No project"),
        TaskGrouping::Sprint => named_groups(rows, |r| r.sprint_name.clone(), "No sprint"),
    }
}

fn named_groups(
    rows: Vec<TaskRow>,
    name: impl Fn(&TaskRow) -> Option<String>,
    nobody: &str,
) -> Vec<TaskGroup> {
    let mut named: Vec<TaskGroup> = Vec::new();
    let mut none: Vec<TaskViewRow> = Vec::new();
    for row in rows {
        match name(&row) {
            Some(n) => match named.iter_mut().find(|g| g.label == n) {
                Some(g) => g.rows.push(TaskViewRow { row, bar: None }),
                None => named.push(TaskGroup {
                    key: n.clone(),
                    label: n,
                    rows: vec![TaskViewRow { row, bar: None }],
                }),
            },
            None => none.push(TaskViewRow { row, bar: None }),
        }
    }
    named.sort_by_key(|g| g.label.to_lowercase());
    if !none.is_empty() {
        named.push(TaskGroup {
            key: String::new(),
            label: nobody.into(),
            rows: none,
        });
    }
    named
}

fn span(t: &Task, now: Timestamp) -> (Timestamp, Timestamp, bool, bool) {
    let closed = t.completed_at.or(t.cancelled_at);
    match t.started_at {
        Some(s) => (s, closed.unwrap_or(now).max(s), false, closed.is_none()),
        // Closed without ever starting: a mark at the close. Otherwise when it was created.
        None => {
            let at = closed.unwrap_or(t.created_at);
            (at, at, closed.is_none(), false)
        }
    }
}

/// Set each row's bar and return the shared axis: oldest start to now, at least
/// one hour wide. Rows run oldest first within each group, the way a timeline
/// reads, regardless of the sort. `None` when there are no tasks.
pub fn lay_out_timeline(groups: &mut [TaskGroup], now: Timestamp) -> Option<TimelineAxis> {
    let start = groups
        .iter()
        .flat_map(|g| &g.rows)
        .map(|r| span(&r.row.task, now).0)
        .min()?;
    let end = now.max(start + Duration::hours(1));
    let total = (end - start).num_seconds().max(1) as f64;
    let percent =
        |t: Timestamp| ((t - start).num_seconds() as f64 / total * 100.0).clamp(0.0, 100.0);
    for g in groups.iter_mut() {
        for r in g.rows.iter_mut() {
            let (from, to, not_started, open) = span(&r.row.task, now);
            let left = percent(from).min(100.0 - MIN_BAR_PERCENT);
            r.bar = Some(TimelineBar {
                left,
                width: (percent(to) - left).max(MIN_BAR_PERCENT),
                not_started,
                open,
            });
        }
        g.rows.sort_by_key(|r| span(&r.row.task, now).0);
    }
    let step = (end - start) / (TICKS - 1);
    let ticks = (0..TICKS)
        .map(|i| TimelineTick {
            at: start + step * i,
            left: f64::from(i) * 100.0 / f64::from(TICKS - 1),
        })
        .collect();
    Some(TimelineAxis { start, end, ticks })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Actor, TaskOrigin};
    use chrono::{TimeZone, Utc};

    fn at(hour: u32) -> Timestamp {
        Utc.with_ymd_and_hms(2026, 10, 31, hour, 0, 0).unwrap()
    }

    fn row(
        n: i64,
        status: TaskStatus,
        priority: TaskPriority,
        assignee: Option<&str>,
        project: Option<&str>,
    ) -> TaskRow {
        TaskRow {
            task: Task {
                id: format!("t{n}"),
                org_id: "o".into(),
                identifier: format!("KIT-{n}"),
                number: n,
                project_id: None,
                goal_id: None,
                sprint_id: None,
                parent_id: None,
                title: format!("Task {n}"),
                description: None,
                status,
                status_version: 1,
                priority,
                review_policy: None,
                assignee_agent_id: assignee.map(Into::into),
                assignee_user_id: None,
                created_by: Actor::Board("board".into()),
                origin: TaskOrigin::Manual,
                request_depth: 0,
                billing_code: None,
                checkout_run_id: None,
                execution_run_id: None,
                execution_locked_at: None,
                worktree_path: None,
                started_at: None,
                completed_at: None,
                cancelled_at: None,
                conversation_agent_id: None,
                handoff_from_id: None,
                created_at: at(1),
                updated_at: at(1) + Duration::minutes(n),
            },
            assignee_name: assignee.unwrap_or("Unassigned").into(),
            project_name: project.map(Into::into),
            sprint_name: None,
            parent_identifier: None,
            created_by_name: "Board".into(),
        }
    }

    fn ids(g: &TaskGroup) -> Vec<&str> {
        g.rows
            .iter()
            .map(|r| r.row.task.identifier.as_str())
            .collect()
    }

    #[test]
    fn every_sort_is_stable_and_correct() {
        use TaskPriority::*;
        use TaskStatus::*;
        let rows = vec![
            row(1, Blocked, Low, None, None),
            row(2, Todo, Critical, None, None),
            row(3, Backlog, Medium, None, None),
        ];
        let by = |s| {
            let g = arrange(
                rows.clone(),
                TaskLayout::List,
                TaskGrouping::None,
                s,
                TaskStatus::ALL,
            );
            ids(&g[0]).join(" ")
        };
        assert_eq!(by(TaskSort::Updated), "KIT-3 KIT-2 KIT-1");
        assert_eq!(by(TaskSort::Priority), "KIT-2 KIT-3 KIT-1");
        assert_eq!(by(TaskSort::Status), "KIT-3 KIT-2 KIT-1");
        assert_eq!(by(TaskSort::Identifier), "KIT-3 KIT-2 KIT-1");
        assert_eq!(by(TaskSort::Title), "KIT-1 KIT-2 KIT-3");
        assert_eq!(
            by(TaskSort::Created),
            "KIT-3 KIT-2 KIT-1",
            "tie breaks on the newest change"
        );
    }

    #[test]
    fn groups_follow_workflow_order_and_nobody_goes_last() {
        use TaskPriority::*;
        use TaskStatus::*;
        let rows = vec![
            row(1, Blocked, Low, Some("Zed"), None),
            row(2, Todo, Critical, None, Some("Site")),
            row(3, Todo, Low, Some("amy"), Some("App")),
        ];
        let labels = |g: Vec<TaskGroup>| g.into_iter().map(|g| g.label).collect::<Vec<_>>();
        let go = |grouping| {
            arrange(
                rows.clone(),
                TaskLayout::List,
                grouping,
                TaskSort::Updated,
                TaskStatus::ALL,
            )
        };
        assert_eq!(labels(go(TaskGrouping::Status)), ["Todo", "Blocked"]);
        assert_eq!(labels(go(TaskGrouping::Priority)), ["Critical", "Low"]);
        assert_eq!(
            labels(go(TaskGrouping::Assignee)),
            ["amy", "Zed", "Unassigned"]
        );
        assert_eq!(
            labels(go(TaskGrouping::Project)),
            ["App", "Site", "No project"]
        );
        assert_eq!(labels(go(TaskGrouping::Sprint)), ["No sprint"]);
    }

    #[test]
    fn the_board_always_has_a_column_per_status_shown() {
        let rows = vec![row(1, TaskStatus::Todo, TaskPriority::Low, None, None)];
        let shown = [TaskStatus::Backlog, TaskStatus::Todo];
        let g = arrange(
            rows,
            TaskLayout::Board,
            TaskGrouping::Assignee,
            TaskSort::Updated,
            &shown,
        );
        assert_eq!(
            g.iter()
                .map(|g| (g.key.as_str(), g.rows.len()))
                .collect::<Vec<_>>(),
            [("backlog", 0), ("todo", 1)]
        );
    }

    #[test]
    fn timeline_bars_show_spans_and_open_work() {
        let mut finished = row(1, TaskStatus::Done, TaskPriority::Low, None, None);
        finished.task.started_at = Some(at(2));
        finished.task.completed_at = Some(at(4));
        let mut running = row(2, TaskStatus::InProgress, TaskPriority::Low, None, None);
        running.task.started_at = Some(at(4));
        let mut waiting = row(3, TaskStatus::Todo, TaskPriority::Low, None, None);
        waiting.task.created_at = at(5);
        let mut g = vec![TaskGroup {
            key: String::new(),
            label: String::new(),
            rows: vec![waiting, running, finished]
                .into_iter()
                .map(|row| TaskViewRow { row, bar: None })
                .collect(),
        }];
        let axis = lay_out_timeline(&mut g, at(6)).unwrap();
        assert_eq!((axis.start, axis.end), (at(2), at(6)));
        assert_eq!(axis.ticks.len(), 5);
        assert_eq!(axis.ticks[4].left, 100.0);
        assert_eq!(ids(&g[0]), ["KIT-1", "KIT-2", "KIT-3"], "oldest first");
        let bar = |i: usize| g[0].rows[i].bar.clone().unwrap();
        assert_eq!((bar(0).left, bar(0).width, bar(0).open), (0.0, 50.0, false));
        assert_eq!((bar(1).left, bar(1).width, bar(1).open), (50.0, 50.0, true));
        assert_eq!(
            (bar(2).left, bar(2).width, bar(2).not_started),
            (75.0, MIN_BAR_PERCENT, true)
        );
    }

    #[test]
    fn timeline_handles_nothing_and_a_single_instant() {
        assert_eq!(lay_out_timeline(&mut [], at(6)), None);
        let mut g = vec![TaskGroup {
            key: String::new(),
            label: String::new(),
            rows: vec![TaskViewRow {
                row: row(1, TaskStatus::Todo, TaskPriority::Low, None, None),
                bar: None,
            }],
        }];
        let axis = lay_out_timeline(&mut g, at(1)).unwrap();
        assert_eq!(axis.end, at(2), "at least an hour wide");
        let bar = g[0].rows[0].bar.clone().unwrap();
        assert!(bar.left + bar.width <= 100.0);
    }
}
