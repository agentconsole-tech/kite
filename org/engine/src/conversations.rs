//! Talking with an agent (features `agent-chat/history`, `agent-chat/handoff`).
//! Storage and rules are in `org_store::conversations`; this adds what has
//! effects: starting replies, and stopping a run when `/new` replaces it.
//!
//! A message while the agent replies is queued, like any task follow-up, and goes
//! out with the next turn. Replies run under the same policy gate and budgets as
//! task work.

use org_core::conversations::{can_message, is_reset};
use org_core::{Actor, Id, OrgError, Result, Task};
use org_store::conversations::ChatHandoff;

use crate::{Engine, OrgEvent};

impl Engine {
    /// Send a message to an agent, or start a fresh session on `/new`. Opens the
    /// conversation on first use.
    pub async fn chat_send(&self, actor: &Actor, agent_id: &Id, body: &str) -> Result<()> {
        let agent = self.store.agent(agent_id)?;
        can_message(agent.status, &agent.name).map_err(|m| OrgError::conflict(m, None))?;
        if body.trim().is_empty() {
            return Err(OrgError::invalid("Write something first"));
        }
        let chat = self.store.open_conversation(actor, agent_id)?;
        if is_reset(body) {
            // Recorded first, so the stopped turn finds itself superseded.
            for live in self.store.reset_conversation(actor, &chat.id)? {
                self.executor.stop(&live).await;
            }
        } else {
            self.send_message(actor, &chat.id, body)?;
            self.store.conversation_reply_due(&chat.id)?;
            // Beside the turn, never in front of it: the acknowledgement is a nicety.
            if let (Some(me), Ok(handle)) =
                (self.me.upgrade(), tokio::runtime::Handle::try_current())
            {
                let (org, task, agent, text) = (
                    agent.org_id.clone(),
                    chat.id.clone(),
                    agent_id.clone(),
                    body.to_string(),
                );
                handle.spawn(async move {
                    if let Err(e) = me.fast_ack(&org, &task, &agent, &text).await {
                        tracing::warn!(target: "kite::org", "fast response failed: {e}");
                    }
                });
            }
        }
        self.emit(OrgEvent::Task(chat.id));
        self.emit(OrgEvent::Agent(agent_id.clone()));
        self.poke();
        Ok(())
    }

    /// Create a task from a conversation; the agent's reply isn't needed for this.
    pub fn chat_hand_off(
        &self,
        actor: &Actor,
        agent_id: &Id,
        handoff: ChatHandoff,
    ) -> Result<Task> {
        let chat = self
            .store
            .conversation_view(actor, agent_id)?
            .task_id
            .ok_or_else(|| OrgError::invalid("This conversation hasn't started"))?;
        let task = self
            .store
            .hand_off_from_conversation(actor, &chat, handoff)?;
        self.emit(OrgEvent::Task(chat));
        self.emit(OrgEvent::Task(task.id.clone()));
        self.poke();
        Ok(task)
    }
}
