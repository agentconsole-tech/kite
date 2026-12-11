//! Work → Tasks in one call (`ui/src/components/IssuesList.tsx`;
//! feature `tasks/organize`): this person's saved arrangement applied to the
//! org's tasks, with assignee, project and parent names resolved, so the
//! screen only draws. Arranging itself is `org_core::task_views`.

use std::collections::HashMap;

use org_core::preferences::{TaskLayout, TaskViewPrefs};
use org_core::task_views::{arrange, lay_out_timeline, TaskGroup, TaskRow, TimelineAxis};
use org_core::{Actor, Id, Result, Task, TaskStatus};
use serde::{Deserialize, Serialize};

use crate::sql;
use crate::tasks::TaskQuery;
use crate::OrgStore;

/// Rows one view reads. A view past this says so (`truncated`).
const VIEW_LIMIT: u32 = 500;

/// Narrowing that isn't saved: what the person is looking for right now.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskViewFilter {
    /// Matches identifier or title.
    pub search: Option<String>,
    pub assignee_agent_id: Option<Id>,
    pub project_id: Option<Id>,
    /// `Some(None)` = only tasks not committed to a sprint; `None` = any.
    #[serde(default, deserialize_with = "org_core::serde_util::double_option")]
    pub sprint_id: Option<Option<Id>>,
    /// Force a layout for an embedded view (the sprint board) instead of the
    /// person's saved one.
    pub layout: Option<TaskLayout>,
    /// Show done and cancelled work even when the saved view hides it (the
    /// sprint review board).
    pub include_finished: bool,
}

/// Everything Work → Tasks draws.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    pub prefs: TaskViewPrefs,
    pub groups: Vec<TaskGroup>,
    /// Present in the timeline layout when there are tasks.
    pub axis: Option<TimelineAxis>,
    /// Tasks in `groups`.
    pub total: usize,
    /// More tasks match than a view shows; narrow the filter to see them.
    pub truncated: bool,
}

fn name_map(c: &rusqlite::Connection, text: &str, org_id: &str) -> Result<HashMap<String, String>> {
    let mut stmt = c.prepare(text).map_err(sql::err)?;
    let rows = stmt
        .query_map([org_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(sql::err)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
}

fn to_row(
    task: Task,
    agents: &HashMap<String, String>,
    projects: &HashMap<String, String>,
    sprints: &HashMap<String, String>,
    idents: &HashMap<String, String>,
) -> TaskRow {
    let assignee_name = match (&task.assignee_agent_id, &task.assignee_user_id) {
        (Some(a), _) => agents
            .get(a)
            .cloned()
            .unwrap_or_else(|| "Unknown agent".into()),
        (None, Some(_)) => "Board".into(),
        (None, None) => "Unassigned".into(),
    };
    let created_by_name = match &task.created_by {
        Actor::Board(_) => "Board".to_string(),
        Actor::Agent(a) => agents
            .get(a)
            .cloned()
            .unwrap_or_else(|| "Unknown agent".into()),
        Actor::System => "Kite".to_string(),
    };
    let project_name = task
        .project_id
        .as_ref()
        .and_then(|p| projects.get(p).cloned());
    let sprint_name = task
        .sprint_id
        .as_ref()
        .and_then(|s| sprints.get(s).cloned());
    let parent_identifier = task.parent_id.as_ref().and_then(|p| idents.get(p).cloned());
    TaskRow {
        task,
        assignee_name,
        project_name,
        sprint_name,
        parent_identifier,
        created_by_name,
    }
}

impl OrgStore {
    /// The org's tasks arranged the way `actor` saved, narrowed by `filter`.
    pub fn task_view(
        &self,
        actor: &Actor,
        org_id: &Id,
        filter: &TaskViewFilter,
    ) -> Result<TaskView> {
        let prefs = self.task_view_prefs(actor, org_id)?;
        let statuses = if filter.include_finished {
            TaskStatus::ALL.to_vec()
        } else {
            prefs.statuses()
        };
        let layout = filter.layout.unwrap_or(prefs.layout);
        let page = self.tasks(&TaskQuery {
            org_id: org_id.clone(),
            statuses: statuses.clone(),
            assignee_agent_id: filter.assignee_agent_id.clone(),
            project_id: filter.project_id.clone(),
            sprint_id: filter.sprint_id.clone(),
            search: filter.search.clone(),
            limit: Some(VIEW_LIMIT),
            ..Default::default()
        })?;
        let (agents, projects, sprints, idents) = self.read(|c| {
            Ok((
                name_map(c, "SELECT id, name FROM agents WHERE org_id = ?1", org_id)?,
                name_map(c, "SELECT id, name FROM projects WHERE org_id = ?1", org_id)?,
                name_map(c, "SELECT id, name FROM sprints WHERE org_id = ?1", org_id)?,
                name_map(
                    c,
                    "SELECT id, identifier FROM tasks WHERE org_id = ?1",
                    org_id,
                )?,
            ))
        })?;
        let total = page.tasks.len();
        let rows = page
            .tasks
            .into_iter()
            .map(|t| to_row(t, &agents, &projects, &sprints, &idents))
            .collect();
        let mut groups = arrange(rows, layout, prefs.group, prefs.sort, &statuses);
        let axis = if layout == TaskLayout::Timeline {
            lay_out_timeline(&mut groups, self.now())
        } else {
            None
        };
        Ok(TaskView {
            prefs,
            groups,
            axis,
            total,
            truncated: page.next.is_some(),
        })
    }
}
