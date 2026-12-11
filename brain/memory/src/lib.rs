//! # memory
//!
//! Brain's layered memory system — episodic, semantic, procedural, and
//! working memory, plus the decay/forgetting machinery. Pure domain and
//! storage logic, nothing else.
//!
//! **This crate has no idea what an LLM is, and it never should.** There's
//! no `reqwest`, no prompt, no model call anywhere in here. Extraction
//! (turning conversation into facts) and consolidation (the scheduler
//! pipeline that drives that extraction) live one level up, in the
//! `pipeline` crate, which depends on both this crate and the `llm`
//! crate. That's deliberate: this crate defines the *shape* of memory and
//! the rules for how it changes; it doesn't care who's feeding it.
//!
//! ## the mental model, quickly
//!
//! - **Episodic** (`episodic.rs`) — the raw log. "This happened." Cheap to
//!   write, append-only, no judgment calls. This is what the live chat
//!   thread writes to directly, every turn.
//! - **Semantic** (`semantic.rs`) — distilled facts. "This is true (in
//!   this context)." Never written directly by the chat — something
//!   upstream (the `pipeline` crate's extraction step, today) has to
//!   produce a `semantic::CandidateFact` and hand it to `semantic::reconcile`.
//! - **Procedural** (`procedural.rs`) — noticed patterns. "This is how
//!   things tend to go." Built up over many episodes, not one.
//! - **Working** (`working.rs`) — not stored at all. It's assembled fresh
//!   on every chat turn out of the other three, scoped to whatever's
//!   relevant to the current question.
//!
//! ## the contract this crate exposes
//!
//! Anything that wants to feed memory doesn't need to know about storage
//! internals — it just needs to produce the right shaped value and call
//! the right function:
//!
//! - Want to record a conversation turn? `episodic::Episode::new(...)` +
//!   `EpisodicStore::append`.
//! - Want to teach it a fact? Build a `semantic::CandidateFact`, look up
//!   `SemanticStore::active_in_slot`, call `semantic::reconcile`, act on
//!   the `FactUpdate` you get back.
//! - Want to know what's relevant right now? `working::assemble`.
//!
//! `pipeline` is the current (only) producer of `CandidateFact`s, built
//! from LLM extraction — but nothing here assumes that's the only way
//! one could ever be produced.
//!
//! ## forgetting is a feature, not a bug
//!
//! See `decay.rs` for the actual math. Short version: every memory has a
//! strength that decays exponentially over time, and gets reinforced (and
//! becomes *more* resistant to future decay — the spacing effect) every
//! time it's recalled. Retrieval isn't "return the top-k strongest
//! memories" — it's a threshold gate: `similarity * strength > threshold`.
//! A weak memory isn't gone, it just needs a much more specific cue to
//! surface again. That's `decay::clears_threshold`.
//!
//! ## two more layers on top of the original four
//!
//! - **Attention** (`attention.rs`) — retrieval (`clears_threshold`)
//!   answers "could this be relevant?"; attention answers "given a limited
//!   budget, what actually wins?" It's a salience score
//!   (`relevance * strength`) plus a cutoff, not a hard gate — the thing
//!   that keeps working memory from turning into "everything that
//!   technically qualified" once there's more qualifying material than
//!   fits in one turn.
//! - **Beliefs** (`belief.rs`) — not everything memory holds was stated
//!   outright. Some of it is inferred and only becomes more or less
//!   certain as evidence accumulates ("probably prefers X" rather than
//!   "uses X"). Unlike a `Fact`, a `Belief` doesn't get superseded in one
//!   move — its confidence just drifts as `Evidence` folds in over time.
//! - **Goals** (`goal.rs`) — the "why". Salience and confidence tell you
//!   what's relevant or believed; nothing else here captures that a memory
//!   might matter because it serves something the user is actively trying
//!   to accomplish. A goal's momentum reuses the same `Decay` math as
//!   everything else — real progress reinforces it, silence lets it fade —
//!   which is what lets `Goal::is_stale` answer "has this gone cold?" for
//!   whatever eventually schedules a check-in. This crate stops at
//!   exposing that signal; deciding to act on it is Planning/Scheduling's
//!   job, in a different crate that's allowed to know about `llm`.
//! - **Reminders** (`reminder.rs`) — the flat, one-shot cousin of a goal:
//!   "message me in 2 minutes" instead of "you've gone quiet on this for a
//!   week". No decay, no momentum, no progress — just a `fire_at` instant
//!   and a message, due once and never again after `mark_fired`.
//!
//! ## about storage
//!
//! Every memory type is defined behind a trait (`EpisodicStore`,
//! `SemanticStore`, `ProceduralStore`) with a boring in-memory
//! implementation included so this crate actually compiles and runs on
//! its own. None of this is meant to be the real storage layer — that's
//! a later decision (probably sqlite + some vector index, but that's not
//! this crate's call to make). Swapping storage later should just mean
//! writing a new impl of these traits, nothing else in this crate or in
//! `pipeline` should need to change.

pub mod attention;
pub mod belief;
pub mod decay;
pub mod episodic;
pub mod goal;
pub mod procedural;
pub mod reminder;
pub mod semantic;
pub mod working;

pub use attention::{allocate as allocate_attention, salience, AttentionCandidate, AttentionItem};
pub use belief::{Belief, Evidence};
pub use decay::Decay;
pub use goal::{Goal, GoalStatus, GoalStore, InMemoryGoalStore};
pub use episodic::{Episode, EpisodeRole, EpisodicStore, InMemoryEpisodicStore};
pub use procedural::{InMemoryProceduralStore, Pattern, ProceduralStore};
pub use reminder::{InMemoryReminderStore, Reminder, ReminderStore};
pub use semantic::{
    reconcile, CandidateFact, ChangeKind, Fact, FactStatus, FactUpdate, InMemorySemanticStore,
    SemanticStore,
};
pub use working::{assemble as assemble_working_memory, WorkingContext};

/// Where a fact/pattern is "true" — a loose situational tag like
/// "at Acme Corp" or "during the redis-study project". `None` means it's
/// not tied to any particular situation and just is what it is (e.g.
/// "prefers dark mode" probably doesn't need a context).
///
/// This is what makes supersession safe: when a fact changes, the old one
/// doesn't get erased, it gets a context and keeps existing as history
/// instead of competing with the current answer.
pub type Context = Option<String>;
