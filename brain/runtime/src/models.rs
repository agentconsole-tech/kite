//! Which model Brain uses, and the setting behind it.
//!
//! Brain makes two kinds of call:
//! - **Replies**: what the user reads in chat and the Daily brief.
//! - **Background**: the reminder check, memory consolidation (facts,
//!   habits, goals) and the messages Brain sends on its own (reminders, goal
//!   check-ins). These are short, frequent, and mostly strict JSON, so a
//!   fast model makes chat feel quicker without hurting what the user reads.
//!
//! Each is a model alias the installed agent CLI accepts (Claude Code:
//! `fable`, `opus`, `sonnet`, `haiku`) or the CLI's own default. The choice
//! is saved in a `settings` table in `brain.sqlite3` and takes effect on the
//! next call; nothing restarts. Defaults when nothing is saved: replies use
//! `BRAIN_AGENT_MODEL` if Kite was started with it, else the CLI default;
//! background uses the provider's fastest model (Haiku for Claude Code).

use std::path::Path;
use std::sync::Arc;

use llm::{AgentClient, LlmClient};
use serde::Serialize;
use sqlite::SqliteClient;

use crate::Brain;

const REPLY_KEY: &str = "reply_model";
const QUICK_KEY: &str = "quick_model";

/// `brain.sqlite3`'s `settings` table: one text value per key.
pub(crate) struct SettingsStore {
    client: SqliteClient,
}

impl SettingsStore {
    pub(crate) fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let client = SqliteClient::open(path)?;
        client.lock().execute("CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)", [])?;
        Ok(Self { client })
    }

    /// `None` = never saved; `Some("")` = saved as "the CLI's default".
    fn get(&self, key: &str) -> anyhow::Result<Option<String>> {
        use rusqlite::OptionalExtension;
        Ok(self.client.lock().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    fn set(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.client.lock().execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }
}

/// One model the user can pick.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ModelChoice {
    /// Value sent to the CLI; `""` = the CLI's own default.
    pub id: String,
    pub label: String,
    /// "newest", "fastest", or `None`.
    pub note: Option<String>,
}

/// Brain → Settings, ready to render: what's picked and what can be picked.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ModelSettings {
    /// The agent CLI in use ("Claude Code"); `None` when none is installed
    /// (then `options` holds only the default and nothing can change).
    pub agent: Option<String>,
    /// Model for chat replies and the Daily brief (`""` = CLI default).
    pub reply: String,
    /// Model for the reminder check, memory and messages Brain sends itself.
    pub background: String,
    /// The CLI default first, then the provider's models, newest first.
    pub options: Vec<ModelChoice>,
}

/// The client in use for each kind of call. Swapped whole on a change.
pub(crate) struct Clients {
    pub(crate) reply: Arc<dyn LlmClient>,
    pub(crate) quick: Arc<dyn LlmClient>,
}

/// The fastest model a provider lists (the one noted "fastest"), if any.
fn fastest(base: &AgentClient) -> Option<String> {
    base.model_options().into_iter().find(|m| m.note.as_deref() == Some("fastest")).map(|m| m.id)
}

/// The saved or default model for each kind of call (`""` = CLI default).
pub(crate) fn resolve(settings: &SettingsStore, base: &AgentClient) -> anyhow::Result<(String, String)> {
    let reply = settings.get(REPLY_KEY)?.unwrap_or_else(|| base.model().unwrap_or_default().to_string());
    let quick = settings.get(QUICK_KEY)?.unwrap_or_else(|| fastest(base).unwrap_or_default());
    Ok((reply, quick))
}

/// Clients for a model pair, derived from the detected CLI.
pub(crate) fn clients_for(base: &AgentClient, reply: &str, quick: &str) -> Clients {
    let with = |m: &str| -> Arc<dyn LlmClient> { Arc::new(base.clone().with_model(Some(m.to_string()))) };
    Clients { reply: with(reply), quick: with(quick) }
}

impl Brain {
    /// The client for chat replies and the Daily brief.
    pub(crate) fn reply_llm(&self) -> Arc<dyn LlmClient> {
        self.clients.read().expect("clients lock").reply.clone()
    }

    /// The client for the reminder check, consolidation and proactive messages.
    pub(crate) fn quick_llm(&self) -> Arc<dyn LlmClient> {
        self.clients.read().expect("clients lock").quick.clone()
    }

    /// Brain's model settings with every choice the CLI offers.
    pub fn model_settings(&self) -> anyhow::Result<ModelSettings> {
        let mut options = vec![ModelChoice { id: String::new(), label: format!("{} default", self.agent.unwrap_or("CLI")), note: None }];
        let Some(base) = &self.base else {
            return Ok(ModelSettings { agent: None, reply: String::new(), background: String::new(), options });
        };
        options.extend(base.model_options().into_iter().map(|m| ModelChoice { id: m.id, label: m.label, note: m.note }));
        let (reply, background) = resolve(&self.settings, base)?;
        Ok(ModelSettings { agent: self.agent.map(str::to_string), reply, background, options })
    }

    /// Saves the reply and background models (each an option id, `""` for
    /// the CLI default) and uses them from the next call. Refuses an id the
    /// CLI doesn't list, and any change when no CLI is installed.
    pub fn set_models(&self, reply: &str, background: &str) -> anyhow::Result<ModelSettings> {
        let base = self.base.as_ref().ok_or_else(|| anyhow::anyhow!("no agent CLI is installed, so there's no model to choose"))?;
        let known: Vec<String> = base.model_options().into_iter().map(|m| m.id).collect();
        for (what, id) in [("reply", reply), ("background", background)] {
            if !id.is_empty() && !known.iter().any(|k| k == id) {
                anyhow::bail!("`{id}` isn't a {what} model {} offers", self.agent.unwrap_or("the CLI"));
            }
        }
        self.settings.set(REPLY_KEY, reply)?;
        self.settings.set(QUICK_KEY, background)?;
        *self.clients.write().expect("clients lock") = clients_for(base, reply, background);
        self.model_settings()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_overwrite() {
        let dir = std::env::temp_dir().join(format!("brain-settings-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = SettingsStore::open(dir.join("b.sqlite3")).unwrap();
        assert_eq!(s.get(REPLY_KEY).unwrap(), None);
        s.set(REPLY_KEY, "sonnet").unwrap();
        s.set(REPLY_KEY, "").unwrap();
        assert_eq!(s.get(REPLY_KEY).unwrap().as_deref(), Some(""));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn without_an_agent_cli_only_the_default_is_offered_and_nothing_changes() {
        let dir = std::env::temp_dir().join(format!("brain-models-{}", uuid::Uuid::new_v4()));
        let brain = Brain::open_with(&dir, Box::new(llm::FixedResponseClient::new("x")), None).unwrap();
        let s = brain.model_settings().unwrap();
        assert_eq!((s.agent, s.options.len(), s.reply.as_str()), (None, 1, ""));
        assert!(brain.set_models("haiku", "").is_err());
        std::fs::remove_dir_all(dir).ok();
    }
}
