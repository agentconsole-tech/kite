//! Warm pool (PLAN 6.d): start a chat's *next* turn process ahead of time
//! so sending skips CLI startup.
//!
//! Turns stay one process each. A warm process is exactly the command the
//! next turn would run (same `--resume`, model, mode, effort, account env,
//! folder), started early and left waiting for its one stdin message.
//! That only works because turns use `--input-format stream-json`, which
//! waits for input; plain-text `-p` exits after 3s (see `claude.rs`).
//!
//! - **Prewarm** when a chat is focused and after each turn ends (the
//!   next turn is likely). Keyed by the full command (program, args, env,
//!   folder): any change (model, account, session) makes the warm process
//!   stale; it's killed and the turn starts cold.
//! - **At most [`MAX_WARM`]**: each is a Node process (~100–200 MB); the
//!   oldest is evicted. Idle ones die after [`WARM_IDLE`] (checked on the
//!   scheduler tick). Off via `AgentSettings::warm_start`.
//! - Supervised like any child, so they die with Kite.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_core::Chat;
use agent_providers::{AgentProvider, TurnOptions};
use agent_supervisor::{ChildHandle, SpawnSpec};

use crate::AgentRuntime;

pub const MAX_WARM: usize = 2;
pub const WARM_IDLE: Duration = Duration::from_secs(10 * 60);

pub(crate) struct Warm {
    pub child: ChildHandle,
    pub key: String,
    pub since: Instant,
}

/// Identity of a turn command. The label is excluded (it holds the title).
pub(crate) fn spec_key(spec: &SpawnSpec) -> String {
    format!(
        "{}\u{1}{}\u{1}{:?}\u{1}{:?}",
        spec.program,
        spec.args.join("\u{2}"),
        spec.env,
        spec.cwd
    )
}

impl AgentRuntime {
    /// The folder a chat's agent runs in (home for the Default project).
    pub(crate) fn chat_cwd(&self, chat: &Chat) -> Result<PathBuf, String> {
        let project = self
            .store
            .get_project(&chat.project_id)
            .map_err(|e| e.to_string())?;
        Ok(project
            .path
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/")))
    }

    /// Everything a turn's command depends on, and the plans folder for
    /// plan detection. Shared by real turns and prewarming so both build
    /// byte-identical commands.
    pub(crate) fn turn_options(
        &self,
        provider: &dyn AgentProvider,
        chat: &Chat,
        attachments: &[String],
    ) -> Result<(TurnOptions, Option<PathBuf>), String> {
        let cwd = self.chat_cwd(chat)?;
        let config_dir = self
            .store
            .get_account(&chat.account_id)
            .ok()
            .and_then(|a| a.config_dir)
            .map(PathBuf::from);
        let plans_dir = provider.plans_dir(config_dir.as_deref());
        let extras = self.chat_extras(&chat.id);
        Ok((
            TurnOptions {
                effort: chat.effort.clone(),
                extra_dirs: provider
                    .attachment_dirs(&cwd, attachments)
                    .into_iter()
                    .chain(extras.add_dirs)
                    .collect(),
                disallowed_tools: extras.disallowed_tools,
                config_dir,
                cwd,
                resume: chat.session_id.clone(),
                model: chat.model.clone(),
                permission_mode: chat.permission_mode,
                label: format!("{} · {}", provider.id(), chat.title),
                mcp_config: extras.mcp_config,
                permission_prompt_tool: extras.permission_prompt_tool,
                settings: extras.settings,
                deny_paths: extras.deny_paths,
            },
            plans_dir,
        ))
    }

    /// Start the chat's next turn process now, if useful. Returns whether a
    /// matching warm process exists afterwards.
    pub async fn prewarm(self: &Arc<Self>, chat_id: &str) -> bool {
        if !self
            .store
            .agent_settings()
            .map(|s| s.warm_start)
            .unwrap_or(true)
        {
            self.clear_warm().await;
            return false;
        }
        if self.busy.lock().unwrap().contains_key(chat_id) {
            return false;
        }
        // Secrets stay in a process only while its run is live.
        if !self.chat_extras(chat_id).env.is_empty() || self.chat_extras(chat_id).remote.is_some() {
            return false;
        }
        let Ok(chat) = self.store.get_chat(chat_id) else {
            return false;
        };
        let Some(provider) = agent_providers::get(&chat.provider) else {
            return false;
        };
        // Only with a CLI already found — prewarming never triggers detection.
        let Some(env) = self.envs.lock().await.get(provider.id()).cloned() else {
            return false;
        };
        let Ok((opts, _)) = self.turn_options(provider.as_ref(), &chat, &[]) else {
            return false;
        };
        let mut spec = provider.turn_spec(&env, &opts);
        spec.label = format!("warm · {}", chat.title);
        let key = spec_key(&spec);

        let mut pool = self.warm.lock().await;
        if let Some(w) = pool.get(chat_id) {
            if w.key == key && w.child.try_exit().is_none() {
                return true;
            }
        }
        if let Some(stale) = pool.remove(chat_id) {
            stale.child.kill().await;
        }
        while pool.len() >= MAX_WARM {
            let oldest = pool
                .iter()
                .min_by_key(|(_, w)| w.since)
                .map(|(id, _)| id.clone());
            match oldest.and_then(|id| pool.remove(&id)) {
                Some(w) => w.child.kill().await,
                None => break,
            }
        }
        match self.supervisor.spawn(spec) {
            Ok(child) => {
                pool.insert(
                    chat_id.to_string(),
                    Warm {
                        child,
                        key,
                        since: Instant::now(),
                    },
                );
                true
            }
            Err(_) => false,
        }
    }

    /// Hand a turn the warm process if it matches `key` exactly; otherwise
    /// kill any stale one and return `None` (cold start).
    pub(crate) async fn take_warm(&self, chat_id: &str, key: &str) -> Option<ChildHandle> {
        let w = self.warm.lock().await.remove(chat_id)?;
        if w.key == key && w.child.try_exit().is_none() {
            self.warm_hits.fetch_add(1, Ordering::Relaxed);
            Some(w.child)
        } else {
            w.child.kill().await;
            None
        }
    }

    /// Kill warm processes idle longer than `max_age` (scheduler tick).
    pub async fn expire_warm(&self, max_age: Duration) {
        let mut pool = self.warm.lock().await;
        let old: Vec<String> = pool
            .iter()
            .filter(|(_, w)| w.since.elapsed() >= max_age)
            .map(|(id, _)| id.clone())
            .collect();
        for id in old {
            if let Some(w) = pool.remove(&id) {
                w.child.kill().await;
            }
        }
    }

    async fn clear_warm(&self) {
        let mut pool = self.warm.lock().await;
        for (_, w) in pool.drain() {
            w.child.kill().await;
        }
    }

    pub async fn warm_count(&self) -> usize {
        self.warm.lock().await.len()
    }

    /// How many turns started from a warm process (for tests / diagnostics).
    pub fn warm_hits(&self) -> u64 {
        self.warm_hits.load(Ordering::Relaxed)
    }
}
