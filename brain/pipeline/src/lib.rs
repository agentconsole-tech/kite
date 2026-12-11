//! # pipeline
//!
//! The consolidation pipeline — the "sleep" pass that turns raw
//! conversation (from the `memory` crate's episodic log) into durable
//! semantic facts and procedural patterns, by asking a model (via the
//! `llm` crate) to do the extraction.
//!
//! **This is the only crate that's allowed to depend on both `memory` and
//! `llm`.** That's the whole point of splitting it out: `memory` doesn't
//! know an LLM exists, `llm` doesn't know what a "fact" is, and this
//! crate is the adapter that sits between them. If you ever want to swap
//! the model backend (`llm::LlmClient` impl) or the storage backend
//! (`memory`'s store traits), this is the only place that has to notice.
//!
//! ## the two modules
//!
//! - `extraction` — talks to an `llm::LlmClient`, gets raw text back,
//!   parses it into the LLM-shaped `ExtractedFact`/`ExtractionResult`,
//!   and adapts each one into `memory::CandidateFact` — the actual
//!   contract `memory` exposes for "here's a fact someone wants
//!   remembered". That adaptation (`ExtractedFact::into_candidate`) is
//!   the literal seam between the two crates.
//! - `consolidation` — `MemoryPipeline::run_once`, the orchestration:
//!   read unconsolidated episodes → extract → reconcile each candidate
//!   against `memory`'s stores → fold pattern observations into
//!   procedural memory → advance the checkpoint. Runs independently of
//!   the live chat thread — see the doc comment on `run_once` for why.
//! - `scheduling` — the other direction: `WakeupScheduler`, which asks
//!   `memory`'s stores (goals, reminders) whether anything's gone stale or
//!   come due and worth an unprompted check-in, then uses an
//!   `llm::LlmClient` to phrase an actual message and appends it to the
//!   episodic log as the assistant speaking first. See its module doc for
//!   the full contract.
//! - `reminder_intent` — the other half of the reminder story: deciding
//!   *whether a chat message was asking for one in the first place*.
//!   Deliberately another LLM call, not a regex — `detect_reminder` asks
//!   the model to classify + extract in one strict-JSON shot, the same
//!   pattern as `extraction`.

pub mod consolidation;
pub mod extraction;
pub mod reminder_intent;
pub mod scheduling;

pub use consolidation::{ConsolidationReport, MemoryPipeline};
pub use extraction::{ExtractedFact, ExtractionResult};
pub use reminder_intent::{detect_reminder, might_be_reminder};
pub use scheduling::{
    compose_wakeup_message, goal_urgency, GoalWakeupSource, ReminderWakeupSource, WakeupJob,
    WakeupReason, WakeupReport, WakeupScheduler, WakeupSource,
};
