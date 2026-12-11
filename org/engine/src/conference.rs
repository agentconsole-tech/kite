//! The conference room, the parts with effects (`agent-chat/conference-room`).
//! Rules are `org_core::conference`, records
//! `org_store::conference`. A Board message goes to each addressed agent
//! (`@Name`; nobody named = the person's primary agent, else the lead)
//! through that agent's own conversation, and `room_reply` copies the next
//! finished reply of that conversation into the room under the agent's name.
//! Gated by the `experimental.conference-room` flag.

use org_core::conference::{addressed, agent_message, check_message};
use org_core::{Actor, AgentStatus, Id, OrgError, Result};
use org_store::conference::{RoomMessage, RoomView};

use crate::{Engine, OrgEvent};

/// The Conference room flag.
pub const ROOM_FLAG: &str = "experimental.conference-room";

impl Engine {
    /// The room for a company (flag must be on).
    pub fn room(&self, org_id: &Id) -> Result<RoomView> {
        self.store.require_flag(ROOM_FLAG)?;
        self.store.room_view(org_id)
    }

    /// Post a Board message and send it to each addressed agent. Returns the posted message.
    pub async fn room_send(&self, actor: &Actor, org_id: &Id, body: &str) -> Result<RoomMessage> {
        self.store.require_flag(ROOM_FLAG)?;
        if !actor.is_human() {
            return Err(OrgError::forbidden(
                "Only the Board writes in the conference room",
            ));
        }
        let body = check_message(body)?;
        let agents: Vec<(Id, String)> = self
            .store
            .agents(org_id)?
            .into_iter()
            .filter(|a| {
                !matches!(
                    a.status,
                    AgentStatus::Terminated | AgentStatus::PendingApproval
                )
            })
            .map(|a| (a.id, a.name))
            .collect();
        let mut to = addressed(body, &agents);
        if to.is_empty() {
            to.push(match self.store.primary_agent(actor, org_id)? {
                Some(id) => id,
                None => self.lead(org_id)?.id,
            });
        }
        let transcript: Vec<(String, String)> = self
            .store
            .room_view(org_id)?
            .messages
            .into_iter()
            .map(|m| (m.author_name, m.body))
            .collect();
        let posted = self.store.post_room_message(actor, org_id, body)?;
        let text = agent_message(body, &transcript);
        for agent_id in &to {
            // Paused or out-of-budget agents still get it; their reply comes when they can run.
            self.chat_send(actor, agent_id, &text).await?;
            let chat = self.store.open_conversation(actor, agent_id)?;
            self.store.add_room_wait(&posted.id, agent_id, &chat.id)?;
        }
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(posted)
    }

    /// After an agent's conversation turn: if that conversation owes the room a reply, post it there.
    pub(crate) fn room_reply(
        &self,
        task_id: &Id,
        agent_id: &Id,
        reply: Option<&str>,
    ) -> Result<()> {
        let Some(text) = reply.map(str::trim).filter(|t| !t.is_empty()) else {
            return Ok(());
        };
        if let Some(org) = self.store.claim_room_wait(task_id, agent_id)? {
            self.store
                .post_room_message(&Actor::Agent(agent_id.clone()), &org, text)?;
            self.emit(OrgEvent::Org(org));
        }
        Ok(())
    }
}
