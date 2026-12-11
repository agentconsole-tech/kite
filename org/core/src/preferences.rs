//! Personal view preferences (`server/src/services/sidebar-preferences.ts`,
//! `ui/src/components/IssueColumns.tsx`; features
//! `navigation-preferences/preferences`, `tasks/organize`). Saved per person,
//! per org. They change what a person sees, never the work itself.
//!
//! Everything read back is normalized against what exists today: an item a
//! later version removed is dropped, one it added appears in its default
//! place, and a damaged value falls back to the defaults.
//!
//! Kite differs here: collapse, sort, grouping and columns are
//! saved with the order (rather than kept in memory or in the browser),
//! because the plan asks for "order, collapse per user per org" and a desktop
//! app has one browser anyway.

use serde::{Deserialize, Serialize};

use crate::error::{OrgError, Result};
use crate::model::TaskStatus;

/// The essentials ("task" is the full-page task view): always on top of the sidebar and on the icon rail, in this
/// fixed order (not movable, not collapsible). Everything else sits inside
/// one **More** group that starts collapsed.
pub const ESSENTIAL_ITEMS: &[&str] = &["dashboard", "inbox", "map", "tasks", "task", "chats", "agents"];
/// Work sections inside More, in their default order. Tasks and Chats are
/// essentials, and Sprints is a view inside Tasks, so saved "tasks", "chats"
/// and "sprints" entries are dropped.
pub const WORK_ITEMS: &[&str] = &["routines"];
/// Records sections inside More, in their default order.
pub const RECORD_ITEMS: &[&str] = &["goals", "projects"];
/// Org sections inside More, in their default order (Agents is an essential).
pub const ORG_ITEMS: &[&str] = &["skills", "connectors", "audit"];
/// Power features, shown as More → Advanced, in their default order. They keep
/// working; they're only out of the way.
pub const MORE_ITEMS: &[&str] = &[
    "cases",
    "flows",
    "artifacts",
    "code",
    "channels",
    "runtime",
    "secrets",
];
/// Sidebar groups that can collapse: More (every non-essential section and
/// page) and the Agents list. Older groups ("company", "work", …) are dropped
/// from saved prefs, since their rows are essentials or live inside More.
pub const SIDEBAR_GROUPS: &[&str] = &["more", "agents"];

/// The Company sidebar as this person arranged it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SidebarPrefs {
    /// More → Work (routines).
    pub work: Vec<String>,
    /// More → Records (goals, projects).
    pub records: Vec<String>,
    /// More → Org (skills, connectors, audit).
    pub org: Vec<String>,
    /// More → Advanced: power features (cases, flows, artifacts, code,
    /// channels, runtime, secrets). Empty when read from prefs saved before
    /// the group existed, which is how `normalized` knows to start More collapsed.
    #[serde(default)]
    pub more: Vec<String>,
    /// Groups currently collapsed.
    pub collapsed: Vec<String>,
}

impl Default for SidebarPrefs {
    fn default() -> Self {
        SidebarPrefs {
            work: owned(WORK_ITEMS),
            records: owned(RECORD_ITEMS),
            org: owned(ORG_ITEMS),
            more: owned(MORE_ITEMS),
            collapsed: vec!["more".to_string()],
        }
    }
}

/// One change to the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SidebarChange {
    /// Move a section up (`delta` < 0) or down within its group; stops at the ends.
    Move { item: String, delta: i32 },
    /// Collapse or expand a group.
    Toggle { group: String },
}

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// `saved` limited to `known` without repeats, then anything missing in default order.
fn reconcile(saved: &[String], known: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(known.len());
    for s in saved {
        if known.contains(&s.as_str()) && !out.contains(s) {
            out.push(s.clone());
        }
    }
    for k in known {
        if !out.iter().any(|s| s == k) {
            out.push(k.to_string());
        }
    }
    out
}

impl SidebarPrefs {
    /// Bring saved prefs in line with today's sections. Prefs saved before
    /// the More group existed get it collapsed, like a new sidebar.
    pub fn normalized(self) -> Self {
        let mut collapsed: Vec<String> = Vec::new();
        if self.more.is_empty() {
            collapsed.push("more".to_string());
        }
        for g in self.collapsed {
            if SIDEBAR_GROUPS.contains(&g.as_str()) && !collapsed.contains(&g) {
                collapsed.push(g);
            }
        }
        SidebarPrefs {
            work: reconcile(&self.work, WORK_ITEMS),
            records: reconcile(&self.records, RECORD_ITEMS),
            org: reconcile(&self.org, ORG_ITEMS),
            more: reconcile(&self.more, MORE_ITEMS),
            collapsed,
        }
    }

    /// The prefs after `change`. An unknown section or group is refused.
    pub fn apply(mut self, change: &SidebarChange) -> Result<Self> {
        match change {
            SidebarChange::Move { item, delta } => {
                let list = if self.work.contains(item) {
                    &mut self.work
                } else if self.records.contains(item) {
                    &mut self.records
                } else if self.org.contains(item) {
                    &mut self.org
                } else if self.more.contains(item) {
                    &mut self.more
                } else {
                    return Err(OrgError::invalid(format!(
                        "There is no sidebar section called {item}"
                    )));
                };
                let from = list.iter().position(|s| s == item).unwrap_or(0) as i64;
                let to = (from + *delta as i64).clamp(0, list.len() as i64 - 1);
                let moved = list.remove(from as usize);
                list.insert(to as usize, moved);
            }
            SidebarChange::Toggle { group } => {
                if !SIDEBAR_GROUPS.contains(&group.as_str()) {
                    return Err(OrgError::invalid(format!(
                        "There is no sidebar group called {group}"
                    )));
                }
                match self.collapsed.iter().position(|g| g == group) {
                    Some(i) => {
                        self.collapsed.remove(i);
                    }
                    None => self.collapsed.push(group.clone()),
                }
            }
        }
        Ok(self)
    }
}

str_enum! {
    /// How Work → Tasks lays tasks out.
    TaskLayout { List => "list", Board => "board", Timeline => "timeline" }
}

str_enum! {
    /// Optional list columns (the title is always shown).
    TaskColumn {
        Id => "id",
        Status => "status",
        Priority => "priority",
        Assignee => "assignee",
        Project => "project",
        Sprint => "sprint",
        Parent => "parent",
        CreatedBy => "created_by",
        Created => "created",
        Updated => "updated",
    }
}

str_enum! {
    /// Task order within a group.
    TaskSort { Updated => "updated", Created => "created", Priority => "priority", Status => "status", Title => "title", Identifier => "identifier" }
}

str_enum! {
    /// How tasks are grouped in the list and timeline.
    TaskGrouping { None => "none", Status => "status", Priority => "priority", Assignee => "assignee", Project => "project", Sprint => "sprint" }
}

/// Work → Tasks as this person arranged it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskViewPrefs {
    pub layout: TaskLayout,
    /// In display order; at least one.
    pub columns: Vec<TaskColumn>,
    pub sort: TaskSort,
    pub group: TaskGrouping,
    /// Include done and cancelled work.
    pub show_finished: bool,
}

impl Default for TaskViewPrefs {
    fn default() -> Self {
        TaskViewPrefs {
            layout: TaskLayout::List,
            columns: vec![
                TaskColumn::Id,
                TaskColumn::Assignee,
                TaskColumn::Status,
                TaskColumn::Updated,
            ],
            sort: TaskSort::Updated,
            group: TaskGrouping::None,
            show_finished: false,
        }
    }
}

impl TaskViewPrefs {
    /// Remove repeated columns; an empty list falls back to the defaults, since
    /// a row of only a title would hide who is working on what.
    pub fn normalized(mut self) -> Self {
        let mut seen: Vec<TaskColumn> = Vec::with_capacity(self.columns.len());
        for c in self.columns {
            if !seen.contains(&c) {
                seen.push(c);
            }
        }
        self.columns = if seen.is_empty() {
            Self::default().columns
        } else {
            seen
        };
        self
    }

    /// The statuses this view lists.
    pub fn statuses(&self) -> Vec<TaskStatus> {
        TaskStatus::ALL
            .iter()
            .copied()
            .filter(|s| self.show_finished || !s.is_terminal())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_sidebars_follow_todays_sections() {
        let saved = SidebarPrefs {
            work: vec![
                "routines".into(),
                "gone".into(),
                "routines".into(),
                "flows".into(),
                "tasks".into(),
            ],
            records: vec![],
            org: vec!["agents".into(), "audit".into()],
            more: vec![],
            collapsed: vec![
                "agents".into(),
                "agents".into(),
                "work".into(),
                "gone".into(),
            ],
        };
        let n = saved.normalized();
        // "flows" moved to More and "tasks" / "agents" are essentials, so those saved entries are dropped.
        assert_eq!(n.work, ["routines"]);
        assert_eq!(n.records, RECORD_ITEMS);
        assert_eq!(n.org, ["audit", "skills", "connectors"]);
        assert_eq!(n.more, MORE_ITEMS);
        // Saved before More existed: More starts collapsed; old groups are dropped.
        assert_eq!(n.collapsed, ["more", "agents"]);
        for e in ESSENTIAL_ITEMS {
            assert!(![&n.work, &n.records, &n.org, &n.more]
                .iter()
                .any(|g| g.iter().any(|s| s == e)));
        }
        let again = n.clone().normalized();
        assert_eq!(again, n);
    }

    #[test]
    fn moves_stay_in_the_group_and_stop_at_the_ends() {
        let up = |p: SidebarPrefs, item: &str, delta| {
            p.apply(&SidebarChange::Move {
                item: item.into(),
                delta,
            })
            .unwrap()
        };
        let p = up(SidebarPrefs::default(), "connectors", -1);
        assert_eq!(p.org, ["connectors", "skills", "audit"]);
        assert_eq!(p.records, RECORD_ITEMS);
        let p = up(p, "audit", -5);
        assert_eq!(p.org[0], "audit");
        // Essentials don't move.
        assert!(SidebarPrefs::default()
            .apply(&SidebarChange::Move {
                item: "tasks".into(),
                delta: 1
            })
            .is_err());
        let p = up(p, "projects", 9);
        assert_eq!(p.records[1], "projects");
        let p = up(p, "secrets", -1);
        assert_eq!(p.more[5], "secrets");
        assert!(SidebarPrefs::default()
            .apply(&SidebarChange::Move {
                item: "nope".into(),
                delta: 1
            })
            .is_err());
    }

    #[test]
    fn toggling_collapses_then_expands() {
        let start = || SidebarPrefs {
            collapsed: vec![],
            ..SidebarPrefs::default()
        };
        for group in ["more", "agents"] {
            let t = SidebarChange::Toggle {
                group: group.into(),
            };
            let p = start().apply(&t).unwrap();
            assert_eq!(p.collapsed, [group]);
            assert!(p.apply(&t).unwrap().collapsed.is_empty());
        }
        assert_eq!(SidebarPrefs::default().collapsed, ["more"]);
        for gone in ["nope", "work", "company"] {
            assert!(SidebarPrefs::default()
                .apply(&SidebarChange::Toggle { group: gone.into() })
                .is_err());
        }
    }

    #[test]
    fn task_views_keep_columns_usable() {
        let p = TaskViewPrefs {
            columns: vec![TaskColumn::Project, TaskColumn::Project, TaskColumn::Id],
            ..Default::default()
        }
        .normalized();
        assert_eq!(p.columns, [TaskColumn::Project, TaskColumn::Id]);
        let p = TaskViewPrefs {
            columns: vec![],
            ..Default::default()
        }
        .normalized();
        assert_eq!(p.columns, TaskViewPrefs::default().columns);
    }

    #[test]
    fn finished_work_is_opt_in() {
        let open = TaskViewPrefs::default().statuses();
        assert!(!open.contains(&TaskStatus::Done) && open.contains(&TaskStatus::Blocked));
        assert_eq!(
            TaskViewPrefs {
                show_finished: true,
                ..Default::default()
            }
            .statuses()
            .len(),
            TaskStatus::ALL.len()
        );
    }

    #[test]
    fn damaged_json_gets_defaults_field_by_field() {
        let p: TaskViewPrefs = serde_json::from_str(r#"{"layout":"board"}"#).unwrap();
        assert_eq!((p.layout, p.sort), (TaskLayout::Board, TaskSort::Updated));
    }
}
