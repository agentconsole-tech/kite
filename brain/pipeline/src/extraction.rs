//! Turning raw conversation into candidate facts, pattern observations
//! and goals (things the user is working towards, with any progress the
//! conversation reports).
//! This is the expensive step — the one reason the whole consolidation
//! pass has to live off the hot path instead of running on every chat
//! turn. It depends on `llm::LlmClient` (to ask the question) and
//! `memory::Episode` (to know what conversation looks like) — this file
//! is genuinely the seam between the two crates, which is exactly why it
//! lives here in `pipeline` and not in either of them.

use memory::{CandidateFact, ChangeKind, Context, Episode};
use serde::Deserialize;

/// The raw shape a model hands back for one fact. This is deliberately a
/// separate type from `memory::CandidateFact`, even though the fields
/// look almost identical — this one is about "what JSON did the LLM
/// produce", `CandidateFact` is about "what does memory's contract
/// require". Keeping them distinct means memory's contract never has to
/// bend to match whatever a particular model's output happens to look
/// like, and this crate is free to reshape extraction without touching
/// memory at all.
#[derive(Debug, Clone, Deserialize)]
pub struct ExtractedFact {
    pub subject: String,
    pub predicate: String,
    pub value: String,
    #[serde(default)]
    pub context: Context,
    #[serde(default = "default_importance")]
    pub importance: f64,
    #[serde(default = "default_change_kind")]
    pub change_kind: ChangeKind,
}

fn default_importance() -> f64 {
    0.5
}

fn default_change_kind() -> ChangeKind {
    ChangeKind::Evolution
}

impl ExtractedFact {
    /// The adapter. This is the one place an LLM-shaped fact turns into
    /// memory's own contract type — everything downstream of this call
    /// (`memory::reconcile` and friends) has no idea an LLM was ever
    /// involved.
    pub fn into_candidate(self) -> CandidateFact {
        CandidateFact {
            subject: self.subject,
            predicate: self.predicate,
            value: self.value,
            context: self.context,
            importance: self.importance,
            change_kind: self.change_kind,
        }
    }
}

/// One goal the conversation mentions: a new one the user is working
/// towards, or progress on one they already have. `consolidation.rs`
/// matches it to an existing active goal by title (case-insensitive),
/// which is why the prompt is given the known titles to reuse.
#[derive(Debug, Clone, Deserialize)]
pub struct ExtractedGoal {
    pub title: String,
    #[serde(default = "default_importance")]
    pub importance: f64,
    /// `YYYY-MM-DD` when the user named a date; unparseable values are ignored.
    #[serde(default)]
    pub deadline: Option<String>,
    /// How much further along this slice of conversation says the goal is,
    /// 0..1. 0 = mentioned but no progress reported.
    #[serde(default)]
    pub progress: f64,
    /// The user said it's finished.
    #[serde(default)]
    pub done: bool,
    /// The user said they've given it up.
    #[serde(default)]
    pub dropped: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExtractionResult {
    #[serde(default)]
    pub facts: Vec<ExtractedFact>,

    /// Raw, uncategorized behavioral observations. `consolidation.rs`
    /// folds these into procedural memory; real clustering into
    /// confident patterns is future work (see `memory::procedural`).
    #[serde(default)]
    pub pattern_observations: Vec<String>,

    /// Goals mentioned in the conversation; see [`ExtractedGoal`].
    #[serde(default)]
    pub goals: Vec<ExtractedGoal>,
}

const SYSTEM_PROMPT: &str = r#"You are the memory-extraction step of a personal assistant called Brain.
You will be given a slice of raw conversation between a user and the assistant.
Your only job is to pull out anything worth remembering long-term, as strict JSON, and nothing else.

Output shape (no markdown, no commentary, just this JSON object):
{
  "facts": [
    {
      "subject": "who/what this is about, usually \"user\"",
      "predicate": "short_snake_case_slot_name, e.g. primary_database, current_employer, preferred_editor",
      "value": "the actual value, short",
      "context": "situation this is true in, e.g. \"at Acme Corp\", or null if it's not situational",
      "importance": 0.0 to 1.0,
      "change_kind": "correction" or "evolution" - only matters if this contradicts something said earlier; "correction" means the earlier thing was just wrong, "evolution" means it used to be true and has since changed
    }
  ],
  "pattern_observations": [
    "short free-text notes about HOW the user seems to do something - habits, process preferences, not facts. e.g. \"studies in short focused blocks with breaks\". Leave this empty unless something genuinely behavioral shows up."
  ],
  "goals": [
    {
      "title": "short outcome the user is working towards, e.g. \"Ship the Kite beta\". If it is one of the known goals listed after the conversation, copy that title exactly",
      "importance": 0.0 to 1.0,
      "deadline": "YYYY-MM-DD if the user gave a date, else null",
      "progress": 0.0 to 1.0 - how much further along the user says they got in this conversation; 0 if they only mentioned it,
      "done": true only if the user said it is finished,
      "dropped": true only if the user said they gave it up
    }
  ]
}

Rules:
- Only extract things that would still matter days or weeks from now. Skip small talk, skip anything purely about this one message.
- A goal is something the user is actively trying to get done over days or weeks, stated by the user. Not a one-off request to the assistant, not a reminder.
- If nothing is worth remembering, return {"facts": [], "pattern_observations": [], "goals": []}.
- Keep "value" short - a phrase, not a sentence.
- Respond with ONLY the JSON object. No ```json fences, no explanation before or after."#;

/// Run the extraction pass over a batch of episodes through any
/// `llm::LlmClient`. Empty batch is a no-op — no reason to call the model
/// for nothing. Same as [`extract_with_goals`] with no known goals.
pub async fn extract(llm: &dyn llm::LlmClient, episodes: &[Episode]) -> anyhow::Result<ExtractionResult> {
    extract_with_goals(llm, episodes, &[]).await
}

/// [`extract`], telling the model the titles of the user's active goals so
/// progress on one comes back under the same title instead of as a
/// near-duplicate new goal. Still one LLM call.
pub async fn extract_with_goals(
    llm: &dyn llm::LlmClient,
    episodes: &[Episode],
    known_goals: &[String],
) -> anyhow::Result<ExtractionResult> {
    if episodes.is_empty() {
        return Ok(ExtractionResult::default());
    }
    let raw = llm.complete(SYSTEM_PROMPT, &transcript(episodes, known_goals)).await?;
    parse_extraction(&raw)
}

fn transcript(episodes: &[Episode], known_goals: &[String]) -> String {
    let mut text = episodes
        .iter()
        .map(|e| format!("{:?}: {}", e.role, e.content))
        .collect::<Vec<_>>()
        .join("\n");
    if !known_goals.is_empty() {
        text.push_str("\n\nKnown goals (reuse these titles exactly):\n");
        for title in known_goals {
            text.push_str(&format!("- {title}\n"));
        }
    }
    text
}

/// Models love wrapping JSON in ```json fences even when told not to, and
/// thinking models occasionally leak a stray word before/after. Rather
/// than trust the whole response to be clean JSON, just grab the first
/// `{...}` block and parse that.
fn parse_extraction(raw: &str) -> anyhow::Result<ExtractionResult> {
    let start = raw
        .find('{')
        .ok_or_else(|| anyhow::anyhow!("no JSON object found in model output: {raw}"))?;
    let end = raw
        .rfind('}')
        .ok_or_else(|| anyhow::anyhow!("no JSON object found in model output: {raw}"))?;
    if end < start {
        anyhow::bail!("malformed JSON in model output: {raw}");
    }
    let candidate = &raw[start..=end];
    serde_json::from_str(candidate)
        .map_err(|e| anyhow::anyhow!("couldn't parse extraction JSON ({e}): {candidate}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_clean_json() {
        let raw = r#"{"facts": [{"subject": "user", "predicate": "primary_database", "value": "redis", "context": null, "importance": 0.7, "change_kind": "evolution"}], "pattern_observations": []}"#;
        let result = parse_extraction(raw).unwrap();
        assert_eq!(result.facts.len(), 1);
        assert_eq!(result.facts[0].value, "redis");
    }

    #[test]
    fn strips_markdown_fences_the_model_added_anyway() {
        let raw = "here you go:\n```json\n{\"facts\": [], \"pattern_observations\": [\"studies in short bursts\"]}\n```\nhope that helps!";
        let result = parse_extraction(raw).unwrap();
        assert_eq!(result.pattern_observations, vec!["studies in short bursts"]);
    }

    #[test]
    fn parses_goals_with_defaults() {
        let raw = r#"{"facts": [], "goals": [{"title": "Ship the beta", "deadline": "2026-12-01", "progress": 0.2}, {"title": "Learn Rust"}]}"#;
        let result = parse_extraction(raw).unwrap();
        assert_eq!(result.goals.len(), 2);
        assert_eq!(result.goals[0].deadline.as_deref(), Some("2026-12-01"));
        assert_eq!(result.goals[0].progress, 0.2);
        assert_eq!(result.goals[1].importance, 0.5);
        assert!(!result.goals[1].done && !result.goals[1].dropped);
    }

    #[test]
    fn known_goals_are_listed_after_the_transcript() {
        let episodes = [Episode::new(memory::EpisodeRole::User, "made progress on the beta")];
        let text = transcript(&episodes, &["Ship the beta".to_string()]);
        assert!(text.starts_with("User: made progress on the beta"), "{text}");
        assert!(text.ends_with("- Ship the beta\n"), "{text}");
        assert!(!transcript(&episodes, &[]).contains("Known goals"));
    }

    #[test]
    fn missing_optional_fields_fall_back_to_defaults() {
        let raw = r#"{"facts": [{"subject": "user", "predicate": "editor", "value": "nvim"}]}"#;
        let result = parse_extraction(raw).unwrap();
        assert_eq!(result.facts[0].importance, 0.5);
        assert!(result.facts[0].context.is_none());
    }

    #[test]
    fn into_candidate_carries_every_field_across_the_seam() {
        let extracted = ExtractedFact {
            subject: "user".into(),
            predicate: "primary_database".into(),
            value: "redis".into(),
            context: Some("at Acme Corp".into()),
            importance: 0.8,
            change_kind: ChangeKind::Evolution,
        };
        let candidate = extracted.into_candidate();
        assert_eq!(candidate.subject, "user");
        assert_eq!(candidate.value, "redis");
        assert_eq!(candidate.context.as_deref(), Some("at Acme Corp"));
        assert_eq!(candidate.importance, 0.8);
    }
}
