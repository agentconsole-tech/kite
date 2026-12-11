//! Private tasks and projects in shared orgs (store v31: `tasks.private_owner`,
//! `task_grants`, `projects.private_owner`, `project_members`). Rules are
//! `org_core::privacy`; `org-store::shared` calls `visible` on every member
//! read, so hidden work is "not found". Changes write Ledger entries
//! (`task.privacy_changed`, `task.shared`, `task.unshared`, and the project
//! equivalents) that name people by id only.

use org_core::permissions::MemberRole;
use org_core::privacy::{self, Node, ProjectAccess};
use org_core::{Id, OrgError, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::members::{find_member, role_in, Person};
use crate::sql;
use crate::OrgStore;

/// A project as a team member sees it (Team → Projects).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedProject {
    pub id: Id,
    pub name: String,
    pub description: Option<String>,
    pub private: bool,
    /// The private project's owner (email).
    pub owner: Option<String>,
    /// A private project's members (emails).
    pub members: Vec<String>,
    /// This person may change its privacy and members.
    pub can_manage: bool,
    /// Unfinished tasks in it this person can see.
    pub open_tasks: usize,
}

/// Who can see a task and why, for the share sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskAccess {
    pub private: bool,
    pub owner: Option<String>,
    /// People it's shared with directly (emails).
    pub shared_with: Vec<String>,
    /// Private ancestors whose audience also sees it (identifiers).
    pub inherited_from: Vec<String>,
    /// The task's project is private.
    pub in_private_project: bool,
    /// The viewer may change this.
    pub can_manage: bool,
}

fn node(c: &Connection, task_id: &str) -> Result<(Node, Option<String>, Option<String>, String)> {
    let (owner, ctype, cid, parent, project, ident): (Option<String>, String, String, Option<String>, Option<String>, String) = c
        .query_row("SELECT private_owner, created_by_type, created_by_id, parent_id, project_id, identifier FROM tasks WHERE id = ?1", [task_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Task"))?;
    let mut stmt = c
        .prepare("SELECT user_id FROM task_grants WHERE task_id = ?1")
        .map_err(sql::err)?;
    let grants = stmt
        .query_map([task_id], |r| r.get::<_, String>(0))
        .map_err(sql::err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql::err)?;
    let creator = (ctype == "board").then_some(cid);
    Ok((
        Node {
            private_owner: owner,
            grants,
            creator,
        },
        parent,
        project,
        ident,
    ))
}

/// The task and its ancestors (task first), plus its project id and identifiers.
fn chain(c: &Connection, task_id: &str) -> Result<(Vec<Node>, Vec<String>, Option<String>)> {
    let (first, mut parent, project, ident) = node(c, task_id)?;
    let mut nodes = vec![first];
    let mut idents = vec![ident];
    while let Some(p) = parent.take() {
        if nodes.len() > 50 {
            break;
        }
        let (n, next, _, ident) = node(c, &p)?;
        nodes.push(n);
        idents.push(ident);
        parent = next;
    }
    Ok((nodes, idents, project))
}

fn project_access(c: &Connection, project_id: &str) -> Result<ProjectAccess> {
    let owner: Option<String> = c
        .query_row(
            "SELECT private_owner FROM projects WHERE id = ?1",
            [project_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql::err)?
        .flatten();
    let mut stmt = c
        .prepare("SELECT user_id FROM project_members WHERE project_id = ?1")
        .map_err(sql::err)?;
    let members = stmt
        .query_map([project_id], |r| r.get::<_, String>(0))
        .map_err(sql::err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql::err)?;
    Ok(ProjectAccess {
        private_owner: owner,
        members,
    })
}

/// Can `user` (with `role`) see `task_id`? Used by every shared-org read.
pub(crate) fn visible(c: &Connection, user: &str, role: MemberRole, task_id: &str) -> Result<bool> {
    if role == MemberRole::Owner {
        return Ok(true);
    }
    let (nodes, _, project) = chain(c, task_id)?;
    let p = project.map(|p| project_access(c, &p)).transpose()?;
    Ok(privacy::task_visible(user, role, &nodes, p.as_ref()))
}

fn email_of(c: &Connection, org_id: &str, user: &str) -> Result<String> {
    Ok(find_member(c, org_id, user)?
        .map(|m| m.email)
        .unwrap_or_else(|| user.to_string()))
}

impl OrgStore {
    /// Who can see a task and why (the share sheet), for a member who can see it.
    pub fn task_access(&self, person: &Person, org_id: &Id, task_id: &Id) -> Result<TaskAccess> {
        self.read(|c| {
            let role = role_in(c, org_id, &person.user_id)?;
            if !visible(c, &person.user_id, role, task_id)? {
                return Err(OrgError::not_found("Task"));
            }
            let (nodes, idents, project) = chain(c, task_id)?;
            let me = &nodes[0];
            let shared_with = me
                .grants
                .iter()
                .map(|g| email_of(c, org_id, g))
                .collect::<Result<_>>()?;
            let inherited_from = nodes
                .iter()
                .zip(&idents)
                .skip(1)
                .filter(|(n, _)| n.private_owner.is_some())
                .map(|(_, i)| i.clone())
                .collect();
            let in_private_project = project
                .map(|p| project_access(c, &p))
                .transpose()?
                .is_some_and(|p| p.private_owner.is_some());
            Ok(TaskAccess {
                private: me.private_owner.is_some(),
                owner: me
                    .private_owner
                    .as_deref()
                    .map(|o| email_of(c, org_id, o))
                    .transpose()?,
                shared_with,
                inherited_from,
                in_private_project,
                can_manage: privacy::can_manage(
                    &person.user_id,
                    role,
                    me.private_owner.as_deref(),
                    me.creator.as_deref(),
                ),
            })
        })
    }

    /// Make a task private (owned by `person`) or public again.
    pub fn set_task_private(
        &self,
        person: &Person,
        org_id: &Id,
        task_id: &Id,
        private: bool,
    ) -> Result<TaskAccess> {
        self.write(|tx, now| {
            let role = role_in(tx, org_id, &person.user_id)?;
            if !visible(tx, &person.user_id, role, task_id)? {
                return Err(OrgError::not_found("Task"));
            }
            let (n, _, _, _) = node(tx, task_id)?;
            if !privacy::can_manage(&person.user_id, role, n.private_owner.as_deref(), n.creator.as_deref()) {
                return Err(OrgError::forbidden("Only its owner, its creator or an admin can change who sees this task"));
            }
            if !private {
                // Making a task public cannot override access inherited from a
                // private ancestor or a private project: those stay the source.
                let (nodes, idents, project) = chain(tx, task_id)?;
                if let Some((_, ident)) = nodes.iter().zip(&idents).skip(1).find(|(n, _)| n.private_owner.is_some()) {
                    return Err(OrgError::conflict(format!("This task is private through {ident}. Change that task's access first."), None));
                }
                if let Some(p) = project {
                    if project_access(tx, &p)?.private_owner.is_some() {
                        return Err(OrgError::conflict("This task is private through its project. Change the project's access first.", None));
                    }
                }
            }
            tx.execute("UPDATE tasks SET private_owner = ?2 WHERE id = ?1", params![task_id, private.then_some(&person.user_id)]).map_err(sql::err)?;
            if !private {
                tx.execute("DELETE FROM task_grants WHERE task_id = ?1", [task_id]).map_err(sql::err)?;
            }
            ledger::record(tx, now, Entry::new(org_id, &person.actor(), "task.privacy_changed", "task", task_id).details(json!({ "private": private })))?;
            Ok(())
        })?;
        self.task_access(person, org_id, task_id)
    }

    /// Share a task with a teammate, or stop sharing it (`share = false`).
    pub fn share_task(
        &self,
        person: &Person,
        org_id: &Id,
        task_id: &Id,
        email: &str,
        share: bool,
    ) -> Result<TaskAccess> {
        self.write(|tx, now| {
            let role = role_in(tx, org_id, &person.user_id)?;
            if !visible(tx, &person.user_id, role, task_id)? {
                return Err(OrgError::not_found("Task"));
            }
            let (n, _, _, _) = node(tx, task_id)?;
            if !privacy::can_manage(&person.user_id, role, n.private_owner.as_deref(), n.creator.as_deref()) {
                return Err(OrgError::forbidden("Only its owner, its creator or an admin can share this task"));
            }
            let email = email.trim().to_lowercase();
            let user: String = tx
                .query_row("SELECT user_id FROM org_members WHERE org_id = ?1 AND lower(email) = ?2", params![org_id, email], |r| r.get(0))
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::invalid("That person isn't in this org"))?;
            if share {
                tx.execute("INSERT OR IGNORE INTO task_grants (task_id, user_id, granted_by, created_at) VALUES (?1, ?2, ?3, ?4)", params![task_id, user, person.user_id, sql::ts(now)]).map_err(sql::err)?;
            } else {
                tx.execute("DELETE FROM task_grants WHERE task_id = ?1 AND user_id = ?2", params![task_id, user]).map_err(sql::err)?;
            }
            ledger::record(tx, now, Entry::new(org_id, &person.actor(), if share { "task.shared" } else { "task.unshared" }, "task", task_id).details(json!({ "user": user })))?;
            Ok(())
        })?;
        self.task_access(person, org_id, task_id)
    }

    /// The org's projects this person can see, by name.
    pub fn shared_projects(&self, person: &Person, org_id: &Id) -> Result<Vec<SharedProject>> {
        self.read(|c| {
            let role = role_in(c, org_id, &person.user_id)?;
            let mut stmt = c.prepare("SELECT id, name, description, private_owner FROM projects WHERE org_id = ?1 AND archived_at IS NULL ORDER BY name COLLATE NOCASE").map_err(sql::err)?;
            let rows: Vec<(String, String, Option<String>, Option<String>)> = stmt.query_map([org_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            let mut out = Vec::new();
            for (id, name, description, owner) in rows {
                let access = project_access(c, &id)?;
                if !privacy::project_visible(&person.user_id, role, &access) {
                    continue;
                }
                let mut t = c.prepare("SELECT id FROM tasks WHERE project_id = ?1 AND status NOT IN ('done', 'cancelled') AND conversation_agent_id IS NULL").map_err(sql::err)?;
                let tasks: Vec<String> = t.query_map([&id], |r| r.get(0)).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
                let mut open_tasks = 0;
                for task in &tasks {
                    if visible(c, &person.user_id, role, task)? {
                        open_tasks += 1;
                    }
                }
                out.push(SharedProject {
                    can_manage: privacy::can_manage(&person.user_id, role, owner.as_deref(), None),
                    private: owner.is_some(),
                    owner: owner.as_deref().map(|o| email_of(c, org_id, o)).transpose()?,
                    members: access.members.iter().map(|m| email_of(c, org_id, m)).collect::<Result<_>>()?,
                    id,
                    name,
                    description,
                    open_tasks,
                });
            }
            Ok(out)
        })
    }

    /// Create a project in a shared org, for a member; `private` makes it theirs to share.
    pub fn create_shared_project(
        &self,
        person: &Person,
        org_id: &Id,
        name: &str,
        description: Option<&str>,
        private: bool,
    ) -> Result<SharedProject> {
        self.read(|c| role_in(c, org_id, &person.user_id))?;
        let p = self.create_project(
            &person.actor(),
            crate::work::NewProject {
                org_id: org_id.clone(),
                name: name.to_string(),
                description: description.map(str::to_string),
                ..Default::default()
            },
        )?;
        if private {
            // The creator owns a project made private at birth, whatever their role.
            self.write(|tx, now| {
                tx.execute(
                    "UPDATE projects SET private_owner = ?2 WHERE id = ?1",
                    params![p.id, person.user_id],
                )
                .map_err(sql::err)?;
                ledger::record(
                    tx,
                    now,
                    Entry::new(
                        org_id,
                        &person.actor(),
                        "project.privacy_changed",
                        "project",
                        &p.id,
                    )
                    .details(json!({ "private": true })),
                )?;
                Ok(())
            })?;
        }
        self.shared_projects(person, org_id)?
            .into_iter()
            .find(|x| x.id == p.id)
            .ok_or_else(|| OrgError::not_found("Project"))
    }

    /// Whether `person` can see `project_id` (and so put tasks in it).
    pub fn project_visible_to(
        &self,
        person: &Person,
        org_id: &Id,
        project_id: &Id,
    ) -> Result<bool> {
        self.read(|c| {
            let role = role_in(c, org_id, &person.user_id)?;
            let exists: bool = c
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM projects WHERE id = ?1 AND org_id = ?2)",
                    params![project_id, org_id],
                    |r| r.get(0),
                )
                .map_err(sql::err)?;
            Ok(exists
                && privacy::project_visible(&person.user_id, role, &project_access(c, project_id)?))
        })
    }

    /// Make a project private (owned by `person`) or public. Owners/admins or its current owner only.
    pub fn set_project_private(
        &self,
        person: &Person,
        org_id: &Id,
        project_id: &Id,
        private: bool,
    ) -> Result<()> {
        self.write(|tx, now| {
            let role = role_in(tx, org_id, &person.user_id)?;
            let owner: Option<String> = tx
                .query_row(
                    "SELECT private_owner FROM projects WHERE id = ?1 AND org_id = ?2",
                    params![project_id, org_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Project"))?;
            if !privacy::can_manage(&person.user_id, role, owner.as_deref(), None) {
                return Err(OrgError::forbidden(
                    "Only an admin or the project's owner can change who sees it",
                ));
            }
            tx.execute(
                "UPDATE projects SET private_owner = ?2 WHERE id = ?1",
                params![project_id, private.then_some(&person.user_id)],
            )
            .map_err(sql::err)?;
            if !private {
                tx.execute(
                    "DELETE FROM project_members WHERE project_id = ?1",
                    [project_id],
                )
                .map_err(sql::err)?;
            }
            ledger::record(
                tx,
                now,
                Entry::new(
                    org_id,
                    &person.actor(),
                    "project.privacy_changed",
                    "project",
                    project_id,
                )
                .details(json!({ "private": private })),
            )?;
            Ok(())
        })
    }

    /// Add or remove a member of a private project (by email).
    pub fn set_project_member(
        &self,
        person: &Person,
        org_id: &Id,
        project_id: &Id,
        email: &str,
        member: bool,
    ) -> Result<Vec<String>> {
        self.write(|tx, now| {
            let role = role_in(tx, org_id, &person.user_id)?;
            let owner: Option<String> = tx
                .query_row("SELECT private_owner FROM projects WHERE id = ?1 AND org_id = ?2", params![project_id, org_id], |r| r.get(0))
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::not_found("Project"))?;
            if !privacy::can_manage(&person.user_id, role, owner.as_deref(), None) {
                return Err(OrgError::forbidden("Only an admin or the project's owner can change its members"));
            }
            let user: String = tx
                .query_row("SELECT user_id FROM org_members WHERE org_id = ?1 AND lower(email) = ?2", params![org_id, email.trim().to_lowercase()], |r| r.get(0))
                .optional()
                .map_err(sql::err)?
                .ok_or_else(|| OrgError::invalid("That person isn't in this org"))?;
            if member {
                tx.execute("INSERT OR IGNORE INTO project_members (project_id, user_id, added_by, created_at) VALUES (?1, ?2, ?3, ?4)", params![project_id, user, person.user_id, sql::ts(now)]).map_err(sql::err)?;
            } else {
                tx.execute("DELETE FROM project_members WHERE project_id = ?1 AND user_id = ?2", params![project_id, user]).map_err(sql::err)?;
            }
            ledger::record(tx, now, Entry::new(org_id, &person.actor(), if member { "project.member_added" } else { "project.member_removed" }, "project", project_id).details(json!({ "user": user })))?;
            let p = project_access(tx, project_id)?;
            p.members.iter().map(|m| email_of(tx, org_id, m)).collect()
        })
    }
}
