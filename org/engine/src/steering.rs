//! Board follow-ups while an agent works (`steering/{queue, edit-order-discard,
//! steer, interrupt}`). The queue itself lives in
//! `org_store::steering`; this adds what needs the executor:
//!
//! - [`Engine::send_message`]: with a live run on the task the message is
//!   queued for the next run's prompt; otherwise it's a comment now, and an
//!   `in_review` task, or one the agent left `blocked` waiting for the Board
//!   (no blocker, delegated child or plan still holding it), is sent back to
//!   `in_progress` so the agent acts on it.
//! - [`Engine::steer_message`]: one queued message into the live turn, only
//!   when the executor supports it (`Executor::steer_support`); the
//!   provider's refusal is returned and the message stays queued.
//! - [`Engine::interrupt_task`]: stop the live turn. The task stays in
//!   progress, so the next run starts right away in the same chat and
//!   carries the queue (claimed once, so nothing is sent twice).

use org_core::{Actor, Comment, Id, OrgError, Result, RunStatus, TaskStatus};
use org_store::steering::{QueuedMessage, TaskQueue};
use serde::Serialize;

use crate::{Engine, OrgEvent};

/// What sending did.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    /// Queued behind the live run.
    pub queued: Option<QueuedMessage>,
    /// Posted now (nothing was running).
    pub comment: Option<Comment>,
}

fn board_only(actor: &Actor) -> Result<()> {
    if !actor.is_human() {
        return Err(OrgError::forbidden("Only the Board can do this"));
    }
    Ok(())
}

impl Engine {
    /// The task's queue, why it waits, and whether steer and interrupt are available.
    pub fn task_queue(&self, task_id: &Id) -> Result<TaskQueue> {
        let mut q = self.store.task_queue(task_id)?;
        match (&q.live_run_id, self.executor.steer_support()) {
            (Some(_), Ok(())) => q.can_steer = true,
            (Some(_), Err(why)) => q.steer_unavailable = Some(why),
            (None, _) => q.steer_unavailable = Some("Nothing is running on this task".into()),
        }
        Ok(q)
    }

    /// Send a Board message: queued while a run is live, otherwise posted now.
    /// Posted on an assigned task that is in review, done (reopened to todo)
    /// or blocked only on the Board, it sends the task back to its agent.
    pub fn send_message(&self, actor: &Actor, task_id: &Id, body: &str) -> Result<Sent> {
        board_only(actor)?;
        let sent = if self.store.task_queue(task_id)?.live_run_id.is_some() {
            Sent {
                queued: Some(self.store.queue_message(actor, task_id, body)?),
                comment: None,
            }
        } else {
            let task = self.store.task(task_id)?;
            let c = self.store.add_comment(actor, task_id, body, None)?;
            // A note on finished work is a send-back: reopen it so the
            // assigned agent reads the note and acts on it.
            if task.status == TaskStatus::InReview && task.assignee_agent_id.is_some() {
                self.store
                    .transition_task(actor, task_id, TaskStatus::InProgress, None)?;
            } else if task.status == TaskStatus::Done && task.assignee_agent_id.is_some() {
                // A follow-up on done work ("did you remove the old code?") is
                // for the agent: reopen it (the Board's Reopen, done → todo) so
                // it answers. A new run gets a fresh worktree from the merged
                // branch; if it changes nothing, the result is "No code changes".
                self.store
                    .add_comment(&Actor::System, task_id, "Reopened by your message.", None)?;
                self.store
                    .transition_task(actor, task_id, TaskStatus::Todo, None)?;
            } else if self.reply_unblocks(&task)? {
                // The agent stopped on `BLOCKED:` and waits for the Board;
                // this message is the answer, so it goes back to work.
                self.store
                    .transition_task(actor, task_id, TaskStatus::InProgress, None)?;
            }
            self.poke();
            Sent {
                queued: None,
                comment: Some(c),
            }
        };
        self.emit(OrgEvent::Task(task_id.clone()));
        Ok(sent)
    }

    /// A blocked, assigned task that a Board message should wake: it's still
    /// blocked after the comment (which may already have answered a request),
    /// and nothing else holds it: no unfinished blocker, no delegated child
    /// still being worked on, no plan waiting for the Board.
    fn reply_unblocks(&self, before: &org_core::Task) -> Result<bool> {
        let Some(agent_id) = before.assignee_agent_id.as_deref() else {
            return Ok(false);
        };
        let task = self.store.task(&before.id)?;
        if task.status != TaskStatus::Blocked {
            return Ok(false);
        }
        Ok(self.store.open_blockers(&task.id)?.is_empty()
            && self.open_delegated_children(&task, agent_id)?.is_empty()
            && self.store.open_plan(&task.id)?.is_none())
    }

    /// Edit a queued message (refused once a run has it, or on a stale revision).
    pub fn edit_message(
        &self,
        actor: &Actor,
        id: &Id,
        body: &str,
        expected_revision: Option<i64>,
    ) -> Result<QueuedMessage> {
        let m = self
            .store
            .edit_message(actor, id, body, expected_revision)?;
        self.emit(OrgEvent::Task(m.task_id.clone()));
        Ok(m)
    }

    /// Discard a queued message.
    pub fn discard_message(
        &self,
        actor: &Actor,
        id: &Id,
        expected_revision: Option<i64>,
    ) -> Result<QueuedMessage> {
        let m = self.store.discard_message(actor, id, expected_revision)?;
        self.emit(OrgEvent::Task(m.task_id.clone()));
        Ok(m)
    }

    /// Reorder the task's queued messages; `ids` must be all of them.
    pub fn reorder_messages(
        &self,
        actor: &Actor,
        task_id: &Id,
        ids: &[Id],
    ) -> Result<Vec<QueuedMessage>> {
        let out = self.store.reorder_messages(actor, task_id, ids)?;
        self.emit(OrgEvent::Task(task_id.clone()));
        Ok(out)
    }

    /// Send one queued message into the live turn now.
    pub async fn steer_message(
        &self,
        actor: &Actor,
        id: &Id,
        expected_revision: Option<i64>,
    ) -> Result<QueuedMessage> {
        board_only(actor)?;
        let m = self.store.check_queued(id, expected_revision)?;
        let run_id = self
            .store
            .task_queue(&m.task_id)?
            .live_run_id
            .ok_or_else(|| {
                OrgError::invalid(
                    "Nothing is running on this task; the message goes with the next run",
                )
            })?;
        self.executor.steer_support().map_err(OrgError::invalid)?;
        let chat =
            self.store.run(&run_id)?.chat_id.ok_or_else(|| {
                OrgError::invalid("The run is still starting; try again in a moment")
            })?;
        self.executor
            .steer(&chat, &m.body)
            .await
            .map_err(|e| OrgError::invalid(format!("The agent didn't take the message: {e}")))?;
        let sent = self.store.mark_steered(id, &run_id)?;
        self.emit(OrgEvent::Task(m.task_id.clone()));
        Ok(sent)
    }

    /// Stop the task's live turn so queued messages go out now. The agent
    /// isn't paused; its next run continues the same chat.
    pub async fn interrupt_task(&self, actor: &Actor, task_id: &Id) -> Result<()> {
        board_only(actor)?;
        let run_id = self
            .store
            .task_queue(task_id)?
            .live_run_id
            .ok_or_else(|| OrgError::invalid("Nothing is running on this task"))?;
        let run = self.store.run(&run_id)?;
        self.store.add_comment(
            &Actor::System,
            task_id,
            "The Board interrupted this turn.",
            Some(&run_id),
        )?;
        match &run.chat_id {
            Some(chat) => self.executor.stop(chat).await,
            None => {
                // Queued but not started: nothing to kill.
                self.store.finish_run(
                    &run_id,
                    RunStatus::Cancelled,
                    Some("Interrupted by the Board before it started"),
                )?;
                self.poke();
            }
        }
        self.emit(OrgEvent::Task(task_id.clone()));
        self.emit(OrgEvent::Run(run_id));
        Ok(())
    }
}
