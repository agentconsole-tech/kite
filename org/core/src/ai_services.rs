//! A company's quick AI services (`companies/decision-models`,
//! `companies/fast-responses`; `server/src/services/decision-models.ts`,
//! `fast-response-*.ts`). Pure: settings, the registered decision features,
//! the prompts, and strict parsing of what comes back.
//!
//! Both run on a **quick model**: one plain text call of the founder's agent
//! CLI (no tools, no session; `org-engine::ports::QuickModel`), not an agent run.
//!
//! - **Decision model**: small structured choices a feature asks for. A
//!   feature must be registered here ("a registered decision
//!   feature is required"), and a background feature only runs when the
//!   company allows background use. An answer that doesn't parse is a
//!   failure, never a guess, and the caller falls back to its old rule.
//! - **Fast responses** (experimental): a one-line acknowledgement posted
//!   in a conversation while the agent works. It's a receipt, not work: it
//!   never reaches the agent's prompt, and one that would arrive after the
//!   agent's real reply is dropped.

use serde::{Deserialize, Serialize};

use crate::{OrgError, Result};

/// Marks a fast acknowledgement among a conversation's System comments.
pub const FAST_MARK: &str = "⚡ ";
/// Longest acknowledgement kept, in characters.
const MAX_ACK: usize = 280;

/// A company's settings for both services. Off until turned on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiSettings {
    pub decision_enabled: bool,
    /// Model name the CLI accepts (e.g. `haiku`); `None` = the CLI's default.
    pub decision_model: Option<String>,
    /// May features that run with nobody waiting (background) use it?
    pub decision_background: bool,
    pub fast_enabled: bool,
    pub fast_model: Option<String>,
}

/// One registered decision feature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionFeature {
    pub id: &'static str,
    pub label: &'static str,
    /// Runs with nobody waiting on it.
    pub background: bool,
}

/// The Settings test.
pub const FEATURE_TEST: &str = "settings.test";
/// Ask bar "ask anyone" with no primary agent: pick who answers.
pub const FEATURE_ASK_ROUTE: &str = "ask.route";

/// Every feature that may ask the decision model.
pub fn features() -> Vec<DecisionFeature> {
    vec![
        DecisionFeature {
            id: FEATURE_TEST,
            label: "Test from Company settings",
            background: false,
        },
        DecisionFeature {
            id: FEATURE_ASK_ROUTE,
            label: "Ask bar: choose who answers \"ask anyone\"",
            background: false,
        },
    ]
}

/// Why the decision model can't be used right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Unavailable {
    /// Not turned on for this company.
    Disabled,
    /// A background feature, and background use is off.
    BackgroundDisabled,
    /// No agent CLI to call on this Mac.
    NoModel,
    /// Not a registered feature.
    UnknownFeature,
}

impl Unavailable {
    /// The reason in words.
    pub fn explain(self) -> &'static str {
        match self {
            Unavailable::Disabled => "The decision model is off for this company",
            Unavailable::BackgroundDisabled => "Background use of the decision model is off",
            Unavailable::NoModel => "No agent CLI is available to answer",
            Unavailable::UnknownFeature => "That isn't a registered decision feature",
        }
    }
}

/// May `feature` use the decision model under `settings`?
pub fn admit(
    settings: &AiSettings,
    feature: &str,
    model_available: bool,
) -> std::result::Result<(), Unavailable> {
    let f = features()
        .into_iter()
        .find(|f| f.id == feature)
        .ok_or(Unavailable::UnknownFeature)?;
    if !settings.decision_enabled {
        return Err(Unavailable::Disabled);
    }
    if f.background && !settings.decision_background {
        return Err(Unavailable::BackgroundDisabled);
    }
    if !model_available {
        return Err(Unavailable::NoModel);
    }
    Ok(())
}

/// An agent the router can choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub name: String,
    pub role: String,
    pub capabilities: Option<String>,
}

/// The system and user prompt for routing `message` to one of `agents`.
pub fn route_prompt(message: &str, agents: &[Candidate]) -> (String, String) {
    let system = "You route a founder's message to the one agent best suited to answer it. Reply with JSON only: {\"agent\": \"<exact name from the list>\", \"reason\": \"<one short sentence>\"}. No other text.".to_string();
    let roster: Vec<String> = agents
        .iter()
        .map(|a| {
            format!(
                "- {} ({}){}",
                a.name,
                a.role,
                a.capabilities
                    .as_deref()
                    .map(|c| format!(": {c}"))
                    .unwrap_or_default()
            )
        })
        .collect();
    (
        system,
        format!(
            "Agents:\n{}\n\nMessage:\n{}",
            roster.join("\n"),
            message.trim()
        ),
    )
}

/// The first `{...}` object in a reply, parsed.
fn json_object(reply: &str) -> Option<serde_json::Value> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    serde_json::from_str(reply.get(start..=end)?).ok()
}

/// The chosen agent's id and the reason, if the reply names exactly one known agent.
pub fn parse_route(reply: &str, agents: &[Candidate]) -> Result<(String, String)> {
    let v = json_object(reply)
        .ok_or_else(|| OrgError::invalid("The decision model didn't answer in JSON"))?;
    let name = v
        .get("agent")
        .and_then(|n| n.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let reason = v
        .get("reason")
        .and_then(|r| r.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let hit = agents
        .iter()
        .find(|a| a.name.trim().to_lowercase() == name)
        .ok_or_else(|| {
            OrgError::invalid("The decision model named an agent that isn't on the list")
        })?;
    Ok((hit.id.clone(), reason))
}

/// The fixed Settings test: a known question with a known answer.
pub fn test_prompt() -> (String, String) {
    (
        "Reply with JSON only, no other text.".into(),
        "Which is larger, 7 or 12? Reply as {\"answer\": <number>}.".into(),
    )
}

/// Did the test come back right?
pub fn check_test(reply: &str) -> Result<String> {
    let v =
        json_object(reply).ok_or_else(|| OrgError::invalid("The model didn't answer in JSON"))?;
    match v.get("answer").and_then(|a| a.as_i64()) {
        Some(12) => Ok("Answered correctly in JSON".into()),
        Some(n) => Err(OrgError::invalid(format!(
            "The model answered {n}; expected 12"
        ))),
        None => Err(OrgError::invalid("The model's JSON had no answer")),
    }
}

/// The prompt for a fast acknowledgement from `agent` (name, role) to `message`.
pub fn ack_prompt(agent: &str, role: &str, message: &str) -> (String, String) {
    (
        format!("You are {agent}, a {role} agent. The founder just messaged you; your full answer will follow separately. Write one short acknowledgement (under 25 words) that shows you understood and says what you'll look at first. Don't answer the question, don't promise results, no greeting, no emoji."),
        message.trim().to_string(),
    )
}

/// A model's acknowledgement cleaned for posting: one paragraph, no wrapping
/// quotes, at most 280 characters. `None` when nothing usable is left.
pub fn clean_ack(reply: &str) -> Option<String> {
    let one: String = reply.split_whitespace().collect::<Vec<_>>().join(" ");
    let one = one
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '“' || c == '”')
        .trim()
        .to_string();
    if one.is_empty() {
        return None;
    }
    if one.chars().count() <= MAX_ACK {
        return Some(one);
    }
    let cut: String = one.chars().take(MAX_ACK - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agents() -> Vec<Candidate> {
        vec![
            Candidate {
                id: "a1".into(),
                name: "Ada".into(),
                role: "engineer".into(),
                capabilities: Some("backend, deploys".into()),
            },
            Candidate {
                id: "a2".into(),
                name: "Bo".into(),
                role: "cmo".into(),
                capabilities: None,
            },
        ]
    }

    #[test]
    fn features_must_be_registered_enabled_and_allowed() {
        let mut s = AiSettings::default();
        assert_eq!(
            admit(&s, FEATURE_ASK_ROUTE, true),
            Err(Unavailable::Disabled)
        );
        s.decision_enabled = true;
        assert_eq!(admit(&s, FEATURE_ASK_ROUTE, true), Ok(()));
        assert_eq!(
            admit(&s, FEATURE_ASK_ROUTE, false),
            Err(Unavailable::NoModel)
        );
        assert_eq!(admit(&s, "made.up", true), Err(Unavailable::UnknownFeature));
    }

    #[test]
    fn routing_takes_only_a_named_agent_from_the_list() {
        let (_, prompt) = route_prompt("Why did the deploy fail?", &agents());
        assert!(
            prompt.contains("- Ada (engineer): backend, deploys") && prompt.contains("deploy fail")
        );
        assert_eq!(
            parse_route(
                "Sure! {\"agent\": \"ada\", \"reason\": \"deploys\"}",
                &agents()
            )
            .unwrap(),
            ("a1".into(), "deploys".into())
        );
        assert!(parse_route("{\"agent\": \"Cy\"}", &agents()).is_err());
        assert!(parse_route("Ada", &agents()).is_err(), "no JSON, no guess");
    }

    #[test]
    fn the_test_has_one_right_answer() {
        assert!(check_test("{\"answer\": 12}").is_ok());
        assert!(check_test("{\"answer\": 7}")
            .unwrap_err()
            .to_string()
            .contains("expected 12"));
        assert!(check_test("twelve").is_err());
    }

    #[test]
    fn acknowledgements_are_one_short_paragraph() {
        assert_eq!(
            clean_ack("  \"On it —\n checking the logs.\"  ").as_deref(),
            Some("On it — checking the logs.")
        );
        assert_eq!(clean_ack("   "), None);
        let long = clean_ack(&"word ".repeat(100)).unwrap();
        assert!(long.chars().count() <= 280 && long.ends_with('…'));
        assert!(ack_prompt("Ada", "engineer", "hi")
            .0
            .contains("You are Ada"));
    }
}
