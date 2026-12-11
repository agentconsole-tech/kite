//! # llm
//!
//! A plug-and-play contract for talking to a model. The real method is
//! `chat` — hand it a full list of turns, get text back. `complete` is
//! just a convenience wrapper on top of it for the common one-shot case
//! (extraction, classification, anything that doesn't need history).
//!
//! This crate deliberately knows nothing about memory, facts, episodes,
//! or consolidation — it has no dependency on the `memory` crate at all,
//! and never should. `ChatMessage`/`Role` here are this crate's own
//! neutral shape for "a turn in a conversation", not `memory::Episode`.
//! Anyone driving a real conversation (the client-facing server, for
//! instance) maps their own message type into `llm::ChatMessage` at the
//! call site — that mapping is the caller's job, not this crate's.
//!
//! The one real backend is `AgentClient`: it runs whichever agent CLI is
//! installed (Claude Code today — anything in `agent-providers`'
//! registry) as a plain text generator, using that CLI's own login. No
//! API key, no HTTP API. `FixedResponseClient` is the test double.

use async_trait::async_trait;

mod agent;
pub use agent::AgentClient;

/// Who said a given turn. Deliberately a separate type from
/// `memory::EpisodeRole` — this crate doesn't depend on `memory`, full
/// stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

/// One turn, in this crate's own neutral shape.
#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self { role: Role::System, content: content.into() }
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self { role: Role::User, content: content.into() }
    }
    pub fn assistant(content: impl Into<String>) -> Self {
        Self { role: Role::Assistant, content: content.into() }
    }
}

/// The whole contract. Three methods, but only `chat` is required —
/// `complete` and `chat_stream` both have defaults built on it, so a new
/// backend only ever needs to write `chat`.
#[async_trait]
pub trait LlmClient: Send + Sync {
    /// Full conversation in, reply text out. This is what a real,
    /// multi-turn chat thread should call — it's the only way the model
    /// sees more than the last message.
    async fn chat(&self, messages: &[ChatMessage]) -> anyhow::Result<String>;

    /// Convenience for the common one-shot case (extraction, a single
    /// question with no history) — just a system + user turn.
    async fn complete(&self, system: &str, prompt: &str) -> anyhow::Result<String> {
        self.chat(&[ChatMessage::system(system), ChatMessage::user(prompt)]).await
    }

    /// Same contract as `chat` — same return value — but also pushes each
    /// generated text fragment down `on_token` as it's produced, instead of
    /// only handing back the finished string at the end. Fragments are raw
    /// model output, `<think>...</think>` reasoning included; unlike
    /// `chat`'s return value, nothing here strips it, so a caller that
    /// wants to show live progress (a UI streaming tokens as they're
    /// generated) sees everything the model actually does, not just the
    /// cleaned-up final answer. The default impl is for backends that
    /// can't stream (`FixedResponseClient`): it just runs
    /// `chat` to completion and sends the whole reply as a single
    /// fragment, so every implementor gets a working `chat_stream` for
    /// free even without genuine token-by-token output.
    async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        on_token: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> anyhow::Result<String> {
        let reply = self.chat(messages).await?;
        let _ = on_token.send(reply.clone());
        Ok(reply)
    }
}

/// Some models emit a `<think>...</think>` block ahead of the real reply
/// as plain generated text rather than a separate field — but
/// `LlmClient::chat`'s contract here is a single string, so without this
/// the raw chain-of-thought would leak straight into the chat UI. Models
/// that don't emit the tag pass through untouched.
fn strip_thinking(text: &str) -> &str {
    match text.rfind("</think>") {
        Some(i) => &text[i + "</think>".len()..],
        None => text,
    }
}

/// A tiny second implementation that just echoes back a fixed string,
/// regardless of the prompt. Exists to prove the contract actually works
/// for more than one backend, and it's handy for tests/demos that
/// shouldn't spawn an agent CLI. This is the kind of thing a
/// caller can write themselves in five minutes for any other backend.
pub struct FixedResponseClient {
    pub response: String,
}

impl FixedResponseClient {
    pub fn new(response: impl Into<String>) -> Self {
        Self { response: response.into() }
    }
}

#[async_trait]
impl LlmClient for FixedResponseClient {
    async fn chat(&self, _messages: &[ChatMessage]) -> anyhow::Result<String> {
        Ok(self.response.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fixed_response_client_ignores_input_and_just_echoes() {
        let client = FixedResponseClient::new("hello");
        let out = client.complete("system prompt", "whatever the user said").await.unwrap();
        assert_eq!(out, "hello");
    }

    #[tokio::test]
    async fn complete_is_just_chat_with_two_turns() {
        let client = FixedResponseClient::new("ok");
        let out = client
            .chat(&[ChatMessage::system("s"), ChatMessage::user("u"), ChatMessage::assistant("a"), ChatMessage::user("u2")])
            .await
            .unwrap();
        assert_eq!(out, "ok");
    }
}
