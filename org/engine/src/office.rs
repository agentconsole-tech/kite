//! The Office view's inputs, read from the store: each agent's live run,
//! its current or waiting task, and the agent-to-agent interactions of the
//! last few minutes from the Ledger. The placing rules are
//! `org_core::office::place`; this module only gathers. Read-only, no model
//! call, cheap enough to refresh on every `org:changed`.

use chrono::Duration;
use org_core::office::{
    self, AgentInput, Interaction, OfficeTask, OfficeView, MEETING_WINDOW_MINUTES,
};
use org_core::{Actor, AgentStatus, Result, Task, TaskStatus, Timestamp};
use org_store::ledger::LedgerQuery;
use org_store::runs::RunQuery;
use org_store::tasks::TaskQuery;
use org_store::OrgStore;

/// Most Ledger rows read for meetings; a busy minute can't make it slow.
const LEDGER_ROWS: u32 = 300;

fn status_label(s: TaskStatus) -> String {
    let words = s.as_str().replace('_', " ");
    let mut chars = words.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

fn office_task(t: &Task) -> OfficeTask {
    OfficeTask {
        id: t.id.clone(),
        identifier: t.identifier.clone(),
        title: t.title.clone(),
        status_label: status_label(t.status),
    }
}

fn agent_tasks(
    store: &OrgStore,
    org_id: &str,
    agent_id: &str,
    statuses: Vec<TaskStatus>,
) -> Result<Vec<Task>> {
    Ok(store
        .tasks(&TaskQuery {
            org_id: org_id.into(),
            assignee_agent_id: Some(agent_id.into()),
            statuses,
            limit: Some(1),
            ..Default::default()
        })?
        .tasks)
}

/// The building for `org_id` at `now`: rooms, every agent's place and state,
/// and who is meeting whom (see `org_core::office`).
pub fn view(store: &OrgStore, org_id: &str, now: Timestamp) -> Result<OfficeView> {
    let agents = store.agents(org_id)?;
    let mut inputs = Vec::with_capacity(agents.len());
    for a in &agents {
        if a.status == AgentStatus::Terminated {
            continue;
        }
        let live = store.live_runs(&a.id)?;
        let running = !live.is_empty();
        let waiting = !agent_tasks(
            store,
            org_id,
            &a.id,
            vec![TaskStatus::InReview, TaskStatus::Blocked],
        )?
        .is_empty();
        let live_task = live
            .iter()
            .find_map(|r| r.task_id.as_deref())
            .map(|id| store.task(id))
            .transpose()?;
        let task = match live_task {
            Some(t) => Some(t),
            None => agent_tasks(
                store,
                org_id,
                &a.id,
                vec![
                    TaskStatus::InProgress,
                    TaskStatus::Todo,
                    TaskStatus::InReview,
                    TaskStatus::Blocked,
                ],
            )?
            .into_iter()
            .next(),
        };
        let chat_id = match live.iter().find_map(|r| r.chat_id.clone()) {
            Some(c) => Some(c),
            None => store
                .runs(&RunQuery {
                    org_id: org_id.into(),
                    agent_id: Some(a.id.clone()),
                    limit: Some(1),
                    ..Default::default()
                })?
                .into_iter()
                .find_map(|r| r.chat_id),
        };
        inputs.push(AgentInput {
            id: a.id.clone(),
            name: a.name.clone(),
            role: a.role,
            title: a.title.clone(),
            status: a.status,
            running,
            waiting_on_board: waiting,
            task: task.as_ref().map(office_task),
            chat_id,
        });
    }

    let rows = store
        .ledger(&LedgerQuery {
            org_id: org_id.into(),
            from: Some(now - Duration::minutes(MEETING_WINDOW_MINUTES)),
            limit: Some(LEDGER_ROWS),
            ..Default::default()
        })?
        .rows;
    let mut talks = Vec::new();
    for row in rows {
        let e = row.entry;
        let Actor::Agent(from) = &e.actor else {
            continue;
        };
        let text_of = |key: &str| {
            e.details
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        };
        let (to, text) = match e.action.as_str() {
            "task.created" => match &e.agent_id {
                Some(to) => (
                    to.clone(),
                    format!("Handed {}: {}", text_of("identifier"), text_of("title")),
                ),
                None => continue,
            },
            "task.commented" => {
                let Ok(task) = store.task(&e.entity_id) else {
                    continue;
                };
                let Some(to) = task.assignee_agent_id.clone() else {
                    continue;
                };
                let id = text_of("commentId");
                let body = store
                    .comments(&task.id)?
                    .into_iter()
                    .find(|c| c.id == id)
                    .map(|c| c.body)
                    .unwrap_or_default();
                (
                    to,
                    if body.trim().is_empty() {
                        format!("Commented on {}", task.identifier)
                    } else {
                        body
                    },
                )
            }
            "case.handoff_requested" => {
                let to = text_of("toAgentId");
                if to.is_empty() {
                    continue;
                }
                let phase = text_of("phase");
                (
                    to,
                    if phase.is_empty() {
                        "Passing the case over".to_string()
                    } else {
                        format!("Passing the case over for {phase}")
                    },
                )
            }
            _ => continue,
        };
        talks.push(Interaction {
            from: from.clone(),
            to,
            text,
            at: e.created_at,
        });
    }
    Ok(office::place(&inputs, &talks, now))
}
