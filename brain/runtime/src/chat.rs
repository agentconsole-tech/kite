//! The chat flow: one user message in, a reply out:
//!
//! 1. Reminder ("message me in 2 minutes") → confirmed out loud, turn ends.
//!    Only messages with a time or "remind me" cue are checked
//!    (`pipeline::might_be_reminder`); the rest skip straight to the reply,
//!    so a plain message is one CLI call. The check uses the background model.
//! 2. Normal reply from the agent CLI, streamed token by token when the
//!    caller passes a channel.
//!
//! The reply's system prompt carries the user's active goal titles (and,
//! from the app, an optional org snapshot).
//!
//! Step 1 is an LLM judgment call (`pipeline::detect_reminder`), not a
//! regex. A failed classification falls through to a normal reply rather
//! than failing the whole message. Anything scheduled or repeating belongs
//! to the agent Scheduler, not here.

use llm::ChatMessage;
use memory::{Episode, EpisodeRole, EpisodicStore, ReminderStore};
use serde::Serialize;
use tokio::sync::mpsc::UnboundedSender;

use crate::Brain;

/// Cap on how many recent episodes are sent per reply. Full history stays
/// in SQLite; this bounds the prompt, since each call is a fresh CLI
/// process with no session to reuse.
const MAX_HISTORY_MESSAGES: usize = 20;

const SYSTEM_PROMPT: &str = "You are Brain, a helpful, direct assistant. Always respond in English, \
regardless of the language used in the user message. You have a real background scheduler: if the \
user asks to be reminded or messaged again after a delay, that request is detected and handled \
automatically by a separate step before you ever see it as normal chat - a real timer gets set and \
you message them again on your own once it fires. If you're seeing this as a normal reply, that \
detection either already handled it or the request wasn't about being messaged later at all - \
either way, never tell the user you're incapable of sending a delayed or scheduled message, that's \
false. Just reply naturally to whatever the user actually said.";

/// Added to the system prompt when the app supplied a fresh org snapshot.
const CONTEXT_RULES: &str = "The user's organization lives in Kite. The snapshot below was read \
fresh from the org store just before this message. Use it to answer questions about the org, its \
agents, tasks, budget and Ledger. Quote the exact names and numbers it gives. The Ledger section is \
only the newest rows: if what the user asks about isn't there, say you only see that recent window \
and point them to Audit → Ledger for the full history. Never invent a record the snapshot doesn't \
contain.";

/// What Brain is asked when the user presses Daily brief. The facts are already in the snapshot;
/// this only asks for prose. It is deliberately not saved as a user episode.
const BRIEF_INSTRUCTION: &str = "Write today's brief for the Board from the organization snapshot \
in your system prompt. Keep it short: a one-line headline, then at most five bullets. Lead with \
anything waiting on the Board, then what agents are working on, then spend or failures worth \
noticing. Use only the facts in the snapshot; if nothing is waiting, say so plainly.";

fn system_prompt(context: Option<&str>) -> String {
    match context.map(str::trim).filter(|c| !c.is_empty()) {
        Some(ctx) => format!("{SYSTEM_PROMPT}\n\n{CONTEXT_RULES}\n\n{ctx}"),
        None => SYSTEM_PROMPT.to_string(),
    }
}

/// How many active goal titles go into a reply's system prompt.
const MAX_PROMPT_GOALS: usize = 10;

/// The system prompt for a chat reply: [`system_prompt`] plus, when the user
/// has active goals, their titles, so a reply can connect to what they're
/// working on without the user restating it.
fn reply_prompt(context: Option<&str>, goals: &[String]) -> String {
    let mut prompt = system_prompt(context);
    if !goals.is_empty() {
        prompt.push_str("\n\nThe user's active goals (learned from earlier chats; mention one only when it's relevant):\n");
        for title in goals.iter().take(MAX_PROMPT_GOALS) {
            prompt.push_str(&format!("- {title}\n"));
        }
    }
    prompt
}

/// How a message was answered. Either way the reply is already saved in
/// the thread when this returns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "text", rename_all = "lowercase")]
pub enum Reply {
    /// A canned confirmation (a reminder) that
    /// arrived whole — nothing was streamed.
    Final(String),
    /// A generated reply; its fragments went down the token channel.
    Done,
}

impl Brain {
    /// Handles one user message end to end. With `on_token`, the normal
    /// reply's raw fragments (`<think>` blocks included) are sent as they
    /// arrive; the saved reply has them stripped.
    pub async fn send(&self, content: &str, on_token: Option<UnboundedSender<String>>) -> anyhow::Result<Reply> {
        self.send_with_context(content, None, on_token).await
    }

    /// Like [`Brain::send`], with a fresh organization snapshot supplied by the app. The snapshot
    /// goes into the system prompt so questions about the org, its agents, tasks, budget and Ledger
    /// are answered from current records instead of a guess. `brain-runtime` doesn't depend on the
    /// org crates; the app builds the text (`org-engine::assistant`) and passes it in here.
    pub async fn send_with_context(
        &self,
        content: &str,
        context: Option<&str>,
        on_token: Option<UnboundedSender<String>>,
    ) -> anyhow::Result<Reply> {
        let content = content.trim();
        if content.is_empty() {
            anyhow::bail!("content must not be empty");
        }

        self.store.append(Episode::new(EpisodeRole::User, content)).await?;

        // Most messages carry no time or "remind me" cue at all; skipping the
        // check for them saves a whole CLI call. Anything with a cue still asks the model.
        let intent = if pipeline::might_be_reminder(content) {
            pipeline::detect_reminder(self.quick_llm().as_ref(), content).await
        } else {
            Ok(None)
        };
        match intent {
            Ok(Some(reminder)) => {
                let when = reminder.fire_at.with_timezone(&chrono::Local).format("%-I:%M %p");
                let confirmation = format!("Got it — I'll message you about \"{}\" around {when}.", reminder.message);
                self.reminders.insert(reminder).await?;
                self.store.append(Episode::new(EpisodeRole::Assistant, confirmation.clone())).await?;
                return Ok(Reply::Final(confirmation));
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("reminder intent check failed, falling back to a normal reply: {e:#}"),
        }

        let history = self.store.all().await?;
        let goals = self.active_goal_titles().await.unwrap_or_else(|e| {
            tracing::warn!("couldn't read goals for the prompt: {e:#}");
            Vec::new()
        });
        // The seam between `memory` and `llm` for the live chat path.
        let mut chat_messages = vec![ChatMessage::system(reply_prompt(context, &goals))];
        let recent_history = history.len().saturating_sub(MAX_HISTORY_MESSAGES);
        chat_messages.extend(history[recent_history..].iter().map(episode_to_chat_message));

        let llm = self.reply_llm();
        let reply = match on_token {
            Some(tx) => llm.chat_stream(&chat_messages, tx).await,
            None => llm.chat(&chat_messages).await,
        }
        .map_err(|e| anyhow::anyhow!("Brain's agent call failed: {e:#}"))?;

        self.store.append(Episode::new(EpisodeRole::Assistant, reply)).await?;
        Ok(Reply::Done)
    }

    /// Writes the daily brief from an app-supplied org snapshot. Only the assistant's reply is
    /// saved: pressing Daily brief is a request for a summary, not a chat turn, so the thread stays
    /// free of a fake "give me my brief" user message.
    pub async fn daily_brief(&self, context: &str, on_token: Option<UnboundedSender<String>>) -> anyhow::Result<Reply> {
        if context.trim().is_empty() {
            anyhow::bail!("a daily brief needs an organization snapshot");
        }
        let chat_messages = vec![ChatMessage::system(system_prompt(Some(context))), ChatMessage::user(BRIEF_INSTRUCTION)];
        let llm = self.reply_llm();
        let reply = match on_token {
            Some(tx) => llm.chat_stream(&chat_messages, tx).await,
            None => llm.chat(&chat_messages).await,
        }
        .map_err(|e| anyhow::anyhow!("Brain's agent call failed: {e:#}"))?;
        self.store.append(Episode::new(EpisodeRole::Assistant, reply)).await?;
        Ok(Reply::Done)
    }
}

fn episode_to_chat_message(episode: &Episode) -> ChatMessage {
    match episode.role {
        EpisodeRole::User => ChatMessage::user(episode.content.clone()),
        EpisodeRole::Assistant => ChatMessage::assistant(episode.content.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm::FixedResponseClient;

    fn brain(reply: &str) -> (std::sync::Arc<Brain>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("brain-runtime-test-{}", uuid::Uuid::new_v4()));
        let brain = Brain::open_with(&dir, Box::new(FixedResponseClient::new(reply)), Some("Fake")).unwrap();
        (brain, dir)
    }

    #[tokio::test]
    async fn a_plain_message_gets_a_saved_generated_reply() {
        // Not JSON, so every intent check fails to parse and falls through.
        let (brain, dir) = brain("Hello there");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(brain.send("hi", Some(tx)).await.unwrap(), Reply::Done);
        assert_eq!(rx.recv().await.as_deref(), Some("Hello there"));
        let thread = brain.messages().await.unwrap();
        assert_eq!(thread.iter().map(|e| e.content.as_str()).collect::<Vec<_>>(), ["hi", "Hello there"]);
        std::fs::remove_dir_all(dir).ok();
    }

    /// Counts calls, so the number of CLI processes a message costs is provable.
    struct Counting(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    #[async_trait::async_trait]
    impl llm::LlmClient for Counting {
        async fn chat(&self, _messages: &[ChatMessage]) -> anyhow::Result<String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok("ok".into())
        }
    }

    #[tokio::test]
    async fn a_plain_message_costs_one_call_and_a_reminder_cue_still_gets_checked() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dir = std::env::temp_dir().join(format!("brain-runtime-count-{}", uuid::Uuid::new_v4()));
        let brain = Brain::open_with(&dir, Box::new(Counting(calls.clone())), Some("Fake")).unwrap();
        brain.send("Give this paragraph a sharper edit", None).await.unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "no reminder check for a plain message");
        brain.send("message me in 2 minutes", None).await.unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3, "check + reply when there's a cue");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn an_empty_message_is_rejected_and_nothing_is_saved() {
        let (brain, dir) = brain("unused");
        assert!(brain.send("   ", None).await.is_err());
        assert!(brain.messages().await.unwrap().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reply_serializes_as_a_tagged_union_for_the_ui() {
        assert_eq!(serde_json::to_value(Reply::Final("hi".into())).unwrap(), serde_json::json!({ "kind": "final", "text": "hi" }));
        assert_eq!(serde_json::to_value(Reply::Done).unwrap(), serde_json::json!({ "kind": "done" }));
    }

    #[test]
    fn organization_context_goes_into_the_system_prompt() {
        let prompt = system_prompt(Some("## Live organization snapshot\nOrganization: Acme"));
        assert!(prompt.starts_with(SYSTEM_PROMPT));
        assert!(prompt.contains("Organization: Acme"));
        assert!(prompt.contains("newest rows"), "the model is told the Ledger is a recent window");
        assert_eq!(system_prompt(None), SYSTEM_PROMPT);
        assert_eq!(system_prompt(Some("   ")), SYSTEM_PROMPT);
    }

    #[test]
    fn active_goals_are_listed_in_the_reply_prompt() {
        assert_eq!(reply_prompt(None, &[]), SYSTEM_PROMPT);
        let prompt = reply_prompt(None, &["Ship the beta".to_string()]);
        assert!(prompt.starts_with(SYSTEM_PROMPT));
        assert!(prompt.ends_with("- Ship the beta\n"), "{prompt}");
    }

    #[tokio::test]
    async fn daily_brief_saves_only_the_assistants_reply() {
        let (brain, dir) = brain("Today: nothing is waiting.");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        assert_eq!(brain.daily_brief("## Live organization snapshot\nOrganization: Acme", Some(tx)).await.unwrap(), Reply::Done);
        assert_eq!(rx.recv().await.as_deref(), Some("Today: nothing is waiting."));
        let thread = brain.messages().await.unwrap();
        assert_eq!(thread.len(), 1, "no fake user message is saved");
        assert_eq!(thread[0].role, EpisodeRole::Assistant);
        assert_eq!(thread[0].content, "Today: nothing is waiting.");
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn daily_brief_needs_a_snapshot() {
        let (brain, dir) = brain("unused");
        assert!(brain.daily_brief("  ", None).await.is_err());
        assert!(brain.messages().await.unwrap().is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    /// Real agent CLI end to end: intent checks + streamed reply.
    /// `cargo test -p brain-runtime -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn live_send_with_detected_agent() {
        let dir = std::env::temp_dir().join(format!("brain-runtime-live-{}", uuid::Uuid::new_v4()));
        let llm = llm::AgentClient::detect(None).expect("an agent CLI is installed").with_model(Some("haiku".into()));
        let brain = Brain::open(&dir, Some(llm)).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let reply = brain.send("Say hello in exactly three words.", Some(tx)).await.unwrap();
        assert_eq!(reply, Reply::Done);
        assert!(rx.try_recv().is_ok(), "streamed at least one token");
        let thread = brain.messages().await.unwrap();
        assert_eq!(thread.len(), 2, "{thread:?}");
        assert!(!thread[1].content.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
