//! Questions and confirmations on a task thread
//! (`issue_thread_interactions`, `issue-thread-interaction-resolution.ts`,
//! `question-interaction-answers.ts`; features `questions-and-approvals/
//! {questions, dismiss-and-reopen, confirmations, audience, continuation}`).
//!
//! An agent asks; the Board (or an allowed resolver) answers once:
//!
//! - **Kinds**: a question form (single choice, multiple choice, free text,
//!   each optionally with a written "other" answer), a yes/no confirmation,
//!   and a checkbox confirmation (accept a subset of items).
//! - **One answer, once**: `pending` is the only open status. Answering,
//!   accepting or rejecting is terminal; the same resolver sending the same
//!   response again is a replay, anything else is a conflict.
//! - **Dismissing is not answering.** A dismissed request stays pending and
//!   can be reopened with its form intact.
//! - **Audience** ([`resolve_audience`](crate::interactions::resolve_audience)): resolver policy (`anyone`,
//!   `not_creator`, `human_only`) and a named addressee narrow who may
//!   resolve. Agents must act from a live run.
//! - **Continuation** ([`wakes`](crate::interactions::wakes)): what the waiting agent gets woken for.
//!
//! Kite differences: patterns are checked with Rust's `regex`, which runs in
//! linear time, so there is no worker sandbox; checkbox and plain
//! confirmations share one payload shape.

use serde::{Deserialize, Serialize};

use crate::error::{OrgError, Result};
use crate::model::Actor;

str_enum!(
    /// What kind of request it is.
    InteractionKind {
        Questions => "ask_user_questions",
        Confirmation => "request_confirmation",
        CheckboxConfirmation => "request_checkbox_confirmation",
    }
);

str_enum!(
    InteractionStatus {
        Pending => "pending",
        Answered => "answered",
        Accepted => "accepted",
        Rejected => "rejected",
        /// Closed without an answer (task closed, withdrawn).
        Cancelled => "cancelled",
        /// Superseded by a Board comment or a newer request.
        Expired => "expired",
    }
);

impl InteractionStatus {
    /// Still waiting for an answer.
    pub fn is_open(self) -> bool {
        self == InteractionStatus::Pending
    }
}

str_enum!(
    /// Who may resolve, besides any named addressee.
    ResolverPolicy {
        Anyone => "anyone",
        NotCreator => "not_creator",
        HumanOnly => "human_only",
    }
);

str_enum!(
    /// What wakes the asking agent when the request settles.
    ContinuationPolicy {
        /// Nothing: the agent reads the result whenever it next runs.
        None => "none",
        /// Any answer, acceptance or rejection.
        WakeAssignee => "wake_assignee",
        /// Only an acceptance.
        WakeAssigneeOnAccept => "wake_assignee_on_accept",
    }
);

// ─── Requests ────────────────────────────────────────────────────────────────

/// Most questions in one form.
pub const MAX_QUESTIONS: usize = 10;
/// Most options in one choice question.
pub const MAX_OPTIONS: usize = 100;
/// Most items in a checkbox confirmation.
pub const MAX_CHECKBOX_OPTIONS: usize = 50;
const MAX_ID: usize = 64;
const MAX_PROMPT: usize = 2_000;
const MAX_DETAILS: usize = 20_000;
const MAX_LABEL: usize = 200;
/// Longest written answer, in characters.
pub const MAX_ANSWER_TEXT: usize = 10_000;
const MAX_PATTERN: usize = 500;

/// How a question is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerMode {
    Single,
    Multi,
    Text,
}

/// One option of a choice question or checkbox confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn yes() -> bool {
    true
}

/// One question in a form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub id: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help_text: Option<String>,
    pub mode: AnswerMode,
    #[serde(default = "yes")]
    pub required: bool,
    #[serde(default)]
    pub options: Vec<Choice>,
    /// Choice questions: also accept a written answer ("Other").
    #[serde(default)]
    pub allow_custom: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<usize>,
    /// Whole-answer regex for written answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

/// A question form (`ask_user_questions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionForm {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_label: Option<String>,
    pub questions: Vec<Question>,
}

/// A confirmation; with `options` it's a checkbox confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Confirmation {
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reject_label: Option<String>,
    #[serde(default)]
    pub reject_requires_reason: bool,
    /// A connection request (`connection-setup/task-request`): the
    /// Composio app the agent needs. Accepting is refused until the app is
    /// granted to the asking agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    /// A secret proposal (`secrets/proposals`): the environment
    /// variable the agent needs. The Board adds the value and binds it; accepting
    /// is refused until the agent has that variable bound. Agents never see values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// Checkbox confirmation only: the items to pick from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Choice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_selected: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_selected: Option<usize>,
}

/// The request as stored (`payload` column), tagged by kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Request {
    #[serde(rename = "ask_user_questions")]
    Questions(QuestionForm),
    #[serde(rename = "request_confirmation")]
    Confirmation(Confirmation),
    #[serde(rename = "request_checkbox_confirmation")]
    CheckboxConfirmation(Confirmation),
}

impl Request {
    /// The kind stored in the `kind` column.
    pub fn kind(&self) -> InteractionKind {
        match self {
            Request::Questions(_) => InteractionKind::Questions,
            Request::Confirmation(_) => InteractionKind::Confirmation,
            Request::CheckboxConfirmation(_) => InteractionKind::CheckboxConfirmation,
        }
    }

    /// One-line title for lists.
    pub fn headline(&self) -> String {
        match self {
            Request::Questions(f) => f
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| {
                    f.questions
                        .first()
                        .map(|q| q.prompt.clone())
                        .unwrap_or_default()
                }),
            Request::Confirmation(c) | Request::CheckboxConfirmation(c) => c.prompt.clone(),
        }
    }
}

fn too_long(what: &str, s: &str, max: usize) -> Result<()> {
    if s.chars().count() > max {
        return Err(OrgError::invalid(format!(
            "{what} is longer than {max} characters"
        )));
    }
    Ok(())
}

fn need_text(what: &str, s: &str, max: usize) -> Result<()> {
    if s.trim().is_empty() {
        return Err(OrgError::invalid(format!("{what} can't be empty")));
    }
    too_long(what, s, max)
}

fn check_choices(where_: &str, options: &[Choice], max: usize) -> Result<()> {
    if options.is_empty() {
        return Err(OrgError::invalid(format!(
            "{where_} needs at least one option"
        )));
    }
    if options.len() > max {
        return Err(OrgError::invalid(format!(
            "{where_} has more than {max} options"
        )));
    }
    let mut seen = std::collections::HashSet::new();
    for o in options {
        need_text(&format!("An option id in {where_}"), &o.id, MAX_ID)?;
        need_text(&format!("Option `{}` label", o.id), &o.label, MAX_LABEL)?;
        if let Some(d) = &o.description {
            too_long(&format!("Option `{}` description", o.id), d, MAX_PROMPT)?;
        }
        if !seen.insert(o.id.as_str()) {
            return Err(OrgError::invalid(format!(
                "{where_} uses option id `{}` twice",
                o.id
            )));
        }
    }
    Ok(())
}

/// Compile an answer pattern with a size cap (it comes from an agent).
pub fn compile_pattern(pattern: &str) -> Result<regex::Regex> {
    too_long("A pattern", pattern, MAX_PATTERN)?;
    regex::RegexBuilder::new(&format!("^(?:{pattern})$"))
        .size_limit(1 << 20)
        .build()
        .map_err(|e| OrgError::invalid(format!("Pattern `{pattern}` isn't a valid regex: {e}")))
}

/// Is this request well-formed? Run before saving anything an agent sends.
pub fn validate_request(req: &Request) -> Result<()> {
    match req {
        Request::Questions(f) => {
            if let Some(t) = &f.title {
                too_long("The title", t, MAX_LABEL)?;
            }
            if f.questions.is_empty() {
                return Err(OrgError::invalid("Ask at least one question"));
            }
            if f.questions.len() > MAX_QUESTIONS {
                return Err(OrgError::invalid(format!(
                    "Ask at most {MAX_QUESTIONS} questions at once"
                )));
            }
            let mut ids = std::collections::HashSet::new();
            for q in &f.questions {
                need_text("A question id", &q.id, MAX_ID)?;
                if !ids.insert(q.id.as_str()) {
                    return Err(OrgError::invalid(format!(
                        "Question id `{}` is used twice",
                        q.id
                    )));
                }
                need_text(&format!("Question `{}`", q.id), &q.prompt, MAX_PROMPT)?;
                if let Some(h) = &q.help_text {
                    too_long(&format!("Question `{}` help text", q.id), h, MAX_PROMPT)?;
                }
                let written = q.mode == AnswerMode::Text || q.allow_custom;
                match q.mode {
                    AnswerMode::Text if !q.options.is_empty() => {
                        return Err(OrgError::invalid(format!(
                            "Question `{}` is free text, so it can't have options",
                            q.id
                        )));
                    }
                    AnswerMode::Text => {}
                    AnswerMode::Single | AnswerMode::Multi => {
                        check_choices(&format!("Question `{}`", q.id), &q.options, MAX_OPTIONS)?
                    }
                }
                if !written
                    && (q.min_length.is_some() || q.max_length.is_some() || q.pattern.is_some())
                {
                    return Err(OrgError::invalid(format!("Question `{}` has no written answer, so length and pattern rules don't apply", q.id)));
                }
                if let (Some(min), Some(max)) = (q.min_length, q.max_length) {
                    if min > max {
                        return Err(OrgError::invalid(format!(
                            "Question `{}`: minLength is above maxLength",
                            q.id
                        )));
                    }
                }
                if q.max_length.is_some_and(|m| m > MAX_ANSWER_TEXT)
                    || q.min_length.is_some_and(|m| m > MAX_ANSWER_TEXT)
                {
                    return Err(OrgError::invalid(format!(
                        "Question `{}`: answers are capped at {MAX_ANSWER_TEXT} characters",
                        q.id
                    )));
                }
                if let Some(p) = &q.pattern {
                    compile_pattern(p)?;
                }
            }
            Ok(())
        }
        Request::Confirmation(c) => {
            check_confirmation_text(c)?;
            if !c.options.is_empty()
                || !c.default_selected.is_empty()
                || c.min_selected.is_some()
                || c.max_selected.is_some()
            {
                return Err(OrgError::invalid(
                    "A plain confirmation has no items; use a checkbox confirmation",
                ));
            }
            Ok(())
        }
        Request::CheckboxConfirmation(c) => {
            check_confirmation_text(c)?;
            check_choices("The confirmation", &c.options, MAX_CHECKBOX_OPTIONS)?;
            for id in &c.default_selected {
                if !c.options.iter().any(|o| &o.id == id) {
                    return Err(OrgError::invalid(format!(
                        "Default `{id}` isn't one of the items"
                    )));
                }
            }
            let min = c.min_selected.unwrap_or(1);
            let max = c.max_selected.unwrap_or(c.options.len());
            if min > max || max > c.options.len() {
                return Err(OrgError::invalid(format!(
                    "Pick bounds {min}–{max} don't fit {} items",
                    c.options.len()
                )));
            }
            Ok(())
        }
    }
}

fn check_confirmation_text(c: &Confirmation) -> Result<()> {
    need_text("The prompt", &c.prompt, MAX_PROMPT)?;
    if let Some(d) = &c.details {
        too_long("The details", d, MAX_DETAILS)?;
    }
    for l in [&c.accept_label, &c.reject_label].into_iter().flatten() {
        too_long("A button label", l, MAX_LABEL)?;
    }
    Ok(())
}

// ─── Responses ───────────────────────────────────────────────────────────────

/// The answer to one question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub question_id: String,
    #[serde(default)]
    pub option_ids: Vec<String>,
    /// Written answer (text questions) or the "Other" text (choice questions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// What the resolver sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Response {
    Answer {
        answers: Vec<Answer>,
    },
    Accept {
        /// Checkbox confirmation: the accepted items.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        selected: Vec<String>,
    },
    Reject {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

impl Response {
    /// The status a valid response settles the request in.
    pub fn status(&self) -> InteractionStatus {
        match self {
            Response::Answer { .. } => InteractionStatus::Answered,
            Response::Accept { .. } => InteractionStatus::Accepted,
            Response::Reject { .. } => InteractionStatus::Rejected,
        }
    }
}

fn clean(s: &Option<String>) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Check a response against its request and return it normalized (trimmed
/// text, answers in question order, unanswered optional questions dropped).
/// Nothing is saved unless this passes.
pub fn validate_response(req: &Request, resp: &Response) -> Result<Response> {
    match (req, resp) {
        (Request::Questions(f), Response::Answer { answers }) => {
            for a in answers {
                if !f.questions.iter().any(|q| q.id == a.question_id) {
                    return Err(OrgError::invalid(format!(
                        "There's no question `{}`",
                        a.question_id
                    )));
                }
                if answers
                    .iter()
                    .filter(|b| b.question_id == a.question_id)
                    .count()
                    > 1
                {
                    return Err(OrgError::invalid(format!(
                        "Question `{}` is answered twice",
                        a.question_id
                    )));
                }
            }
            let mut out = Vec::new();
            for q in &f.questions {
                let given = answers.iter().find(|a| a.question_id == q.id);
                let text = given.and_then(|a| clean(&a.text));
                let mut option_ids: Vec<String> =
                    given.map(|a| a.option_ids.clone()).unwrap_or_default();
                option_ids.dedup();
                let label = || format!("“{}”", q.prompt);
                if let Some(bad) = option_ids
                    .iter()
                    .find(|id| !q.options.iter().any(|o| &o.id == *id))
                {
                    return Err(OrgError::invalid(format!(
                        "{} has no option `{bad}`",
                        label()
                    )));
                }
                if text.is_some() && q.mode != AnswerMode::Text && !q.allow_custom {
                    return Err(OrgError::invalid(format!(
                        "{} only takes one of its options",
                        label()
                    )));
                }
                let empty = option_ids.is_empty() && text.is_none();
                if empty {
                    if q.required {
                        return Err(OrgError::invalid(format!("{} needs an answer", label())));
                    }
                    continue;
                }
                match q.mode {
                    AnswerMode::Single if option_ids.len() + usize::from(text.is_some()) > 1 => {
                        return Err(OrgError::invalid(format!("{} takes one answer", label())));
                    }
                    AnswerMode::Text if !option_ids.is_empty() => {
                        return Err(OrgError::invalid(format!(
                            "{} takes a written answer",
                            label()
                        )));
                    }
                    _ => {}
                }
                if let Some(t) = &text {
                    let n = t.chars().count();
                    if n > q.max_length.unwrap_or(MAX_ANSWER_TEXT).min(MAX_ANSWER_TEXT) {
                        return Err(OrgError::invalid(format!(
                            "The answer to {} is too long",
                            label()
                        )));
                    }
                    if let Some(min) = q.min_length.filter(|m| n < *m) {
                        return Err(OrgError::invalid(format!(
                            "The answer to {} needs at least {min} characters",
                            label()
                        )));
                    }
                    if let Some(p) = &q.pattern {
                        if !compile_pattern(p)?.is_match(t) {
                            return Err(OrgError::invalid(format!(
                                "The answer to {} doesn't match the required format",
                                label()
                            )));
                        }
                    }
                }
                out.push(Answer {
                    question_id: q.id.clone(),
                    option_ids,
                    text,
                });
            }
            Ok(Response::Answer { answers: out })
        }
        (Request::Confirmation(_), Response::Accept { selected }) => {
            if !selected.is_empty() {
                return Err(OrgError::invalid("This confirmation has no items to pick"));
            }
            Ok(Response::Accept {
                selected: Vec::new(),
            })
        }
        (Request::CheckboxConfirmation(c), Response::Accept { selected }) => {
            let mut picked: Vec<String> = Vec::new();
            for id in selected {
                if !c.options.iter().any(|o| &o.id == id) {
                    return Err(OrgError::invalid(format!("`{id}` isn't one of the items")));
                }
                if !picked.contains(id) {
                    picked.push(id.clone());
                }
            }
            let min = c.min_selected.unwrap_or(1);
            let max = c.max_selected.unwrap_or(c.options.len());
            if picked.len() < min || picked.len() > max {
                let want = if min == max {
                    format!("{min}")
                } else {
                    format!("{min}–{max}")
                };
                return Err(OrgError::invalid(format!(
                    "Pick {want} items (you picked {})",
                    picked.len()
                )));
            }
            // Keep the request's order.
            picked.sort_by_key(|id| c.options.iter().position(|o| &o.id == id));
            Ok(Response::Accept { selected: picked })
        }
        (
            Request::Confirmation(c) | Request::CheckboxConfirmation(c),
            Response::Reject { reason },
        ) => {
            let reason = clean(reason);
            if c.reject_requires_reason && reason.is_none() {
                return Err(OrgError::invalid("Say why you're declining"));
            }
            if let Some(r) = &reason {
                too_long("The reason", r, MAX_ANSWER_TEXT)?;
            }
            Ok(Response::Reject { reason })
        }
        (Request::Questions(_), _) => Err(OrgError::invalid(
            "Questions are answered, not accepted or declined",
        )),
        (_, Response::Answer { .. }) => Err(OrgError::invalid(
            "A confirmation is accepted or declined, not answered",
        )),
    }
}

/// The settled request in words, for the waiting agent's prompt and the
/// task thread.
pub fn describe(req: &Request, resp: &Response) -> String {
    match (req, resp) {
        (Request::Questions(f), Response::Answer { answers }) => {
            let mut lines = Vec::new();
            for q in &f.questions {
                let line = match answers.iter().find(|a| a.question_id == q.id) {
                    None => "(skipped)".to_string(),
                    Some(a) => {
                        let mut parts: Vec<String> = a
                            .option_ids
                            .iter()
                            .filter_map(|id| q.options.iter().find(|o| &o.id == id))
                            .map(|o| o.label.clone())
                            .collect();
                        if let Some(t) = &a.text {
                            parts.push(if q.mode == AnswerMode::Text {
                                t.clone()
                            } else {
                                format!("Other: {t}")
                            });
                        }
                        parts.join(", ")
                    }
                };
                lines.push(format!("- {} → {}", q.prompt.trim(), line));
            }
            lines.join("\n")
        }
        (Request::CheckboxConfirmation(c), Response::Accept { selected }) => {
            let labels: Vec<&str> = selected
                .iter()
                .filter_map(|id| c.options.iter().find(|o| &o.id == id))
                .map(|o| o.label.as_str())
                .collect();
            format!("Accepted “{}” for: {}", c.prompt.trim(), labels.join(", "))
        }
        (Request::Confirmation(c), Response::Accept { .. }) => {
            format!("Accepted: “{}”", c.prompt.trim())
        }
        (
            Request::Confirmation(c) | Request::CheckboxConfirmation(c),
            Response::Reject { reason },
        ) => match reason {
            Some(r) => format!("Declined “{}”: {r}", c.prompt.trim()),
            None => format!("Declined: “{}”", c.prompt.trim()),
        },
        _ => String::new(),
    }
}

/// Should the asking agent be woken for this settled status?
pub fn wakes(policy: ContinuationPolicy, status: InteractionStatus) -> bool {
    match policy {
        ContinuationPolicy::None => false,
        ContinuationPolicy::WakeAssignee => matches!(
            status,
            InteractionStatus::Answered
                | InteractionStatus::Accepted
                | InteractionStatus::Rejected
                | InteractionStatus::Expired
        ),
        ContinuationPolicy::WakeAssigneeOnAccept => status == InteractionStatus::Accepted,
    }
}

/// Why a request can't be acted on any more.
pub fn check_open(status: InteractionStatus) -> Result<()> {
    let why = match status {
        InteractionStatus::Pending => return Ok(()),
        InteractionStatus::Answered => "already answered",
        InteractionStatus::Accepted => "already accepted",
        InteractionStatus::Rejected => "already declined",
        InteractionStatus::Cancelled => "closed",
        InteractionStatus::Expired => "out of date (a newer message replaced it)",
    };
    Err(OrgError::conflict(format!("This request is {why}"), None))
}

// ─── Audience ────────────────────────────────────────────────────────────────

/// Who is trying to resolve. Agents carry the run they act from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolver<'a> {
    Board(&'a str),
    Agent {
        id: &'a str,
        run_id: Option<&'a str>,
    },
    System,
}

impl<'a> Resolver<'a> {
    /// The resolver as a Ledger actor.
    pub fn actor(&self) -> Actor {
        match self {
            Resolver::Board(id) => Actor::Board(id.to_string()),
            Resolver::Agent { id, .. } => Actor::Agent(id.to_string()),
            Resolver::System => Actor::System,
        }
    }
}

/// The parts of a request that decide its audience.
#[derive(Debug, Clone, Copy)]
pub struct Audience<'a> {
    pub created_by: &'a Actor,
    pub source_run_id: Option<&'a str>,
    /// Named resolver: a Board member or an agent.
    pub addressee: Option<&'a Actor>,
    pub policy: ResolverPolicy,
}

/// Why resolution was refused (denial codes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    RunRequired,
    HumanOnly,
    CreatorExcluded,
    AddresseeMismatch,
}

impl Denial {
    /// The denial code (stable, for logs and tests).
    pub fn code(self) -> &'static str {
        match self {
            Denial::RunRequired => "interaction_run_attribution_required",
            Denial::HumanOnly => "interaction_human_only",
            Denial::CreatorExcluded => "interaction_creator_excluded",
            Denial::AddresseeMismatch => "interaction_addressee_mismatch",
        }
    }

    /// What the resolver is told.
    pub fn message(self) -> &'static str {
        match self {
            Denial::RunRequired => "An agent can only answer from one of its runs",
            Denial::HumanOnly => "Only a person can answer this",
            Denial::CreatorExcluded => "Someone other than the one who asked must answer this",
            Denial::AddresseeMismatch => "This was asked of someone else",
        }
    }

    /// As an [`OrgError`]: a missing run is invalid, the rest are forbidden.
    pub fn into_error(self) -> OrgError {
        match self {
            Denial::RunRequired => OrgError::invalid(self.message()),
            _ => OrgError::forbidden(self.message()),
        }
    }
}

/// The single audience rule (the resolver audience rule).
/// A person may answer anything not addressed to a different person and not
/// excluded as its creator; an agent addressed request still lets the Board
/// step in. An agent needs a run, can't answer human-only requests or ones
/// addressed to someone else, and with `not_creator` can't answer its own
/// (by agent or by the asking run).
pub fn resolve_audience(who: Resolver<'_>, a: Audience<'_>) -> std::result::Result<(), Denial> {
    let not_creator = a.policy == ResolverPolicy::NotCreator;
    match who {
        Resolver::System => Ok(()),
        Resolver::Board(user) => {
            if let Some(Actor::Board(addressed)) = a.addressee {
                if addressed != user {
                    return Err(Denial::AddresseeMismatch);
                }
            }
            if not_creator && matches!(a.created_by, Actor::Board(c) if c == user) {
                return Err(Denial::CreatorExcluded);
            }
            Ok(())
        }
        Resolver::Agent { id, run_id } => {
            let run_id = run_id
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .ok_or(Denial::RunRequired)?;
            if a.policy == ResolverPolicy::HumanOnly {
                return Err(Denial::HumanOnly);
            }
            match a.addressee {
                Some(Actor::Board(_)) => return Err(Denial::AddresseeMismatch),
                Some(Actor::Agent(addressed)) if addressed != id => {
                    return Err(Denial::AddresseeMismatch)
                }
                _ => {}
            }
            if not_creator
                && (matches!(a.created_by, Actor::Agent(c) if c == id)
                    || a.source_run_id == Some(run_id))
            {
                return Err(Denial::CreatorExcluded);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn form(v: serde_json::Value) -> Request {
        serde_json::from_value(json!({ "kind": "ask_user_questions", "questions": v })).unwrap()
    }

    fn answers(v: serde_json::Value) -> Response {
        serde_json::from_value(json!({ "action": "answer", "answers": v })).unwrap()
    }

    fn db_question() -> Request {
        form(json!([
            { "id": "db", "prompt": "Which database?", "mode": "single", "allowCustom": true,
              "options": [{ "id": "pg", "label": "Postgres" }, { "id": "lite", "label": "SQLite" }] },
            { "id": "extras", "prompt": "Extras?", "mode": "multi", "required": false,
              "options": [{ "id": "cache", "label": "Cache" }, { "id": "queue", "label": "Queue" }] },
            { "id": "name", "prompt": "Service name", "mode": "text", "minLength": 3, "pattern": "[a-z-]+" },
        ]))
    }

    #[test]
    fn request_validation() {
        validate_request(&db_question()).unwrap();
        let bad = |v: serde_json::Value| validate_request(&form(v)).unwrap_err().to_string();
        assert!(bad(json!([])).contains("at least one"));
        assert!(bad(json!([{ "id": "a", "prompt": "x", "mode": "text" }, { "id": "a", "prompt": "y", "mode": "text" }])).contains("twice"));
        assert!(
            bad(json!([{ "id": "a", "prompt": "x", "mode": "single", "options": [] }]))
                .contains("at least one option")
        );
        assert!(bad(json!([{ "id": "a", "prompt": "x", "mode": "single", "options": [{ "id": "o", "label": "1" }, { "id": "o", "label": "2" }] }])).contains("twice"));
        assert!(bad(json!([{ "id": "a", "prompt": "x", "mode": "text", "options": [{ "id": "o", "label": "1" }] }])).contains("can't have options"));
        assert!(bad(json!([{ "id": "a", "prompt": "x", "mode": "single", "options": [{ "id": "o", "label": "1" }], "pattern": "x" }])).contains("don't apply"));
        assert!(
            bad(json!([{ "id": "a", "prompt": "x", "mode": "text", "pattern": "(" }]))
                .contains("valid regex")
        );
        assert!(bad(
            json!([{ "id": "a", "prompt": "x", "mode": "text", "minLength": 5, "maxLength": 2 }])
        )
        .contains("above"));
        assert!(bad(json!([{ "id": "a", "prompt": " ", "mode": "text" }])).contains("empty"));
        let many: Vec<_> = (0..11)
            .map(|i| json!({ "id": format!("q{i}"), "prompt": "x", "mode": "text" }))
            .collect();
        assert!(bad(json!(many)).contains("at most"));
    }

    #[test]
    fn answers_are_checked_and_normalized() {
        let req = db_question();
        let ok = validate_response(
            &req,
            &answers(json!([
                { "questionId": "name", "text": "  billing-api " },
                { "questionId": "db", "optionIds": ["pg"] },
            ])),
        )
        .unwrap();
        // Question order, trimmed text, optional unanswered question dropped.
        assert_eq!(
            ok,
            answers(json!([
                { "questionId": "db", "optionIds": ["pg"] },
                { "questionId": "name", "text": "billing-api" },
            ]))
        );
        assert_eq!(
            describe(&req, &ok),
            "- Which database? → Postgres\n- Extras? → (skipped)\n- Service name → billing-api"
        );

        let err = |v: serde_json::Value| {
            validate_response(&req, &answers(v))
                .unwrap_err()
                .to_string()
        };
        assert!(
            err(json!([{ "questionId": "name", "text": "abc" }])).contains("needs an answer"),
            "required db"
        );
        assert!(err(json!([{ "questionId": "db", "optionIds": ["pg", "lite"] }, { "questionId": "name", "text": "abc" }])).contains("one answer"));
        assert!(err(json!([{ "questionId": "db", "optionIds": ["pg"], "text": "x" }, { "questionId": "name", "text": "abc" }])).contains("one answer"));
        assert!(err(json!([{ "questionId": "db", "optionIds": ["mysql"] }, { "questionId": "name", "text": "abc" }])).contains("no option"));
        assert!(err(json!([{ "questionId": "db", "optionIds": ["pg"] }, { "questionId": "name", "text": "ab" }])).contains("at least 3"));
        assert!(err(json!([{ "questionId": "db", "optionIds": ["pg"] }, { "questionId": "name", "text": "Billing API" }])).contains("format"));
        assert!(err(json!([{ "questionId": "db", "optionIds": ["pg"] }, { "questionId": "name", "text": "abc" }, { "questionId": "zzz" }])).contains("no question"));
        assert!(err(json!([{ "questionId": "db", "optionIds": ["pg"] }, { "questionId": "db", "optionIds": ["pg"] }])).contains("twice"));
        assert!(err(json!([{ "questionId": "db", "optionIds": ["pg"] }, { "questionId": "extras", "text": "x" }, { "questionId": "name", "text": "abc" }])).contains("only takes"));

        // Custom "Other" answer on a choice question.
        let other = validate_response(&req, &answers(json!([{ "questionId": "db", "text": "DynamoDB" }, { "questionId": "name", "text": "abc" }]))).unwrap();
        assert!(describe(&req, &other).contains("Other: DynamoDB"));
        // Whole-answer match: "abc!" must not pass `[a-z-]+`.
        assert!(err(json!([{ "questionId": "db", "optionIds": ["pg"] }, { "questionId": "name", "text": "abc!" }])).contains("format"));
    }

    #[test]
    fn confirmations() {
        let plain: Request = serde_json::from_value(json!({ "kind": "request_confirmation", "prompt": "Ship it?", "rejectRequiresReason": true })).unwrap();
        validate_request(&plain).unwrap();
        assert_eq!(
            validate_response(&plain, &Response::Accept { selected: vec![] })
                .unwrap()
                .status(),
            InteractionStatus::Accepted
        );
        assert!(validate_response(
            &plain,
            &Response::Reject {
                reason: Some("  ".into())
            }
        )
        .unwrap_err()
        .to_string()
        .contains("why"));
        let r = validate_response(
            &plain,
            &Response::Reject {
                reason: Some(" not yet ".into()),
            },
        )
        .unwrap();
        assert_eq!(describe(&plain, &r), "Declined “Ship it?”: not yet");
        assert!(validate_response(&plain, &answers(json!([]))).is_err());
        assert!(validate_response(
            &plain,
            &Response::Accept {
                selected: vec!["x".into()]
            }
        )
        .is_err());

        let boxes: Request = serde_json::from_value(json!({
            "kind": "request_checkbox_confirmation", "prompt": "Which migrations?", "maxSelected": 2,
            "options": [{ "id": "a", "label": "Users" }, { "id": "b", "label": "Orders" }, { "id": "c", "label": "Logs" }]
        }))
        .unwrap();
        validate_request(&boxes).unwrap();
        let ok = validate_response(
            &boxes,
            &Response::Accept {
                selected: vec!["c".into(), "a".into(), "a".into()],
            },
        )
        .unwrap();
        assert_eq!(
            ok,
            Response::Accept {
                selected: vec!["a".into(), "c".into()]
            }
        );
        assert_eq!(
            describe(&boxes, &ok),
            "Accepted “Which migrations?” for: Users, Logs"
        );
        assert!(
            validate_response(&boxes, &Response::Accept { selected: vec![] })
                .unwrap_err()
                .to_string()
                .contains("Pick 1–2")
        );
        assert!(validate_response(
            &boxes,
            &Response::Accept {
                selected: vec!["a".into(), "b".into(), "c".into()]
            }
        )
        .is_err());
        assert!(validate_response(
            &boxes,
            &Response::Accept {
                selected: vec!["z".into()]
            }
        )
        .is_err());

        let bad_default: Request = serde_json::from_value(json!({
            "kind": "request_checkbox_confirmation", "prompt": "x", "defaultSelected": ["q"], "options": [{ "id": "a", "label": "A" }]
        }))
        .unwrap();
        assert!(validate_request(&bad_default).is_err());
        let plain_with_items: Request = serde_json::from_value(json!({ "kind": "request_confirmation", "prompt": "x", "options": [{ "id": "a", "label": "A" }] })).unwrap();
        assert!(validate_request(&plain_with_items).is_err());
    }

    #[test]
    fn continuation_and_open_status() {
        use ContinuationPolicy as C;
        use InteractionStatus as S;
        for s in S::ALL {
            assert!(!wakes(C::None, *s));
            assert_eq!(wakes(C::WakeAssigneeOnAccept, *s), *s == S::Accepted);
            assert_eq!(
                wakes(C::WakeAssignee, *s),
                !matches!(s, S::Pending | S::Cancelled)
            );
            assert_eq!(check_open(*s).is_ok(), *s == S::Pending);
        }
        assert!(matches!(
            check_open(S::Answered),
            Err(OrgError::Conflict { .. })
        ));
    }

    #[test]
    fn audience_rules() {
        let creator = Actor::Agent("ag-1".into());
        let board = Actor::Board("board".into());
        let base = Audience {
            created_by: &creator,
            source_run_id: Some("run-1"),
            addressee: None,
            policy: ResolverPolicy::Anyone,
        };
        let agent = |id, run| Resolver::Agent { id, run_id: run };

        // Anyone: the Board, other agents, even the creator from another run.
        assert_eq!(resolve_audience(Resolver::Board("board"), base), Ok(()));
        assert_eq!(resolve_audience(agent("ag-2", Some("run-9")), base), Ok(()));
        assert_eq!(resolve_audience(agent("ag-1", Some("run-2")), base), Ok(()));
        assert_eq!(resolve_audience(Resolver::System, base), Ok(()));
        // Agents need a run.
        assert_eq!(
            resolve_audience(agent("ag-2", None), base),
            Err(Denial::RunRequired)
        );
        assert_eq!(
            resolve_audience(agent("ag-2", Some(" ")), base),
            Err(Denial::RunRequired)
        );

        // not_creator: the creating agent and the creating run are excluded.
        let nc = Audience {
            policy: ResolverPolicy::NotCreator,
            ..base
        };
        assert_eq!(
            resolve_audience(agent("ag-1", Some("run-2")), nc),
            Err(Denial::CreatorExcluded)
        );
        assert_eq!(
            resolve_audience(agent("ag-3", Some("run-1")), nc),
            Err(Denial::CreatorExcluded)
        );
        assert_eq!(resolve_audience(agent("ag-2", Some("run-9")), nc), Ok(()));
        assert_eq!(resolve_audience(Resolver::Board("board"), nc), Ok(()));
        let board_made = Audience {
            created_by: &board,
            source_run_id: None,
            ..nc
        };
        assert_eq!(
            resolve_audience(Resolver::Board("board"), board_made),
            Err(Denial::CreatorExcluded)
        );

        // human_only.
        let ho = Audience {
            policy: ResolverPolicy::HumanOnly,
            ..base
        };
        assert_eq!(
            resolve_audience(agent("ag-2", Some("run-9")), ho),
            Err(Denial::HumanOnly)
        );
        assert_eq!(resolve_audience(Resolver::Board("board"), ho), Ok(()));

        // Named addressee: an agent addressee lets the Board step in; a person addressee doesn't let agents.
        let to_agent = Actor::Agent("ag-2".into());
        let addressed = Audience {
            addressee: Some(&to_agent),
            ..base
        };
        assert_eq!(
            resolve_audience(agent("ag-2", Some("run-9")), addressed),
            Ok(())
        );
        assert_eq!(
            resolve_audience(agent("ag-3", Some("run-9")), addressed),
            Err(Denial::AddresseeMismatch)
        );
        assert_eq!(
            resolve_audience(Resolver::Board("board"), addressed),
            Ok(())
        );
        let to_other_person = Actor::Board("alice".into());
        let to_person = Audience {
            addressee: Some(&to_other_person),
            ..base
        };
        assert_eq!(
            resolve_audience(Resolver::Board("board"), to_person),
            Err(Denial::AddresseeMismatch)
        );
        assert_eq!(
            resolve_audience(agent("ag-2", Some("run-9")), to_person),
            Err(Denial::AddresseeMismatch)
        );
        assert_eq!(
            resolve_audience(Resolver::Board("alice"), to_person),
            Ok(())
        );
        assert_eq!(Denial::HumanOnly.code(), "interaction_human_only");
    }

    #[test]
    fn payload_round_trips_with_kind_tag() {
        let req = db_question();
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["kind"], "ask_user_questions");
        assert_eq!(serde_json::from_value::<Request>(v).unwrap(), req);
        assert_eq!(req.kind(), InteractionKind::Questions);
        assert_eq!(req.headline(), "Which database?");
    }
}
