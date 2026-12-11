//! Liveness for tasks parked on work they delegated.
//!
//! A manager that ends its turn while its delegated children are still open is
//! parked `blocked` until one of them reports back
//! (`Engine::note_delegated_result`). That wake can never come when the child
//! can't move: it has no assignee, its agent is paused, terminated or erroring,
//! it sits in the backlog (which the orchestrator never starts), or its run
//! never ends. The parent then waits forever, and nothing on the Board's screens
//! says so.
//!
//! So the park records when it began ([`OrgStore::park_on_children`]), and
//! [`OrgStore::delegation_waits`] reads every parked parent with what each open
//! child needs to judge whether it can still move. The engine bounds the wait
//! with that: it wakes the manager with a note naming the child and the reason
//! instead of waiting for a report that will never come.
//!
//! This module also reads the whole **wait graph** ([`OrgStore::wait_edges`]):
//! a dependency (`blocked_by`), a parked parent's open child, or a child in
//! review whose parent's run is what reviews it. Two agents can wait on each
//! other through different kinds of edge — A parks on B's task, B is blocked
//! by C, and C is in review waiting for A — and no amount of waiting clears
//! that. [`OrgStore::review_deadlocks`] finds the cycles a review closes, and
//! `add_blocker` refuses an edge that would close one, so a new deadlock is
//! never written in the first place.

use std::collections::{HashMap, HashSet, VecDeque};

use org_core::{Actor, AgentStatus, Id, Result, Task, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::sql;
use crate::tasks::{load_task, row_to_task, transition_in_tx};
use crate::OrgStore;

/// One child that keeps its manager waiting.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedChild {
    pub task: Task,
    /// Its assignee's status; `None` when nobody is assigned.
    pub agent_status: Option<AgentStatus>,
    /// When the child's queued/running run began, if it has one.
    pub run_started_at: Option<Timestamp>,
}

/// A task the Board or an agent parked on its children, and the children still
/// being worked on (backlog, todo or in progress).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegationWait {
    pub parent: Task,
    /// Since when the parent has been blocked on this work.
    pub waiting_since: Timestamp,
    pub children: Vec<DelegatedChild>,
}

impl OrgStore {
    /// Park `task` as blocked on the work it delegated, and remember since
    /// when. `note_delegated_result` and the engine's wait sweep clear the
    /// stamp by moving the task out of `blocked`.
    pub fn park_on_children(&self, actor: &Actor, task_id: &Id) -> Result<Task> {
        self.write(|tx, now| {
            let task = transition_in_tx(tx, now, actor, task_id, TaskStatus::Blocked, None)?;
            tx.execute(
                "UPDATE tasks SET delegation_wait_at = ?2 WHERE id = ?1",
                params![task_id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            Ok(task)
        })
    }

    /// Every task currently parked on delegated work, with its open children.
    ///
    /// Children assigned to the same agent as the parent are left out: they
    /// don't keep it waiting (`NoteDelegated` does the same), so they can't be
    /// what strands it.
    pub fn delegation_waits(&self) -> Result<Vec<DelegationWait>> {
        self.read(|c| {
            let parked: Vec<(Id, Timestamp)> = {
                let mut stmt = c
                    .prepare(
                        "SELECT t.id, t.delegation_wait_at FROM tasks t
                         JOIN orgs o ON o.id = t.org_id
                         WHERE t.status = 'blocked' AND t.delegation_wait_at IS NOT NULL
                           AND o.archived_at IS NULL AND o.paused_at IS NULL
                         ORDER BY t.delegation_wait_at",
                    )
                    .map_err(sql::err)?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get(0)?, sql::get_ts(r, "delegation_wait_at")?)))
                    .map_err(sql::err)?;
                rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
            };
            let mut out = Vec::new();
            for (id, waiting_since) in parked {
                let parent = load_task(c, &id)?;
                let agent = parent.assignee_agent_id.as_deref();
                let children: Vec<Task> = {
                    let mut stmt = c
                        .prepare(
                            "SELECT * FROM tasks
                             WHERE parent_id = ?1 AND status IN ('backlog', 'todo', 'in_progress')
                               AND (?2 IS NULL OR assignee_agent_id IS NULL OR assignee_agent_id <> ?2)
                             ORDER BY number",
                        )
                        .map_err(sql::err)?;
                    let rows = stmt
                        .query_map(params![&parent.id, agent], row_to_task)
                        .map_err(sql::err)?;
                    rows.collect::<rusqlite::Result<_>>().map_err(sql::err)?
                };
                let mut kids = Vec::with_capacity(children.len());
                for child in children {
                    let agent_status = match child.assignee_agent_id.as_deref() {
                        Some(agent_id) => c
                            .query_row("SELECT status FROM agents WHERE id = ?1", [agent_id], |r| {
                                r.get::<_, String>(0)
                            })
                            .optional()
                            .map_err(sql::err)?
                            .and_then(|s| AgentStatus::parse(&s)),
                        None => None,
                    };
                    let run_started_at = c
                        .query_row(
                            "SELECT COALESCE(started_at, created_at) FROM runs
                             WHERE task_id = ?1 AND status IN ('queued', 'running')
                             ORDER BY created_at LIMIT 1",
                            [&child.id],
                            |r| r.get::<_, String>(0),
                        )
                        .optional()
                        .map_err(sql::err)?
                        .and_then(|s| {
                            chrono::DateTime::parse_from_rfc3339(&s)
                                .ok()
                                .map(|t| t.with_timezone(&chrono::Utc))
                        });
                    kids.push(DelegatedChild {
                        task: child,
                        agent_status,
                        run_started_at,
                    });
                }
                out.push(DelegationWait {
                    parent,
                    waiting_since,
                    children: kids,
                });
            }
            Ok(out)
        })
    }
}

// ─── The wait graph ─────────────────────────────────────────────────────────
// Two agents can wait on each other: A parks on B's task, B is blocked by C,
// and C is in review waiting for A to run and review it. Time can't fix that,
// so it has to be detected (and refused when an edge would create it).

/// What a task is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitKind {
    /// A dependency: the task can't start until the blocker finishes.
    Dependency,
    /// A parked parent waiting on a child it delegated to another agent.
    Delegation,
    /// A child in review: its parent's run is what reviews it.
    Review,
}

/// `task` can't move until `on` moves.
#[derive(Debug, Clone, PartialEq)]
pub struct WaitEdge {
    pub task: Id,
    pub on: Id,
    pub kind: WaitKind,
}

/// A child in review that closes a wait cycle back to its blocked parent.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewDeadlock {
    /// The blocked parent whose run is needed to review `child`.
    pub parent: Task,
    pub child: Task,
    /// Identifiers along the wait path from `parent` back to `child`.
    pub chain: Vec<Id>,
}

/// Every "can't move until" edge among open tasks.
pub(crate) fn wait_edges(c: &Connection) -> Result<Vec<WaitEdge>> {
    let mut out = Vec::new();
    // A dependency only holds work that hasn't started: an in-progress task is
    // already running, and a review isn't waiting on a blocker either.
    {
        let mut stmt = c
            .prepare(
                "SELECT b.task_id, b.blocked_by FROM task_blockers b
                 JOIN tasks t ON t.id = b.task_id
                 JOIN tasks d ON d.id = b.blocked_by
                 WHERE t.status IN ('backlog', 'todo', 'blocked')
                   AND d.status NOT IN ('done', 'cancelled')",
            )
            .map_err(sql::err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql::err)?;
        for row in rows {
            let (task, on) = row.map_err(sql::err)?;
            out.push(WaitEdge {
                task,
                on,
                kind: WaitKind::Dependency,
            });
        }
    }
    // A parked parent waits on every open child assigned to another agent,
    // exactly like `open_delegated_children`.
    {
        let mut stmt = c
            .prepare(
                "SELECT p.id, ch.id FROM tasks p
                 JOIN tasks ch ON ch.parent_id = p.id
                 WHERE p.status = 'blocked'
                   AND ch.status IN ('backlog', 'todo', 'in_progress')
                   AND (p.assignee_agent_id IS NULL
                        OR (ch.assignee_agent_id IS NOT NULL
                            AND ch.assignee_agent_id <> p.assignee_agent_id))",
            )
            .map_err(sql::err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql::err)?;
        for row in rows {
            let (task, on) = row.map_err(sql::err)?;
            out.push(WaitEdge {
                task,
                on,
                kind: WaitKind::Delegation,
            });
        }
    }
    // A child in review is unblocked by its parent's manager reviewing it, so
    // it waits on the parent's run — and that run can't start while the parent
    // is parked.
    {
        let mut stmt = c
            .prepare(
                "SELECT ch.id, p.id FROM tasks ch
                 JOIN tasks p ON p.id = ch.parent_id
                 WHERE ch.status = 'in_review' AND p.status = 'blocked'
                   AND p.assignee_agent_id IS NOT NULL",
            )
            .map_err(sql::err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(sql::err)?;
        for row in rows {
            let (task, on) = row.map_err(sql::err)?;
            out.push(WaitEdge {
                task,
                on,
                kind: WaitKind::Review,
            });
        }
    }
    Ok(out)
}

/// The path `from → … → to` through the wait edges, when one exists.
fn reachable(edges: &[WaitEdge], from: &str, to: &str) -> Option<Vec<Id>> {
    if from == to {
        return Some(vec![from.to_string()]);
    }
    let mut next: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in edges {
        next.entry(e.task.as_str()).or_default().push(e.on.as_str());
    }
    let mut prev: HashMap<&str, &str> = HashMap::new();
    let mut seen: HashSet<&str> = HashSet::from([from]);
    let mut queue = VecDeque::from([from]);
    while let Some(node) = queue.pop_front() {
        for on in next.get(node).into_iter().flatten() {
            if !seen.insert(on) {
                continue;
            }
            prev.insert(on, node);
            if *on == to {
                let mut path = vec![to.to_string()];
                let mut cur = to;
                while let Some(p) = prev.get(cur) {
                    path.push((*p).to_string());
                    cur = p;
                    if *p == from {
                        break;
                    }
                }
                path.reverse();
                return Some(path);
            }
            queue.push_back(on);
        }
    }
    None
}

/// Does `from` already wait on `to`, directly or through any kind of edge?
/// `add_blocker` asks this before writing a new dependency (inside its
/// transaction), so a blocker can't close a loop through a delegation or a
/// review.
pub(crate) fn waits_on(c: &Connection, from: &str, to: &str) -> Result<bool> {
    Ok(reachable(&wait_edges(c)?, from, to).is_some())
}

impl OrgStore {
    /// Every wait edge in the database, for callers that draw the graph.
    pub fn wait_edges(&self) -> Result<Vec<WaitEdge>> {
        self.read(wait_edges)
    }

    /// Review waits that close a cycle: the child is in review, and the
    /// blocked parent it needs can reach it again through other waits. Waiting
    /// can't clear these, so the engine wakes the parent to review the child.
    pub fn review_deadlocks(&self) -> Result<Vec<ReviewDeadlock>> {
        self.read(|c| {
            let edges = wait_edges(c)?;
            let mut seen: HashSet<(Id, Id)> = HashSet::new();
            let mut out = Vec::new();
            for edge in edges.iter().filter(|e| e.kind == WaitKind::Review) {
                let (child, parent) = (edge.task.clone(), edge.on.clone());
                if !seen.insert((parent.clone(), child.clone())) {
                    continue;
                }
                let Some(path) = reachable(&edges, &parent, &child) else {
                    continue;
                };
                let chain = path
                    .iter()
                    .map(|id| {
                        c.query_row("SELECT identifier FROM tasks WHERE id = ?1", [id], |r| {
                            r.get::<_, String>(0)
                        })
                        .map_err(sql::err)
                    })
                    .collect::<Result<Vec<_>>>()?;
                out.push(ReviewDeadlock {
                    parent: load_task(c, &parent)?,
                    child: load_task(c, &child)?,
                    chain,
                });
            }
            Ok(out)
        })
    }
}
