//! [`RuntimeExecutor`](crate::runtime_exec::RuntimeExecutor): the real [`Executor`](crate::ports::Executor), on Kite's agent runtime
//! (`agent-runtime`, Claude Code today). Each task folder is an
//! `agent-store` project, each run talks in a chat there (so the transcript
//! shows up in Tools → Chats), and follow-up runs on the same task reuse
//! its chat to keep the conversation.
//!
//! Permission mode from the agent's autonomy (plan/v2 01-product §1.4),
//! until step 4's policy gate (`--permission-prompt-tool`) replaces it:
//! level 0 (Shadow) runs in plan mode and changes nothing; higher levels may
//! edit files without asking. That's safe here because the folder is the
//! task's own worktree, never the founder's checkout (D7).
//!
//! The app forwards finished turns from its `RuntimeSink` with
//! [`outcome_from_turn`](crate::runtime_exec::outcome_from_turn) → `Engine::turn_finished`.

use std::path::PathBuf;
use std::sync::Arc;

use agent_core::{Block, PermissionMode, Turn, TurnStatus, UserInput};
use agent_runtime::{AgentRuntime, ChatExtras};
use agent_skills::{Skill, SkillScope};
use agent_store::AgentStore;
use async_trait::async_trait;
use org_core::Agent;

use crate::ports::{ChatRequest, Executor, TurnEnd, TurnOutcome};

/// [`Executor`] over `agent-runtime`: each task folder is an agent-store project, each run a chat in it.
pub struct RuntimeExecutor {
    pub runtime: Arc<AgentRuntime>,
    pub store: Arc<AgentStore>,
}

/// The model a run uses: the agent's own pick, else (OpenCode only) DeepSeek
/// Flash from `agent_providers::opencode::default_model`, so an unset agent
/// doesn't fall to the CLI's default, which the plan may not cover.
fn effective_model(agent: &Agent) -> Option<String> {
    agent.model.clone().filter(|m| !m.is_empty()).or_else(|| {
        (agent.provider == agent_providers::opencode::ID)
            .then(|| agent_providers::opencode::default_model(&agent_providers::opencode::options().models))
            .flatten()
    })
}

#[async_trait]
impl Executor for RuntimeExecutor {
    async fn open_chat(&self, req: &ChatRequest) -> Result<String, String> {
        if let Some(chat) = &req.resume_chat {
            if let Ok(existing) = self.store.get_chat(chat) {
                let switched_provider = existing.provider != req.agent.provider;
                if switched_provider {
                    // A harness change keeps the visible history but starts a
                    // fresh session, since a session id belongs to the CLI that
                    // produced it. The new CLI also needs its own account.
                    let account = req
                        .agent
                        .account_id
                        .clone()
                        .unwrap_or_else(|| agent_core::DEFAULT_ACCOUNT_ID.to_string());
                    self.store
                        .switch_chat_provider(chat, &req.agent.provider, &account)
                        .map_err(|e| e.to_string())?;
                }
                // The agent's current setup wins over a chat's saved pick, so
                // editing Harness / Runtime affects existing conversations too.
                let model = effective_model(&req.agent);
                if switched_provider || existing.model != model {
                    self.store
                        .set_chat_model(chat, model.as_deref())
                        .map_err(|e| e.to_string())?;
                }
                if switched_provider || existing.effort != req.agent.effort {
                    self.store
                        .set_chat_effort(chat, req.agent.effort.as_deref())
                        .map_err(|e| e.to_string())?;
                }
                self.apply_tools(chat, req)?;
                return Ok(chat.clone());
            }
        }
        let path = req.workdir.to_string_lossy().to_string();
        let project = match self
            .store
            .list_projects()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|p| p.path.as_deref() == Some(path.as_str()))
        {
            Some(p) => p,
            None => self
                .store
                .add_project(
                    &path,
                    Some(&format!("{} · {}", req.task.identifier, req.agent.name)),
                )
                .map_err(|e| e.to_string())?,
        };
        let chat = self
            .store
            .create_chat(&project.id, &req.agent.provider)
            .map_err(|e| e.to_string())?;
        if let Some(model) = effective_model(&req.agent) {
            self.store
                .set_chat_model(&chat.id, Some(&model))
                .map_err(|e| e.to_string())?;
        }
        if let Some(effort) = &req.agent.effort {
            self.store
                .set_chat_effort(&chat.id, Some(effort))
                .map_err(|e| e.to_string())?;
        }
        if let Some(account) = &req.agent.account_id {
            self.store
                .set_chat_account(&chat.id, account)
                .map_err(|e| e.to_string())?;
        }
        self.apply_tools(&chat.id, req)?;
        Ok(chat.id)
    }

    async fn send(&self, chat_id: &str, prompt: &str) -> Result<(), String> {
        self.runtime
            .send(chat_id, UserInput::plain(prompt))
            .await
            .map(|_| ())
    }

    async fn stop(&self, chat_id: &str) {
        self.runtime.interrupt(chat_id).await;
    }

    async fn release(&self, chat_id: &str) {
        self.runtime.set_chat_extras(chat_id, None);
    }

    fn billing_of(&self, agent: &Agent) -> org_core::budget::Billing {
        let account = agent
            .account_id
            .as_deref()
            .unwrap_or(agent_core::DEFAULT_ACCOUNT_ID);
        match self.store.get_account(account) {
            // A Claude subscription plan says nothing about an OpenCode agent
            // sharing the default account row.
            Ok(a)
                if a.provider == agent.provider
                    && a.plan.as_deref().is_some_and(|p| !p.is_empty()) =>
            {
                org_core::budget::Billing::Subscription
            }
            _ => org_core::budget::Billing::Api,
        }
    }

    fn account_usage(&self, account_id: &str) -> org_core::account_pools::MemberUsage {
        // Cached state only: the account's last sign-in check and the CLI's last rate-limit report.
        let signed_in = self
            .store
            .get_account(account_id)
            .map(|a| a.logged_in)
            .unwrap_or(false);
        let windows: Vec<_> = self
            .store
            .list_quotas()
            .unwrap_or_default()
            .into_iter()
            .filter(|q| q.account_id == account_id)
            .collect();
        let top = windows
            .iter()
            .max_by(|a, b| a.utilization.total_cmp(&b.utilization));
        org_core::account_pools::MemberUsage {
            account_id: account_id.into(),
            signed_in,
            utilization: top.map(|q| q.utilization),
            resets_at: top.map(|q| q.resets_at),
        }
    }

    fn recover_cost(&self, chat_id: &str) -> Option<f64> {
        self.store
            .chat_reported_cost(chat_id)
            .ok()
            .flatten()
            .filter(|c| *c > 0.0)
    }

    fn run_pid(&self, chat_id: &str) -> Option<u32> {
        self.runtime.chat_pid(chat_id)
    }

    fn interrupted_tool(&self, chat_id: &str) -> Option<String> {
        let turn = self.store.list_turns(chat_id).ok()?.pop()?;
        turn.blocks.iter().rev().find_map(|b| match b {
            Block::Tool { name, done: false, .. } => Some(name.clone()),
            _ => None,
        })
    }

    fn chat_provider(&self, chat_id: &str) -> Option<String> {
        self.store.get_chat(chat_id).ok().map(|c| c.provider)
    }

    async fn check_agent(&self, agent: &Agent) -> crate::ports::AgentCheck {
        use crate::ports::{AgentCheck, CheckStep};
        let mut steps = Vec::new();
        let name = agent_providers::get(&agent.provider)
            .map(|p| p.name().to_string())
            .unwrap_or_else(|| agent.provider.clone());
        let status = self.runtime.provider_status(&agent.provider, true).await;
        steps.push(CheckStep {
            label: format!("{name} installed"),
            ok: status.installed,
            detail: if status.installed {
                status.path.unwrap_or_else(|| "Found".into())
            } else {
                status
                    .hint
                    .unwrap_or_else(|| format!("{name} isn't installed"))
            },
        });
        if status.installed {
            let account_id = agent
                .account_id
                .as_deref()
                .unwrap_or(agent_core::DEFAULT_ACCOUNT_ID);
            // A chat can run on the default login of a harness that isn't the
            // account's own provider (an OpenCode agent on the shared default
            // account). Ask the agent's CLI, and only reuse the account's
            // config dir when it belongs to that same provider.
            let (label, config_dir) = match self.store.get_account(account_id).ok() {
                Some(a) if a.provider == agent.provider => {
                    (a.label, a.config_dir.map(std::path::PathBuf::from))
                }
                Some(_) => (format!("{name} default login"), None),
                None => ("Default login".into(), None),
            };
            steps.push(
                match self
                    .runtime
                    .provider_auth(&agent.provider, config_dir.as_deref())
                    .await
                {
                    Ok(a) if a.logged_in => CheckStep {
                        label: "Signed in".into(),
                        ok: true,
                        detail: format!(
                            "{}{}",
                            a.email.unwrap_or_else(|| label.clone()),
                            a.plan.map(|p| format!(" · {p}")).unwrap_or_default()
                        ),
                    },
                    Ok(_) => CheckStep {
                        label: "Signed in".into(),
                        ok: false,
                        detail: format!("{label} isn't signed in; sign in from Settings → Agents"),
                    },
                    Err(e) => CheckStep {
                        label: "Signed in".into(),
                        ok: false,
                        detail: e,
                    },
                },
            );
        }
        if let Some(model) = agent.model.as_deref().filter(|m| !m.is_empty()) {
            let known = agent_providers::get(&agent.provider)
                .map(|p| p.options().models)
                .unwrap_or_default();
            let listed = known.iter().any(|m| m.id == model);
            steps.push(CheckStep {
                label: "Model".into(),
                ok: listed || model.contains('-'),
                detail: if listed || model.contains('-') {
                    model.to_string()
                } else {
                    format!(
                        "`{model}` isn't one of {name}'s models ({})",
                        known
                            .iter()
                            .map(|m| m.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                },
            });
        } else if agent.provider == agent_providers::opencode::ID {
            // No pick: runs use DeepSeek Flash when this machine offers it.
            // OpenCode's own default comes from the CLI's config and can be a
            // model the account can't pay for.
            steps.push(match effective_model(agent) {
                Some(model) => CheckStep {
                    label: "Model".into(),
                    ok: true,
                    detail: format!("{model} (Kite's default for OpenCode)"),
                },
                None => CheckStep {
                    label: "Model".into(),
                    ok: false,
                    detail: "No model picked, and DeepSeek Flash isn't in OpenCode's model list. OpenCode's default isn't always covered by your plan; pick one on the Runtime tab so the first run doesn't fail with \"Insufficient account funds\".".into(),
                },
            });
        }
        AgentCheck {
            ok: steps.iter().all(|s| s.ok),
            steps,
        }
    }

    fn account_skills(&self, agent: &Agent) -> Vec<Skill> {
        let account = agent
            .account_id
            .as_deref()
            .unwrap_or(agent_core::DEFAULT_ACCOUNT_ID);
        agent_skills::list(
            &agent_skills::global_dir(&self.config_dir(account)),
            SkillScope::Global,
        )
    }

    fn other_skill_sources(&self) -> Vec<(String, Vec<Skill>)> {
        let mut out = Vec::new();
        for a in self.store.list_accounts().unwrap_or_default() {
            out.push((
                format!("{} account", a.label),
                agent_skills::list(
                    &agent_skills::global_dir(&self.config_dir(&a.id)),
                    SkillScope::Global,
                ),
            ));
        }
        for p in self.store.list_projects().unwrap_or_default() {
            if let Some(path) = p.path {
                out.push((
                    p.name,
                    agent_skills::list(
                        &agent_skills::project_dir(std::path::Path::new(&path)),
                        SkillScope::Project,
                    ),
                ));
            }
        }
        out
    }

    fn cli_reported_skills(&self, agent: &Agent) -> Vec<String> {
        let account = agent
            .account_id
            .as_deref()
            .unwrap_or(agent_core::DEFAULT_ACCOUNT_ID);
        self.store.cli_commands(account).unwrap_or_default()
    }

    // Each turn is one `claude -p` process whose stdin closes after the
    // prompt, so a message can't join a running turn. Interrupt instead.
    /// Claude Code takes a stream-json message mid-turn (verified on 2.1.319);
    /// the runtime keeps the turn's stdin open until its result.
    fn steer_support(&self) -> Result<(), String> {
        Ok(())
    }

    async fn steer(&self, chat_id: &str, text: &str) -> Result<(), String> {
        self.runtime.steer(chat_id, text).await
    }
}

impl RuntimeExecutor {
    /// An account's CLI config folder: its own, or `~/.claude` for the default login.
    fn config_dir(&self, account_id: &str) -> PathBuf {
        self.store
            .get_account(account_id)
            .ok()
            .and_then(|a| a.config_dir)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_default()
                    .join(".claude")
            })
    }

    /// Permission mode and launch extras for this run. With Kite's gate,
    /// every write and command asks the gate (`Default` = "Ask first");
    /// without it, edits inside the task's own worktree are accepted.
    /// Autonomy 0 (Shadow) always plans only.
    fn apply_tools(&self, chat_id: &str, req: &ChatRequest) -> Result<(), String> {
        let mode = match (req.agent.autonomy, &req.tools) {
            (0, _) => PermissionMode::Plan,
            (_, Some(_)) => PermissionMode::Default,
            (_, None) => PermissionMode::AcceptEdits,
        };
        self.store
            .set_chat_permission_mode(chat_id, mode)
            .map_err(|e| e.to_string())?;
        self.runtime.set_chat_extras(
            chat_id,
            match (
                &req.tools,
                req.env.0.is_empty()
                    && req.skills.add_dirs.is_empty()
                    && req.skills.disallowed_tools.is_empty()
                    && req.remote.is_none()
                    && req.settings.is_none()
                    && req.deny_paths.is_empty(),
            ) {
                (None, true) => None,
                (tools, _) => Some(ChatExtras {
                    add_dirs: req.skills.add_dirs.clone(),
                    disallowed_tools: req.skills.disallowed_tools.clone(),
                    mcp_config: tools.as_ref().map(|t| t.mcp_config.clone()),
                    permission_prompt_tool: tools
                        .as_ref()
                        .map(|t| t.permission_prompt_tool.clone()),
                    env: req
                        .env
                        .0
                        .iter()
                        .map(|(k, v)| (k.clone(), v.expose().to_string()))
                        .collect(),
                    settings: req.settings.clone(),
                    deny_paths: req.deny_paths.clone(),
                    remote: req.remote.as_ref().map(|r| agent_runtime::RemoteExec {
                        program: r.program.clone(),
                        args: r.args.clone(),
                        command: r.command.clone(),
                        path_map: r.path_map.clone(),
                    }),
                }),
            },
        );
        Ok(())
    }
}

/// A finished turn as the engine sees it; `None` while it's still running.
pub fn outcome_from_turn(turn: &Turn, provider: &str) -> Option<TurnOutcome> {
    let end = match turn.status {
        TurnStatus::Running => return None,
        TurnStatus::Done => TurnEnd::Done,
        TurnStatus::Interrupted => TurnEnd::Interrupted,
        TurnStatus::Error => TurnEnd::Error,
    };
    let text: Vec<&str> = turn
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let usage = turn.usage.as_ref();
    Some(TurnOutcome {
        chat_id: turn.chat_id.clone(),
        end,
        provider: provider.to_string(),
        model: turn.model.clone(),
        cost_usd: turn.cost_usd,
        input_tokens: usage.map(|u| u.total_input() as i64).unwrap_or(0),
        output_tokens: usage.map(|u| u.output_tokens as i64).unwrap_or(0),
        error: turn.error.clone(),
        final_text: text
            .last()
            .map(|t| t.to_string())
            .filter(|t| !t.trim().is_empty()),
        unfinished_tool: turn.blocks.iter().rev().find_map(|b| match b {
            Block::Tool {
                name, done: false, ..
            } => Some(name.clone()),
            _ => None,
        }),
    })
}
