//! Pausing and resuming a task tree (`task-coordination/tree-control`,
//! `issue-tree-control.ts`: `issueSkipReason`, `canWakeOnResume`,
//! `buildWarnings`). A pause puts a **hold** on a task: it and every task
//! below it (including ones created later) stop being picked up, and runs in
//! flight are stopped. Statuses never change — a hold is a gate, not a
//! status. Resume lifts the holds inside the subtree; tasks that can't run
//! anyway (blocked, backlog, unassigned) stay idle, and the preview says so.
//!
//! **Cancel** cancels every unfinished task in the subtree and keeps a
//! snapshot of each status; **Restore** puts the snapshot back (in progress
//! returns as todo, since its run is gone), skipping tasks that changed after
//! the cancel. Ported from `issueSkipReason` / `restoreStatusFromCancelSnapshot`.

use serde::{Deserialize, Serialize};

use crate::model::TaskStatus;

str_enum!(
    /// What the Board is about to do to a tree.
    TreeMode {
        Pause => "pause",
        Resume => "resume",
        /// Cancel the subtree's unfinished tasks, keeping a snapshot.
        Cancel => "cancel",
        /// Put back what the latest tree cancel changed.
        Restore => "restore",
    }
);

/// One task of the tree, as the rules need it.
#[derive(Debug, Clone)]
pub struct TreeTaskInput {
    pub identifier: String,
    pub title: String,
    pub status: TaskStatus,
    /// 0 for the root.
    pub depth: usize,
    pub has_agent: bool,
    pub running: bool,
    /// Held now (by its own hold or an ancestor's).
    pub held: bool,
    /// Its status before the latest tree cancel of this root, when it was part of it.
    pub cancel_snapshot: Option<TaskStatus>,
    /// Changed after that cancel (no longer the cancelled version), so restore leaves it.
    pub changed_after_cancel: bool,
}

/// One task in the preview, ready to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeTaskRow {
    pub identifier: String,
    pub title: String,
    pub status: TaskStatus,
    pub depth: usize,
    pub running: bool,
    /// Why it isn't affected ("Already finished", "Already paused", "Not paused"); `None` = affected.
    pub skip: Option<String>,
}

/// What a pause or resume would do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreePreview {
    pub mode: TreeMode,
    pub tasks: Vec<TreeTaskRow>,
    /// Tasks the action changes.
    pub affected: usize,
    /// Runs a pause will stop.
    pub stops_runs: usize,
    /// Plain-language warnings, in the order they matter.
    pub warnings: Vec<String>,
}

fn terminal(s: TaskStatus) -> bool {
    matches!(s, TaskStatus::Done | TaskStatus::Cancelled)
}

/// Why `t` is left alone by `mode`, or `None` when it's affected.
pub fn skip_reason(mode: TreeMode, t: &TreeTaskInput) -> Option<&'static str> {
    if terminal(t.status) {
        return Some("Already finished");
    }
    match mode {
        TreeMode::Pause if t.held => Some("Already paused"),
        TreeMode::Resume if !t.held => Some("Not paused"),
        _ => None,
    }
}

/// [`skip_reason`] for restore, which looks at the snapshot, not the current status.
fn restore_skip(t: &TreeTaskInput) -> Option<&'static str> {
    match t.cancel_snapshot {
        None => Some("Not cancelled with this tree"),
        Some(_) if t.changed_after_cancel => Some("Changed after the cancel"),
        Some(s) if terminal(s) => Some("Was already finished"),
        Some(_) => None,
    }
}

/// The status a restored task gets back: in progress returns as todo
/// (its run was stopped); a finished snapshot isn't restored.
pub fn restored_status(snapshot: TaskStatus) -> Option<TaskStatus> {
    match snapshot {
        TaskStatus::InProgress => Some(TaskStatus::Todo),
        s if terminal(s) => None,
        s => Some(s),
    }
}

fn skip_for(mode: TreeMode, t: &TreeTaskInput) -> Option<&'static str> {
    if mode == TreeMode::Restore {
        restore_skip(t)
    } else {
        skip_reason(mode, t)
    }
}

/// Would this task start on its own once resumed?
pub fn starts_on_resume(t: &TreeTaskInput) -> bool {
    t.has_agent
        && matches!(
            t.status,
            TaskStatus::Todo | TaskStatus::InProgress | TaskStatus::InReview
        )
}

/// The preview for `mode` over `tasks` (root first, as listed).
pub fn preview(mode: TreeMode, tasks: &[TreeTaskInput]) -> TreePreview {
    let rows: Vec<TreeTaskRow> = tasks
        .iter()
        .map(|t| TreeTaskRow {
            identifier: t.identifier.clone(),
            title: t.title.clone(),
            status: t.status,
            depth: t.depth,
            running: t.running,
            skip: skip_for(mode, t).map(str::to_string),
        })
        .collect();
    let affected: Vec<&TreeTaskInput> = tasks
        .iter()
        .filter(|t| skip_for(mode, t).is_none())
        .collect();
    let stops_runs = if matches!(mode, TreeMode::Pause | TreeMode::Cancel) {
        affected.iter().filter(|t| t.running).count()
    } else {
        0
    };
    let mut warnings = Vec::new();
    if affected.is_empty() {
        warnings.push(match mode {
            TreeMode::Pause => {
                "Nothing here can be paused: everything is finished or already paused.".to_string()
            }
            TreeMode::Resume => "Nothing here is paused.".to_string(),
            TreeMode::Cancel => {
                "Nothing here can be cancelled: everything is finished.".to_string()
            }
            TreeMode::Restore => "Nothing here can be restored.".to_string(),
        });
    }
    if stops_runs > 0 {
        warnings.push(format!("{stops_runs} run{} in progress will be stopped; the work so far stays in the task's worktree.", if stops_runs == 1 { "" } else { "s" }));
    }
    if mode == TreeMode::Resume {
        let idle = affected.iter().filter(|t| !starts_on_resume(t)).count();
        if idle > 0 {
            warnings.push(format!(
                "{idle} task{} will be unpaused but won't start (blocked, backlog or unassigned).",
                if idle == 1 { "" } else { "s" }
            ));
        }
    }
    if mode == TreeMode::Cancel && !affected.is_empty() {
        warnings.push(format!(
            "{} task{} will be cancelled. You can restore them from this task afterwards.",
            affected.len(),
            if affected.len() == 1 { "" } else { "s" }
        ));
    }
    if mode == TreeMode::Restore {
        let changed = tasks
            .iter()
            .filter(|t| t.cancel_snapshot.is_some() && t.changed_after_cancel)
            .count();
        if changed > 0 {
            warnings.push(format!(
                "{changed} task{} changed after the cancel and will be left as {}.",
                if changed == 1 { "" } else { "s" },
                if changed == 1 { "it is" } else { "they are" }
            ));
        }
    }
    TreePreview {
        mode,
        tasks: rows,
        affected: affected.len(),
        stops_runs,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, status: TaskStatus, depth: usize) -> TreeTaskInput {
        TreeTaskInput {
            identifier: id.into(),
            title: id.into(),
            status,
            depth,
            has_agent: true,
            running: false,
            held: false,
            cancel_snapshot: None,
            changed_after_cancel: false,
        }
    }

    #[test]
    fn pause_skips_finished_and_already_paused_and_counts_runs() {
        let mut running = t("K-2", TaskStatus::InProgress, 1);
        running.running = true;
        let mut held = t("K-3", TaskStatus::Todo, 1);
        held.held = true;
        let p = preview(
            TreeMode::Pause,
            &[
                t("K-1", TaskStatus::Todo, 0),
                running,
                held,
                t("K-4", TaskStatus::Done, 2),
            ],
        );
        assert_eq!(p.affected, 2);
        assert_eq!(p.stops_runs, 1);
        assert_eq!(p.tasks[2].skip.as_deref(), Some("Already paused"));
        assert_eq!(p.tasks[3].skip.as_deref(), Some("Already finished"));
        assert!(p.warnings[0].contains("1 run in progress will be stopped"));
    }

    #[test]
    fn resume_only_touches_held_tasks_and_warns_about_idle_ones() {
        let mut a = t("K-1", TaskStatus::Todo, 0);
        a.held = true;
        let mut b = t("K-2", TaskStatus::Blocked, 1);
        b.held = true;
        let mut c = t("K-3", TaskStatus::Todo, 1);
        c.held = true;
        c.has_agent = false;
        let p = preview(TreeMode::Resume, &[a, b, c, t("K-4", TaskStatus::Todo, 1)]);
        assert_eq!(p.affected, 3);
        assert_eq!(p.tasks[3].skip.as_deref(), Some("Not paused"));
        assert_eq!(p.stops_runs, 0);
        assert!(
            p.warnings
                .iter()
                .any(|w| w.starts_with("2 tasks will be unpaused but won't start")),
            "{:?}",
            p.warnings
        );
    }

    #[test]
    fn nothing_to_do_says_so() {
        assert_eq!(
            preview(TreeMode::Resume, &[t("K-1", TaskStatus::Todo, 0)]).warnings,
            ["Nothing here is paused."]
        );
        assert!(
            preview(TreeMode::Pause, &[t("K-1", TaskStatus::Done, 0)]).warnings[0]
                .starts_with("Nothing here can be paused")
        );
    }

    #[test]
    fn cancel_and_restore_follow_the_snapshot() {
        let p = preview(
            TreeMode::Cancel,
            &[
                t("K-1", TaskStatus::InProgress, 0),
                t("K-2", TaskStatus::Done, 1),
            ],
        );
        assert_eq!(p.affected, 1);
        assert!(p.warnings.iter().any(|w| w.contains("restore")));
        let snap = |s: TaskStatus, changed: bool| TreeTaskInput {
            cancel_snapshot: Some(s),
            changed_after_cancel: changed,
            ..t("K", TaskStatus::Cancelled, 1)
        };
        let p = preview(
            TreeMode::Restore,
            &[
                snap(TaskStatus::InProgress, false),
                snap(TaskStatus::Todo, true),
                snap(TaskStatus::Done, false),
                t("K-9", TaskStatus::Cancelled, 1),
            ],
        );
        assert_eq!(p.affected, 1);
        let skips: Vec<Option<&str>> = p.tasks.iter().map(|r| r.skip.as_deref()).collect();
        assert_eq!(
            skips,
            [
                None,
                Some("Changed after the cancel"),
                Some("Was already finished"),
                Some("Not cancelled with this tree")
            ]
        );
        assert!(p.warnings[0].starts_with("1 task changed after the cancel"));
        assert_eq!(
            restored_status(TaskStatus::InProgress),
            Some(TaskStatus::Todo)
        );
        assert_eq!(
            restored_status(TaskStatus::Blocked),
            Some(TaskStatus::Blocked)
        );
        assert_eq!(restored_status(TaskStatus::Done), None);
    }
}
