//! Developer labs (`developer-labs/interaction-labs`, `performance`;
//! the `/ux-lab` routes). Made-up
//! data for contributors, built by the real store code in a **throwaway
//! in-memory database**, so every state comes from the same code paths the
//! product uses and nothing touches the company database. Only reachable
//! when a `dev.*` flag is on (`org_core::announcements::flags`).
//!
//! These are fixtures, not verification: a card looking right here doesn't
//! prove the real flow works.

use std::time::Instant;

use org_core::interactions::{ContinuationPolicy, Request, Resolver, ResolverPolicy, Response};
use org_core::{Actor, AgentRole, Comment, OrgError, Result};
use org_store::agents::NewAgent;
use org_store::interactions::{Interaction, NewInteraction};
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::OrgStore;
use serde::Serialize;
use serde_json::json;

/// Most comments the long-thread fixture builds.
pub const MAX_THREAD: usize = 2000;

/// One labelled state of a request card.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LabCase {
    pub label: String,
    pub interaction: Interaction,
}

/// The long-thread fixture and how long Rust took to build it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LabThread {
    pub comments: Vec<Comment>,
    pub build_ms: u64,
}

fn board() -> Actor {
    Actor::Board("board".into())
}

fn lab_task(title: &str) -> Result<(OrgStore, String, String)> {
    let s = OrgStore::open_in_memory()?;
    let org = s
        .create_org(
            &board(),
            NewOrg {
                name: "Lab".into(),
                ..Default::default()
            },
        )?
        .id;
    let agent = s
        .hire_agent(
            &board(),
            NewAgent {
                org_id: org.clone(),
                name: "Ada".into(),
                role: AgentRole::Engineer,
                title: None,
                icon: None,
                reports_to: None,
                capabilities: None,
                provider: "claude".into(),
                account_id: None,
                model: None,
                effort: None,
                instructions: String::new(),
                autonomy: None,
                built_in: false,
            },
        )?
        .agent
        .id;
    let task = s
        .create_task(
            &board(),
            NewTask {
                org_id: org,
                title: title.into(),
                assignee_agent_id: Some(agent.clone()),
                ..Default::default()
            },
        )?
        .task
        .id;
    Ok((s, task, agent))
}

fn request(v: serde_json::Value) -> Result<Request> {
    serde_json::from_value(v).map_err(|e| OrgError::invalid(format!("lab fixture: {e}")))
}

/// Request cards in every state: open question form, confirmation, checkbox
/// confirmation, app and secret requests, answered, rejected, dismissed.
pub fn interaction_lab() -> Result<Vec<LabCase>> {
    let (s, task, agent) = lab_task("Ship the pricing page")?;
    let asker = Actor::Agent(agent.clone());
    let mut cases = Vec::new();
    let add = |label: &str, req: serde_json::Value| -> Result<String> {
        let created = s.create_interaction(
            &asker,
            NewInteraction {
                task_id: task.clone(),
                request: request(req)?,
                continuation: ContinuationPolicy::WakeAssignee,
                resolver_policy: ResolverPolicy::Anyone,
                supersede_on_board_comment: false,
                addressee: None,
                source_run_id: None,
                idempotency_key: Some(label.into()),
            },
        )?;
        Ok(created.interaction.id)
    };
    let question = json!({ "kind": "ask_user_questions", "title": "Before I start", "questions": [
        { "id": "plan", "prompt": "Which plans go on the page?", "mode": "multi", "options": [{ "id": "free", "label": "Free" }, { "id": "pro", "label": "Pro" }, { "id": "team", "label": "Team" }] },
        { "id": "tone", "prompt": "Anything about tone?", "mode": "text", "required": false, "maxLength": 200 }
    ]});
    let ids = [
        ("Open question form", add("q-open", question.clone())?),
        (
            "Confirmation",
            add(
                "c-open",
                json!({ "kind": "request_confirmation", "prompt": "Publish the page to production?", "details": "It replaces the current /pricing.", "acceptLabel": "Publish", "rejectLabel": "Not yet", "rejectRequiresReason": true }),
            )?,
        ),
        (
            "Checkbox confirmation",
            add(
                "cb-open",
                json!({ "kind": "request_checkbox_confirmation", "prompt": "Which changes should ship?", "options": [{ "id": "copy", "label": "New copy" }, { "id": "faq", "label": "FAQ section" }], "defaultSelected": ["copy"] }),
            )?,
        ),
        (
            "App connection request",
            add(
                "app",
                json!({ "kind": "request_confirmation", "prompt": "I need Slack to post the launch note.", "connection": "slack" }),
            )?,
        ),
        (
            "Secret request",
            add(
                "secret",
                json!({ "kind": "request_confirmation", "prompt": "I need a Stripe test key.", "secret": "STRIPE_TEST_KEY" }),
            )?,
        ),
    ];
    let answered = add("q-answered", question)?;
    s.resolve_interaction(
        Resolver::Board("board"),
        &answered,
        &Response::Answer {
            answers: serde_json::from_value(
                json!([{ "questionId": "plan", "optionIds": ["pro"] }]),
            )
            .map_err(|e| OrgError::invalid(e.to_string()))?,
        },
    )?;
    let rejected = add(
        "c-rejected",
        json!({ "kind": "request_confirmation", "prompt": "Delete the old page?" }),
    )?;
    s.resolve_interaction(
        Resolver::Board("board"),
        &rejected,
        &Response::Reject {
            reason: Some("Keep it for a week".into()),
        },
    )?;
    let dismissed = add(
        "dismissed",
        json!({ "kind": "request_confirmation", "prompt": "Rename the repo?" }),
    )?;
    s.dismiss_interaction(&board(), &dismissed)?;
    let all = s.task_interactions(&board(), &task)?;
    let by_id = |id: &str| all.iter().find(|i| i.id == id).cloned();
    for (label, id) in ids.iter().map(|(l, i)| (*l, i.clone())).chain([
        ("Answered", answered),
        ("Rejected with a reason", rejected),
        ("Dismissed", dismissed),
    ]) {
        if let Some(interaction) = by_id(&id) {
            cases.push(LabCase {
                label: label.into(),
                interaction,
            });
        }
    }
    Ok(cases)
}

/// A task thread of `count` comments (up to 2000) alternating Board, agent and
/// Markdown-heavy messages, for timing how the thread renders.
pub fn long_thread(count: usize) -> Result<LabThread> {
    if count == 0 || count > MAX_THREAD {
        return Err(OrgError::invalid(format!(
            "Pick between 1 and {MAX_THREAD} comments"
        )));
    }
    let started = Instant::now();
    let (s, task, agent) = lab_task("Long thread")?;
    for i in 0..count {
        let (who, body) = match i % 3 {
            0 => (board(), format!("Comment {i}: can you check the numbers on the second chart?")),
            1 => (Actor::Agent(agent.clone()), format!("Comment {i}: checked.\n\n| metric | before | after |\n|---|---|---|\n| p50 | 120 ms | 80 ms |\n| p99 | 900 ms | 400 ms |")),
            _ => (Actor::Agent(agent.clone()), format!("Comment {i}:\n\n- first point with `code`\n- second point with **bold**\n\n```rust\nfn main() {{ println!(\"{i}\"); }}\n```")),
        };
        s.add_comment(&who, &task, &body, None)?;
    }
    let comments = s.comments(&task)?;
    Ok(LabThread {
        comments,
        build_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use org_core::interactions::InteractionStatus;

    #[test]
    fn the_lab_has_every_state() {
        let cases = interaction_lab().unwrap();
        assert_eq!(cases.len(), 8);
        let status = |label: &str| {
            cases
                .iter()
                .find(|c| c.label == label)
                .unwrap()
                .interaction
                .status
        };
        assert_eq!(status("Answered"), InteractionStatus::Answered);
        assert_eq!(
            status("Rejected with a reason"),
            InteractionStatus::Rejected
        );
        assert!(cases
            .iter()
            .find(|c| c.label == "Dismissed")
            .unwrap()
            .interaction
            .dismissed_at
            .is_some());
    }

    #[test]
    fn the_long_thread_is_bounded() {
        assert_eq!(long_thread(30).unwrap().comments.len(), 30);
        assert!(long_thread(0).is_err() && long_thread(MAX_THREAD + 1).is_err());
    }
}
