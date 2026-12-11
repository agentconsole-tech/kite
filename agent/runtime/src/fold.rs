//! Folding a provider's [`AgentEvent`] stream into a render-ready [`Turn`].
//!
//! Pure and synchronous, so it's tested against the recorded fixtures
//! without spawning anything. This is where "Rust computes" happens for
//! the chat view: deltas are routed to their block, tool calls are paired
//! with their results and given human labels ([`summarize_tool`]), and the
//! final status is decided from how the process ended.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use agent_core::{AgentEvent, Block, BlockKind, PlanProposal, Turn, TurnStatus};
use agent_supervisor::ExitReason;
use chrono::Utc;
use serde_json::Value;

/// Accumulates one turn.
pub struct TurnBuilder {
    turn: Turn,
    cwd: PathBuf,
    /// Provider block key → index in `turn.blocks`.
    by_key: HashMap<String, usize>,
    /// Tool call id → index in `turn.blocks`.
    by_tool: HashMap<String, usize>,
    /// API message ids that streamed deltas (so their complete
    /// `AssistantText` copies are skipped).
    streamed_messages: HashSet<String>,
    saw_result: bool,
    result_error: Option<String>,
    /// Where plan mode writes plans for this turn's account.
    plans_dir: Option<PathBuf>,
    /// A plan file written/edited this turn, and the Write's content.
    plan_path: Option<String>,
    plan_written: Option<String>,
}

/// What an [`TurnBuilder::apply`] call changed, for the runner.
#[derive(Debug, Default, PartialEq)]
pub struct Applied {
    /// The turn's visible content changed (worth re-rendering).
    pub changed: bool,
    /// The provider announced its session id.
    pub session_id: Option<String>,
}

impl TurnBuilder {
    pub fn new(turn: Turn, cwd: PathBuf) -> Self {
        TurnBuilder {
            turn,
            cwd,
            by_key: HashMap::new(),
            by_tool: HashMap::new(),
            streamed_messages: HashSet::new(),
            saw_result: false,
            result_error: None,
            plans_dir: None,
            plan_path: None,
            plan_written: None,
        }
    }

    /// Recognize writes into this folder as plan proposals (plan mode).
    pub fn with_plans_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.plans_dir = dir;
        self
    }

    /// A Write/Edit into the plans folder is the plan (see `PlanProposal`).
    fn note_plan(&mut self, name: &str, input: &Value) {
        let Some(dir) = &self.plans_dir else { return };
        if !matches!(name, "Write" | "Edit" | "MultiEdit") {
            return;
        }
        let Some(path) = input.get("file_path").and_then(Value::as_str) else {
            return;
        };
        if Path::new(path).starts_with(dir) && path.ends_with(".md") {
            self.plan_path = Some(path.to_string());
            if let Some(content) = input.get("content").and_then(Value::as_str) {
                self.plan_written = Some(content.to_string());
            }
        }
    }

    /// Record which memories were given to the agent (shown as "why recalled").
    pub fn set_recalled(&mut self, recalled: Vec<agent_core::RecalledMemory>) {
        self.turn.recalled = recalled;
    }

    /// Current snapshot (for streaming updates).
    pub fn turn(&self) -> &Turn {
        &self.turn
    }

    pub fn apply(&mut self, event: AgentEvent) -> Applied {
        let mut applied = Applied::default();
        match event {
            AgentEvent::Session {
                session_id, model, ..
            } => {
                if model.is_some() {
                    self.turn.model = model;
                }
                applied.session_id = Some(session_id);
            }
            AgentEvent::BlockStart { key, kind } => {
                if let Some(msg) = key.split(':').next() {
                    self.streamed_messages.insert(msg.to_string());
                }
                let block = match kind {
                    BlockKind::Text => Block::Text {
                        text: String::new(),
                    },
                    BlockKind::Thinking => Block::Thinking { est_tokens: 0 },
                    BlockKind::Tool { id, name } => {
                        if self.by_tool.contains_key(&id) {
                            return applied;
                        }
                        let block = tool_block(&id, &name, &Value::Null, &self.cwd);
                        self.by_tool.insert(id, self.turn.blocks.len());
                        block
                    }
                };
                self.by_key.insert(key, self.turn.blocks.len());
                self.turn.blocks.push(block);
                applied.changed = true;
            }
            AgentEvent::TextDelta { key, text } => {
                let i = match self.by_key.get(&key) {
                    Some(&i) => i,
                    // Missed the start (shouldn't happen): open a block.
                    None => {
                        self.turn.blocks.push(Block::Text {
                            text: String::new(),
                        });
                        self.by_key.insert(key, self.turn.blocks.len() - 1);
                        self.turn.blocks.len() - 1
                    }
                };
                if let Block::Text { text: t } = &mut self.turn.blocks[i] {
                    t.push_str(&text);
                    applied.changed = !text.is_empty();
                }
            }
            AgentEvent::ThinkingDelta { key, est_tokens } => {
                if let Some(Block::Thinking { est_tokens: e }) =
                    self.by_key.get(&key).map(|&i| &mut self.turn.blocks[i])
                {
                    if est_tokens > *e {
                        *e = est_tokens;
                        applied.changed = true;
                    }
                }
            }
            AgentEvent::ToolInput { id, name, input } => {
                self.note_plan(&name, &input);
                let updated = tool_block(&id, &name, &input, &self.cwd);
                match self.by_tool.get(&id) {
                    Some(&i) => {
                        if let (
                            Block::Tool {
                                summary, detail, ..
                            },
                            Block::Tool {
                                summary: s,
                                detail: d,
                                ..
                            },
                        ) = (&mut self.turn.blocks[i], updated)
                        {
                            *summary = s;
                            *detail = d;
                        }
                    }
                    None => {
                        self.by_tool.insert(id, self.turn.blocks.len());
                        self.turn.blocks.push(updated);
                    }
                }
                applied.changed = true;
            }
            AgentEvent::ToolResult {
                id,
                output,
                is_error,
            } => {
                if let Some(Block::Tool {
                    output: o,
                    is_error: e,
                    done,
                    ..
                }) = self.by_tool.get(&id).map(|&i| &mut self.turn.blocks[i])
                {
                    *o = (!output.is_empty()).then_some(output);
                    *e = is_error;
                    *done = true;
                    applied.changed = true;
                }
            }
            AgentEvent::AssistantText { message_id, text } => {
                if !self.streamed_messages.contains(&message_id) && !text.is_empty() {
                    self.turn.blocks.push(Block::Text { text });
                    applied.changed = true;
                }
            }
            AgentEvent::RateLimit { .. } => {} // recorded by Phase 4's usage service
            AgentEvent::Result {
                is_error,
                text,
                duration_ms,
                usage,
                cost_usd,
                model,
                context_window,
                denied_tools,
                session_id,
            } => {
                self.saw_result = true;
                let has_text = self
                    .turn
                    .blocks
                    .iter()
                    .any(|b| matches!(b, Block::Text { text } if !text.is_empty()));
                if is_error {
                    self.result_error =
                        Some(text.unwrap_or_else(|| "The agent reported an error".into()));
                } else if !has_text {
                    if let Some(t) = text.filter(|t| !t.is_empty()) {
                        self.turn.blocks.push(Block::Text { text: t });
                    }
                }
                self.turn.duration_ms = duration_ms;
                self.turn.usage = usage;
                self.turn.cost_usd = cost_usd;
                self.turn.model = model.or(self.turn.model.take());
                self.turn.context_window = context_window;
                self.turn.denied_tools = denied_tools;
                applied.session_id = session_id;
                applied.changed = true;
            }
        }
        applied
    }

    /// Close the turn given how the process ended. `stderr_tail` is shown
    /// when the CLI died without a result.
    pub fn finish(mut self, exit: ExitReason, stderr_tail: &str) -> Turn {
        let now = Utc::now();
        self.turn.ended_at = Some(now);
        // The file on disk is authoritative (later Edits refine it); fall
        // back to what the Write sent if it can't be read.
        if let Some(path) = self.plan_path.take() {
            let markdown = std::fs::read_to_string(&path)
                .ok()
                .or(self.plan_written.take())
                .unwrap_or_default();
            if !markdown.trim().is_empty() {
                self.turn.plan = Some(PlanProposal { path, markdown });
            }
        }
        if self.turn.duration_ms.is_none() {
            self.turn.duration_ms =
                Some((now - self.turn.started_at).num_milliseconds().max(0) as u64);
        }
        (self.turn.status, self.turn.error) = match (exit, self.saw_result, self.result_error) {
            (ExitReason::Stopped, _, _) => (TurnStatus::Interrupted, None),
            (_, true, None) => (TurnStatus::Done, None),
            (_, true, Some(err)) => (TurnStatus::Error, Some(err)),
            (exit, false, _) => {
                let how = match exit {
                    ExitReason::Exited { code } => format!("exited with code {code}"),
                    ExitReason::Signaled { signal } => format!("was killed (signal {signal})"),
                    ExitReason::Stopped => unreachable!(),
                };
                let tail = stderr_tail.trim();
                let msg = if tail.is_empty() {
                    format!("The agent CLI {how} before finishing.")
                } else {
                    format!("The agent CLI {how} before finishing:\n{tail}")
                };
                (TurnStatus::Error, Some(msg))
            }
        };
        self.turn
    }
}

fn tool_block(id: &str, name: &str, input: &Value, cwd: &Path) -> Block {
    let (summary, detail) = summarize_tool(name, input, cwd);
    Block::Tool {
        id: id.into(),
        name: name.into(),
        summary,
        detail,
        output: None,
        is_error: false,
        done: false,
    }
}

/// Human one-liner (and optional full detail) for a tool call, e.g.
/// `("Read src/main.rs", Some("/repo/src/main.rs"))`. Paths inside the
/// project are shown relative to it. Before the input is known (`Null`),
/// the bare tool name.
pub fn summarize_tool(name: &str, input: &Value, cwd: &Path) -> (String, Option<String>) {
    let s = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
    let path = |k: &str| {
        let full = s(k);
        let rel = Path::new(full)
            .strip_prefix(cwd)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| full.to_string());
        (rel, (!full.is_empty()).then(|| full.to_string()))
    };
    if input.is_null() {
        return (name.to_string(), None);
    }
    match name {
        "Read" => {
            let (rel, full) = path("file_path");
            (format!("Read {rel}"), full)
        }
        "Write" => {
            let (rel, full) = path("file_path");
            (format!("Wrote {rel}"), full)
        }
        "Edit" | "MultiEdit" => {
            let (rel, full) = path("file_path");
            (format!("Edited {rel}"), full)
        }
        "NotebookEdit" => {
            let (rel, full) = path("notebook_path");
            (format!("Edited {rel}"), full)
        }
        "Bash" => {
            let cmd = s("command");
            let first = cmd.lines().next().unwrap_or("");
            (
                format!("Ran `{}`", ellipsize(first, 60)),
                Some(cmd.to_string()),
            )
        }
        "Grep" => (
            format!("Searched for “{}”", ellipsize(s("pattern"), 50)),
            None,
        ),
        "Glob" => (format!("Listed files matching {}", s("pattern")), None),
        "WebSearch" => (
            format!("Searched the web for “{}”", ellipsize(s("query"), 60)),
            None,
        ),
        "WebFetch" => (
            format!("Fetched {}", ellipsize(s("url"), 70)),
            Some(s("url").to_string()),
        ),
        "Task" | "Agent" => (
            format!("Ran a subagent: {}", ellipsize(s("description"), 60)),
            None,
        ),
        "TodoWrite" => ("Updated the to-do list".into(), None),
        _ => match name.strip_prefix("mcp__").and_then(|r| r.split_once("__")) {
            Some((server, tool)) => (format!("Used {server} · {tool}"), None),
            None => (name.to_string(), None),
        },
    }
}

fn ellipsize(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_core::Turn;
    use serde_json::json;

    fn new_turn() -> Turn {
        Turn {
            id: "t".into(),
            chat_id: "c".into(),
            seq: 1,
            prompt: "p".into(),
            account_id: None,
            attachments: vec![],
            status: TurnStatus::Running,
            blocks: vec![],
            model: None,
            usage: None,
            context_window: None,
            cost_usd: None,
            duration_ms: None,
            denied_tools: vec![],
            error: None,
            plan: None,
            recalled: Vec::new(),
            started_at: Utc::now(),
            ended_at: None,
        }
    }

    fn fold_fixture(name: &str, cwd: &str) -> (Turn, Option<String>) {
        let path = format!(
            "{}/../providers/tests/fixtures/claude-2.1.310-{name}.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut b = TurnBuilder::new(new_turn(), cwd.into())
            .with_plans_dir(Some("/Users/dev/.claude/plans".into()));
        let mut session = None;
        for line in std::fs::read_to_string(path).unwrap().lines() {
            for ev in agent_providers::claude::parse_line(line) {
                if let Some(s) = b.apply(ev).session_id {
                    session = Some(s);
                }
            }
        }
        (b.finish(ExitReason::Exited { code: 0 }, ""), session)
    }

    #[test]
    fn text_fixture_folds_to_one_text_block() {
        let (turn, session) = fold_fixture("text", "/work");
        assert_eq!(turn.status, TurnStatus::Done);
        assert_eq!(
            turn.blocks,
            vec![Block::Text {
                text: "hello from kite".into()
            }]
        );
        assert!(session.is_some());
        assert!(turn.usage.unwrap().output_tokens > 0);
        assert!(turn.model.unwrap().contains("haiku"));
    }

    #[test]
    fn tool_fixture_pairs_call_with_result_and_labels_it() {
        let (turn, _) = fold_fixture("tool", "/work");
        let tool = turn
            .blocks
            .iter()
            .find(|b| matches!(b, Block::Tool { .. }))
            .expect("tool block");
        match tool {
            Block::Tool {
                summary,
                output,
                done,
                is_error,
                ..
            } => {
                assert_eq!(summary, "Read a.txt");
                assert!(output.as_deref().unwrap().contains("alpha"));
                assert!(*done && !*is_error);
            }
            _ => unreachable!(),
        }
        // Order: tool, thinking, text.
        assert!(matches!(turn.blocks.last(), Some(Block::Text { text }) if text.contains("alpha")));
        assert_eq!(
            turn.blocks
                .iter()
                .filter(|b| matches!(b, Block::Text { .. }))
                .count(),
            1,
            "no duplicate text"
        );
    }

    #[test]
    fn denied_fixture_records_the_denied_tool() {
        let (turn, _) = fold_fixture("denied", "/tmp");
        assert_eq!(turn.status, TurnStatus::Done);
        assert_eq!(turn.denied_tools, vec!["Bash".to_string()]);
        assert!(turn.blocks.iter().any(|b| matches!(b, Block::Tool { is_error: true, summary, .. } if summary.starts_with("Ran `echo"))));
    }

    #[test]
    fn plan_mode_turn_carries_the_plan_proposal() {
        let (turn, _) = fold_fixture("plan", "/work");
        assert_eq!(turn.status, TurnStatus::Done);
        let plan = turn.plan.expect("plan detected from the Write into plans/");
        assert!(plan.path.ends_with(".md") && plan.path.contains("/.claude/plans/"));
        assert!(plan.markdown.contains("README"), "{}", plan.markdown);
        // Non-plan turns have none.
        assert!(fold_fixture("tool", "/work").0.plan.is_none());
    }

    #[test]
    fn stop_and_crash_set_status_and_error() {
        let stopped = TurnBuilder::new(new_turn(), "/".into()).finish(ExitReason::Stopped, "");
        assert_eq!(
            (stopped.status, stopped.error),
            (TurnStatus::Interrupted, None)
        );

        let crashed = TurnBuilder::new(new_turn(), "/".into())
            .finish(ExitReason::Exited { code: 1 }, "Error: not logged in\n");
        assert_eq!(crashed.status, TurnStatus::Error);
        assert!(crashed.error.unwrap().contains("not logged in"));
    }

    #[test]
    fn error_result_is_an_error_turn() {
        let mut b = TurnBuilder::new(new_turn(), "/".into());
        b.apply(AgentEvent::Result {
            is_error: true,
            text: Some("Credit balance too low".into()),
            duration_ms: Some(5),
            usage: None,
            cost_usd: None,
            model: None,
            context_window: None,
            denied_tools: vec![],
            session_id: None,
        });
        let t = b.finish(ExitReason::Exited { code: 1 }, "");
        assert_eq!(t.status, TurnStatus::Error);
        assert_eq!(t.error.as_deref(), Some("Credit balance too low"));
    }

    #[test]
    fn unstreamed_assistant_text_is_used_as_fallback_only() {
        let mut b = TurnBuilder::new(new_turn(), "/".into());
        b.apply(AgentEvent::AssistantText {
            message_id: "m1".into(),
            text: "complete".into(),
        });
        b.apply(AgentEvent::BlockStart {
            key: "m2:0".into(),
            kind: BlockKind::Text,
        });
        b.apply(AgentEvent::TextDelta {
            key: "m2:0".into(),
            text: "streamed".into(),
        });
        b.apply(AgentEvent::AssistantText {
            message_id: "m2".into(),
            text: "streamed".into(),
        });
        let texts: Vec<_> = b
            .turn()
            .blocks
            .iter()
            .map(|b| match b {
                Block::Text { text } => text.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(texts, vec!["complete", "streamed"]);
    }

    #[test]
    fn tool_summaries() {
        let cwd = Path::new("/repo");
        let sum = |n: &str, v: Value| summarize_tool(n, &v, cwd).0;
        assert_eq!(
            sum("Edit", json!({"file_path": "/repo/src/a.rs"})),
            "Edited src/a.rs"
        );
        assert_eq!(
            sum("Read", json!({"file_path": "/elsewhere/b"})),
            "Read /elsewhere/b"
        );
        assert_eq!(
            sum("Bash", json!({"command": "npm test\necho done"})),
            "Ran `npm test`"
        );
        assert_eq!(
            sum("WebSearch", json!({"query": "rust"})),
            "Searched the web for “rust”"
        );
        assert_eq!(sum("mcp__gmail__send", json!({})), "Used gmail · send");
        assert_eq!(sum("Read", Value::Null), "Read");
    }

    #[test]
    fn an_opencode_stream_folds_tools_text_and_a_plan() {
        use agent_providers::AgentProvider;
        let path = format!(
            "{}/../providers/tests/fixtures/opencode-2.2.6-plan.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        let provider = agent_providers::opencode::OpencodeProvider::default();
        let mut b = TurnBuilder::new(new_turn(), "/work".into())
            .with_plans_dir(Some("/Users/dev/.opencode/plan".into()));
        for line in std::fs::read_to_string(path).unwrap().lines() {
            for event in provider.parse_line(line) {
                b.apply(event);
            }
        }
        let t = b.finish(ExitReason::Exited { code: 0 }, "");
        assert_eq!(t.status, TurnStatus::Done);
        let tools: Vec<&str> = t
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Tool { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            tools.contains(&"Glob")
                && tools.contains(&"Read")
                && tools.contains(&"Bash")
                && tools.contains(&"Write"),
            "{tools:?}"
        );
        assert!(
            t.blocks
                .iter()
                .any(|b| matches!(b, Block::Tool { name, is_error: true, .. } if name == "Bash")),
            "a denied shell call is an error block"
        );
        assert!(t
            .blocks
            .iter()
            .any(|b| matches!(b, Block::Text { text } if text.contains("written the plan"))));
        let plan = t.plan.expect("the Write into the plans folder is the plan");
        assert_eq!(plan.path, "/Users/dev/.opencode/plan/add-readme.md");
        assert!(plan.markdown.starts_with("# Plan: Add a README"));
        assert_eq!(t.denied_tools, vec!["Bash".to_string()]);
    }

    #[test]
    fn a_codex_stream_folds_into_a_finished_turn() {
        let path = format!(
            "{}/../providers/tests/fixtures/codex-docs-tool.jsonl",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut b = TurnBuilder::new(new_turn(), "/".into());
        for event in std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .flat_map(agent_providers::codex::parse_line)
        {
            b.apply(event);
        }
        let t = b.finish(ExitReason::Exited { code: 0 }, "");
        assert_eq!(t.status, TurnStatus::Done);
        let tools: Vec<(&str, bool, bool)> = t
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Tool {
                    name,
                    done,
                    is_error,
                    ..
                } => Some((name.as_str(), *done, *is_error)),
                _ => None,
            })
            .collect();
        assert_eq!(
            tools.len(),
            6,
            "started then completed is one block: {tools:?}"
        );
        assert!(tools.iter().all(|t| t.1), "every tool finished: {tools:?}");
        assert_eq!(
            tools
                .iter()
                .filter(|t| t.2)
                .map(|t| t.0)
                .collect::<Vec<_>>(),
            ["Bash", "mcp__kite__app_run"]
        );
        assert!(t
            .blocks
            .iter()
            .any(|b| matches!(b, Block::Text { text } if text == "Done.")));
        assert_eq!(t.usage.unwrap().output_tokens, 5);
    }
}
