//! `AgentClient` — an `LlmClient` backed by whichever agent CLI is
//! installed on this machine, found through `agent-providers` (the same
//! registry Kite's Agents page uses; `../agent/providers`). Today that is
//! Claude Code; a Codex/Gemini adapter added to the registry works here
//! with no change to this file.
//!
//! The CLI runs as a **plain text generator**, not an agent: the provider's
//! `text_spec` turns tools, MCP servers, user/project settings and saved
//! sessions off, and replaces the CLI's system prompt with ours. It uses
//! the CLI's own sign-in (a subscription login works), so Brain needs no
//! API key.
//!
//! - **One process per call.** Brain already keeps the conversation in
//!   SQLite and sends the history it wants every time, so a CLI session
//!   would only be duplicate state.
//! - **History is flattened into one user message.** The CLIs take user
//!   turns on stdin, not assistant ones, so earlier turns go in as a
//!   tagged transcript and the model is asked to answer the last one.
//! - **Runs in an empty folder** so no project instructions (CLAUDE.md
//!   etc.) get loaded.
//! - Detection is blocking (it runs the user's login shell and
//!   `--version`), so do it once at startup with [`AgentClient::detect`].

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use agent_core::{AgentEvent, UserInput};
use agent_providers::{AgentProvider, CliEnv, TextOptions};
use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::{strip_thinking, ChatMessage, LlmClient, Role};

/// Cheap to clone (the provider is shared), so `brain-runtime` keeps one
/// detected client and derives a per-model copy from it.
#[derive(Clone)]
pub struct AgentClient {
    provider: Arc<dyn AgentProvider>,
    env: CliEnv,
    model: Option<String>,
    effort: Option<String>,
    /// The CLI's per-account config dir (e.g. `CLAUDE_CONFIG_DIR`); `None`
    /// = whoever the CLI is signed in as in a terminal.
    config_dir: Option<PathBuf>,
    cwd: PathBuf,
}

impl AgentClient {
    /// The first installed agent CLI — `preferred` (a provider id like
    /// `"claude"`) first if given, then registry order. `None` if no
    /// supported CLI is installed. Blocking.
    pub fn detect(preferred: Option<&str>) -> Option<Self> {
        let (provider, env) = agent_providers::detect_any(preferred)?;
        Some(Self {
            provider,
            env,
            model: None,
            effort: None,
            config_dir: None,
            cwd: std::env::temp_dir().join("brain-agent"),
        })
    }

    /// Provider id (`"claude"`).
    pub fn provider_id(&self) -> &'static str {
        self.provider.id()
    }

    /// Human name ("Claude Code").
    pub fn provider_name(&self) -> &'static str {
        self.provider.name()
    }

    /// A model the CLI accepts (Claude Code: `haiku`, `sonnet`, `opus`, …).
    pub fn with_model(mut self, model: Option<String>) -> Self {
        self.model = model.filter(|m| !m.is_empty());
        self
    }

    /// The model passed to the CLI, `None` = the CLI's own default.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Models this CLI accepts, newest first, with short notes ("fastest").
    pub fn model_options(&self) -> Vec<agent_core::ModelOption> {
        self.provider.options().models
    }

    pub fn with_effort(mut self, effort: Option<String>) -> Self {
        self.effort = effort.filter(|e| !e.is_empty());
        self
    }

    pub fn with_config_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.config_dir = dir;
        self
    }

    async fn run(
        &self,
        messages: &[ChatMessage],
        on_token: Option<&tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> anyhow::Result<String> {
        let (system, prompt) = split_messages(messages);
        std::fs::create_dir_all(&self.cwd)?;
        let spec = self.provider.text_spec(
            &self.env,
            &TextOptions {
                system,
                model: self.model.clone(),
                effort: self.effort.clone(),
                cwd: self.cwd.clone(),
                config_dir: self.config_dir.clone(),
                label: "brain".into(),
            },
        );
        let name = self.provider.name();

        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("couldn't start {name} ({}): {e}", spec.program))?;

        let mut stdin = child.stdin.take().expect("stdin piped");
        stdin.write_all(self.provider.input_line(&UserInput::plain(prompt), &[]).as_bytes()).await?;
        stdin.shutdown().await?;
        drop(stdin);

        let mut stderr = child.stderr.take().expect("stderr piped");
        let stderr_task = tokio::spawn(async move {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s).await;
            s
        });

        let mut lines = BufReader::new(child.stdout.take().expect("stdout piped")).lines();
        let mut text = String::new();
        let mut result: Option<(bool, Option<String>)> = None;
        while let Some(line) = lines.next_line().await? {
            for event in self.provider.parse_line(&line) {
                match event {
                    AgentEvent::TextDelta { text: piece, .. } => {
                        if let Some(tx) = on_token {
                            let _ = tx.send(piece.clone());
                        }
                        text.push_str(&piece);
                    }
                    // Only sent for a message that wasn't streamed.
                    AgentEvent::AssistantText { text: whole, .. } => {
                        if let Some(tx) = on_token {
                            let _ = tx.send(whole.clone());
                        }
                        text.push_str(&whole);
                    }
                    AgentEvent::Result { is_error, text: final_text, .. } => result = Some((is_error, final_text)),
                    _ => {}
                }
            }
        }

        let status = child.wait().await?;
        let stderr = stderr_task.await.unwrap_or_default();
        match result {
            Some((false, final_text)) => {
                let reply = final_text.filter(|t| !t.is_empty()).unwrap_or(text);
                Ok(strip_thinking(&reply).trim().to_string())
            }
            Some((true, final_text)) => anyhow::bail!("{name} returned an error: {}", final_text.unwrap_or_default()),
            None => anyhow::bail!("{name} exited ({status}) without a result: {}", stderr.trim()),
        }
    }
}

#[async_trait]
impl LlmClient for AgentClient {
    async fn chat(&self, messages: &[ChatMessage]) -> anyhow::Result<String> {
        self.run(messages, None).await
    }

    async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        on_token: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> anyhow::Result<String> {
        self.run(messages, Some(&on_token)).await
    }
}

/// System turns become the system prompt; the rest becomes one prompt.
/// A single user turn is sent as-is; a longer history becomes a tagged
/// transcript with the last user turn called out.
fn split_messages(messages: &[ChatMessage]) -> (String, String) {
    let system = messages
        .iter()
        .filter(|m| m.role == Role::System)
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let turns: Vec<&ChatMessage> = messages.iter().filter(|m| m.role != Role::System).collect();

    let prompt = match turns.as_slice() {
        [] => String::new(),
        [only] if only.role == Role::User => only.content.clone(),
        _ => {
            let mut out = String::from("Conversation so far:\n\n");
            for m in &turns {
                let tag = if m.role == Role::User { "user" } else { "assistant" };
                out.push_str(&format!("<{tag}>\n{}\n</{tag}>\n\n", m.content));
            }
            out.push_str("Write the assistant's next reply to the last user message. Reply with the message text only.");
            out
        }
    };
    (system, prompt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_user_turn_is_sent_verbatim() {
        let (system, prompt) = split_messages(&[ChatMessage::system("be terse"), ChatMessage::user("hi")]);
        assert_eq!(system, "be terse");
        assert_eq!(prompt, "hi");
    }

    #[test]
    fn history_becomes_a_tagged_transcript() {
        let (_, prompt) = split_messages(&[
            ChatMessage::system("s"),
            ChatMessage::user("one"),
            ChatMessage::assistant("two"),
            ChatMessage::user("three"),
        ]);
        assert!(prompt.contains("<user>\none\n</user>"));
        assert!(prompt.contains("<assistant>\ntwo\n</assistant>"));
        assert!(prompt.ends_with("Reply with the message text only."));
    }

    /// Spawns the real CLI; needs one installed and signed in.
    /// `cargo test -p llm -- --ignored`
    #[tokio::test]
    #[ignore]
    async fn live_round_trip_with_detected_agent() {
        let client = AgentClient::detect(None).expect("an agent CLI is installed").with_model(Some("haiku".into()));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let out = client
            .chat_stream(&[ChatMessage::system("Reply with exactly the word: pong"), ChatMessage::user("ping")], tx)
            .await
            .unwrap();
        assert!(out.to_lowercase().contains("pong"), "got {out:?}");
        assert!(rx.try_recv().is_ok(), "streamed at least one token");
    }
}
