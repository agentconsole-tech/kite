//! # org-core
//!
//! Types and pure business rules for Kite's org engine: orgs, the Board,
//! agents, goals, projects, tasks, approvals, budgets and the Ledger.
//! Behaviour follows the V1 org contract
//! (`reference/paper-clip/doc/SPEC-implementation.md`, see `org/NOTICE`),
//! written fresh in Rust (`plan/v2/08-org-port.md` §8.7).
//!
//! **No I/O here.** Every rule is a plain function over values, so it is
//! tested exhaustively in this crate. `org-store` then applies the results
//! with SQL guards (for example the atomic checkout) and writes the Ledger
//! entry in the same transaction. The UI and agents both go through
//! `org-engine`, so these rules can't be bypassed.
//!
//! Modules:
//! - [`model`]: records and enums shared by every crate (serde camelCase,
//!   ready to render).
//! - [`money`]: integer micro-dollar amounts, never floats.
//! - [`agent_rules`], [`task_rules`], [`approval_rules`]: the three state
//!   machines.
//! - [`org_tree`]: strict reporting tree, no cycles.
//! - [`goals`]: goal hierarchy and same-org links.
//! - [`budget`]: monthly UTC windows, warn and hard-stop thresholds, run
//!   admission.
//! - [`review_policy`]: who may sign off work in review.
//! - [`interactions`]: agent questions and confirmations, answered once.
//! - [`documents`]: versioned task documents, re-anchoring annotations, attachments, work products.
//! - [`routines`]: repeatable work (variables, overlap, missed firings).
//! - [`steering`]: Board follow-ups queued while an agent works, and why they wait.
//! - [`cases`]: cases and status cards.
//! - [`connectors`]: connected apps.
//! - [`flows`]: runnable checks along the Map's edges.
//! - [`rich`]: rich output in documents and files.
//! - [`first_run`]: wizard steps, proposing a team from the scan, the first goal.
//! - [`templates`]: the Support, Growth and Ops templates and their rules.
//! - [`guard`]: finding severity and status, status rings, auto-task rules.
//! - [`plans`]: goal plans, the Ask bar, brief timing, autonomy suggestions.
//! - [`conversations`]: standing conversations with agents.
//! - [`skills`]: per-agent skill rules and import inspection.
//! - [`search`]: the search query language and snippets.
//! - [`secrets`]: secret values that can't leak by accident, binding rules, redaction.
//! - [`notify`]: which events reach the Board as toasts and notifications.
//! - [`preferences`]: saved sidebar and task-view arrangements.
//! - [`task_views`]: sorting, grouping and the timeline for Work → Tasks.
//! - [`sprints`]: time-boxed commitments: window, status moves, carry-over, burndown.

#[macro_use]
mod macros;

/// Agent status machine, pause/resume, assignability.
pub mod agent_rules;
/// Approval status machine (Board decides, revise, resubmit, cancel).
pub mod approval_rules;
/// Monthly UTC budget windows, warn and hard-stop thresholds, run admission.
pub mod budget;

/// Paid accounts and seats, separate from per-token API spend.
pub mod subscriptions;

/// Local plugin manifests, contributions and configuration rules.
pub mod plugins;

/// Account pools: which of the agent CLI's accounts a run uses.
pub mod account_pools;
/// Company automation: whether finished work is accepted without the Board.
pub mod automation;
/// Intake and routing: queued work with no owner, and the lead agent that picks it up.
pub mod intake;
/// Quick AI services: decision model features and fast acknowledgements.
pub mod ai_services;
/// Product announcements (which to show) and the experimental-flag registry.
pub mod announcements;
/// Who owns the local Board: the claim at sign-in.
pub mod board;
/// Cases and status cards: statuses, details as dotted paths, when cards refresh.
pub mod cases;
/// External chat channels (Slack, Gmail, Telegram, GitHub issues) through Composio: actions, parsing, sender rules.
pub mod channels;
/// The `kite` CLI's contract: token and login-code shapes, Board method registry.
pub mod cli;
/// Company design from a plain description: Brain's prompt, roster shape and checks.
pub mod cockpit;
/// The conference room: who a message addresses and what each agent is sent.
pub mod conference;
/// Connected apps: who may run which action, and reading Composio's answers.
pub mod connectors;
/// Standing conversations with agents: reset, who can be written to, why a reply waits.
pub mod conversations;
/// Agent-drawn diagrams: graph spec → checked, laid out scene (Excalidraw's element format).
pub mod diagram;
/// Diagrams as SVG: the stored element model (shapes, text, arrows, kit icons) drawn in Rust.
pub mod svg;
/// Agent-built maps: kinds, states, the document key and the task text for a build.
pub mod map_build;
/// Repo agents: an agent bound to one repository in a project, with its own repo knowledge.
pub mod repo_agents;
/// Agent memory on disk: each agent's notes and repo knowledge as Markdown files in its own folder.
pub mod agent_memory;
/// Kite's icon kit for generated diagrams and the Map: pick an icon from a box's words, place it as elements.
pub mod icons;
/// Engine health checks: check shape, background-loop verdicts, overall status.
pub mod doctor;
/// Task documents and annotation anchors, attachments, work products.
pub mod documents;
/// Execution environments: local and SSH targets, checks, capabilities, probes, resolution.
pub mod environments;
/// [`OrgError`] and [`Result`].
pub mod error;
/// Feedback on agent output: votes, filters, redaction for traces and exports.
pub mod feedback;
/// First-run steps, the starter team and the first goal.
pub mod first_run;
/// Flows: steps, contracts, variables, and what failing leads to.
pub mod flows;
/// Tool gateways and access profiles: action lists, tool names, activity kinds.
pub mod gateways;
/// Goal hierarchy and same-org links.
pub mod goals;
/// What Guard's findings mean: rings, and which start tasks by themselves.
pub mod guard;
/// Personal task Inbox: Mine/Unread/Recent/Blocked views, read state, archive and snooze rules.
pub mod inbox;
/// Prompt-injection guard: detector, modes, samples, classifier prompt.
pub mod injection;
/// Agent questions and confirmations: validation, audience, continuation.
pub mod interactions;
/// Anthropic Managed Agents setup rules and profile shapes.
pub mod managed_agents;
/// Records and enums shared by every crate.
pub mod model;
/// [`Money`]: integer micro-dollars.
pub mod money;
/// Which events reach the Board as toasts and native notifications.
pub mod notify;
/// Agent observability: a company's OTLP destination and the variables a run gets.
pub mod observability;
/// The per-company OS sandbox switch for agent runs.
pub mod sandbox;
/// The Office view: which room each agent is in, its state, and who's meeting whom.
pub mod office;
/// Strict reporting tree, no cycles.
pub mod org_tree;
/// Roles in a shared org: who may invite, change roles and remove people.
pub mod permissions;
/// Plan validation, the Ask bar's language, brief timing, autonomy suggestions.
pub mod plans;
/// The policy gate: allow, ask the Board, or deny a tool call.
pub mod policy;
/// Company packages: export/import shape, checks and the import plan.
pub mod portability;
/// Saved sidebar and task-view arrangements.
pub mod preferences;
/// Private tasks and projects in a shared org: who sees what, inheritance, who may change it.
pub mod privacy;
/// Failed-run classification and the bounded retry plan.
pub mod recovery;
/// Who may sign off work in review.
pub mod review_policy;
/// Rich output: tables, charts and diagrams, parsed and ready to draw.
pub mod rich;
/// Routines: task templates with variables, schedules, overlap and catch-up rules.
pub mod routines;
/// Agent runtime setup: install hints and verified versions.
pub mod runtime_setup;
/// Search query language and snippet text.
pub mod search;
/// Secret values, bindings, redaction and API key rules.
pub mod secrets;
/// Serde helpers (patch fields that can be cleared).
pub mod serde_util;
/// Workspace services: command checks, URL detection, states.
pub mod services;
/// Skill Studio: drafts, SKILL.md frontmatter, version diffs, source hashes, test requests.
pub mod skill_studio;
/// Who may use which skill, and what an import refuses.
pub mod skills;
/// Board follow-ups queued while an agent works.
pub mod steering;
/// Task status machine, checkout and release.
pub mod task_rules;
/// Sort, group and timeline layout for Work → Tasks.
pub mod task_views;
/// Sprint rules: the date window, the status machine, carry-over and burndown.
pub mod sprints;
/// Team packages: Kite's built-in team catalog, summaries and install choices.
pub mod teams;
/// The org template catalog, what a choice must keep, and what's left to set up.
pub mod templates;
/// Pause and resume a task tree: holds, skip reasons, preview warnings.
pub mod tree_control;
/// External vault references (1Password, AWS, GCP, Vault): syntax and read commands.
pub mod vault_refs;
/// Webhook triggers for routines: signature checks, replay window, payload as data.
pub mod webhooks;
/// Reading a task's worktree: git status parsing and the path rule for safe reads.
pub mod worktree;

pub use error::{ErrorFix, OrgError, Result};
pub use model::*;
pub use money::Money;
