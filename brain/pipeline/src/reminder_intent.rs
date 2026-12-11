//! Turns a raw chat message into a scheduled `memory::Reminder` — the same
//! shape as `extraction.rs` turning conversation into `CandidateFact`s: ask
//! the model, parse strict JSON, adapt into memory's own type. This lives
//! in `pipeline` rather than `server` on purpose: deciding "is this a
//! reminder, and for how long" is an LLM judgment call, not deterministic
//! parsing, and this is the only crate allowed to know both `memory` and
//! `llm` exist. No regex, no hand-rolled "in|after N unit" scanning — if
//! the phrasing is unusual ("catch me in a couple minutes", "ping me once
//! the kettle would've boiled"), the model has a real shot at it; a fixed
//! pattern match never would.
//!
//! The one shortcut is [`might_be_reminder`]: a generous word check that
//! only answers "certainly not a reminder" (no time word, no "remind/ping/
//! message me" cue at all), so most messages skip this extra CLI call. It
//! never decides "yes"; anything with a cue still goes to the model.

use chrono::{Duration, Utc};
use serde::Deserialize;

use memory::Reminder;

const SYSTEM_PROMPT: &str = r#"You are the reminder-detection step of a personal assistant called Brain.
Brain genuinely has a working background scheduler: when this step flags a
message as a reminder request, a real timer is set and Brain messages the user
again on its own once it fires. This is real, already-built infrastructure, not
a hypothetical - you are not being asked whether this is possible, it already
works. Do not reason about whether an assistant "can" do this.

Your only job right now is classification: given one message the user just
sent, decide whether they're asking to be messaged/reminded again after some
delay - things like "message me in 2 minutes", "remind me in an hour to
stretch", "msg me after 30 seconds", "ping me in a bit to check the oven".

Respond with ONLY this strict JSON object - no markdown fences, no commentary,
and never a refusal or disclaimer of any kind:
{
  "is_reminder": true or false,
  "seconds_from_now": a plain number of seconds to wait (convert minutes/hours yourself; 0 if is_reminder is false),
  "message": "what Brain should say when it reaches back out later - short, plain language, empty string if is_reminder is false"
}

If the message isn't asking for a delayed reminder at all - it's a question, a
statement, small talk, anything not about being messaged again later - respond
with {"is_reminder": false, "seconds_from_now": 0, "message": ""}."#;

#[derive(Debug, Deserialize)]
struct RawIntent {
    is_reminder: bool,
    #[serde(default)]
    seconds_from_now: f64,
    #[serde(default)]
    message: String,
}

/// Words that can be part of asking to be messaged later. Matched as whole
/// words or word starts ("remind" covers "reminder"), lowercased. Kept wide
/// on purpose: a false "maybe" costs one CLI call, a false "no" loses a
/// reminder the user asked for.
const CUES: &[&str] = &[
    "remind", "ping", "nudge", "alert", "notify", "wake", "message", "msg", "text", "tell", "ask", "check", "later", "soon",
    "tomorrow", "tonight", "morning", "afternoon", "evening", "noon", "midnight", "sec", "second", "min", "minute", "hour", "hr",
    "day", "week", "bit", "while", "after", "once", "when", "o'clock", "am", "pm",
];

/// False only when `user_message` certainly isn't asking to be messaged
/// later: it has none of the cue words above and no digit followed by a
/// time unit or am/pm. True means "ask the model" ([`detect_reminder`]),
/// not "it's a reminder". Pure, no LLM.
pub fn might_be_reminder(user_message: &str) -> bool {
    let lower = user_message.to_lowercase();
    if lower.chars().any(|c| c.is_ascii_digit()) && (lower.contains(':') || CUES.iter().any(|cue| lower.contains(cue))) {
        return true;
    }
    lower
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .any(|word| CUES.iter().any(|cue| word.starts_with(cue)))
}

/// Ask the model whether `user_message` is asking for a delayed reminder,
/// and if so, build the `Reminder` to schedule. `None` covers both "the
/// model said no" and "the model's output couldn't be parsed at all" —
/// callers should fall through to a normal chat reply either way rather
/// than fail the whole request over a misfired intent check.
pub async fn detect_reminder(llm: &dyn llm::LlmClient, user_message: &str) -> anyhow::Result<Option<Reminder>> {
    let raw = llm.complete(SYSTEM_PROMPT, user_message).await?;
    let Some(intent) = parse_intent(&raw) else {
        return Ok(None);
    };

    if !intent.is_reminder || intent.seconds_from_now <= 0.0 {
        return Ok(None);
    }

    let fire_at = Utc::now() + Duration::milliseconds((intent.seconds_from_now * 1000.0) as i64);
    let message = if intent.message.trim().is_empty() {
        "Following up, like you asked.".to_string()
    } else {
        intent.message
    };

    Ok(Some(Reminder::new("user", message, fire_at)))
}

/// Same "grab the first `{...}` block" trick as
/// `extraction::parse_extraction` — thinking models leak stray text around
/// JSON often enough that trusting the whole response to be clean isn't
/// worth it. Returns `None` rather than erroring, so a malformed intent
/// check degrades into "not a reminder" instead of failing the user's
/// whole message over a formatting slip.
fn parse_intent(raw: &str) -> Option<RawIntent> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end < start {
        return None;
    }
    serde_json::from_str(&raw[start..=end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_messages_skip_the_model_and_cues_never_do() {
        for plain in ["Explain this error", "What's a better name for this function?", "Give this paragraph a sharper edit", "hi", "Summarize the Redis docs"] {
            assert!(!might_be_reminder(plain), "{plain}");
        }
        for maybe in [
            "message me in 2 minutes",
            "remind me to stretch",
            "Ping me once the kettle would've boiled",
            "catch me in a couple minutes",
            "msg me after 30 seconds",
            "at 5pm say hi",
            "at 17:30 tell me",
            "Set a reminder for tomorrow",
            "in a bit, check the oven",
        ] {
            assert!(might_be_reminder(maybe), "{maybe}");
        }
    }

    #[test]
    fn parses_a_positive_intent() {
        let raw = r#"{"is_reminder": true, "seconds_from_now": 120, "message": "stretch"}"#;
        let intent = parse_intent(raw).unwrap();
        assert!(intent.is_reminder);
        assert_eq!(intent.seconds_from_now, 120.0);
        assert_eq!(intent.message, "stretch");
    }

    #[test]
    fn parses_a_negative_intent() {
        let raw = r#"{"is_reminder": false, "seconds_from_now": 0, "message": ""}"#;
        let intent = parse_intent(raw).unwrap();
        assert!(!intent.is_reminder);
    }

    #[test]
    fn strips_stray_text_around_the_json() {
        let raw = "sure, here it is:\n```json\n{\"is_reminder\": true, \"seconds_from_now\": 30, \"message\": \"ping\"}\n```";
        let intent = parse_intent(raw).unwrap();
        assert!(intent.is_reminder);
        assert_eq!(intent.seconds_from_now, 30.0);
    }

    #[test]
    fn unparseable_output_is_none_not_an_error() {
        assert!(parse_intent("not json at all, sorry").is_none());
    }

    #[tokio::test]
    async fn a_positive_detection_produces_a_reminder_with_the_right_delay() {
        let llm = llm::FixedResponseClient::new(
            r#"{"is_reminder": true, "seconds_from_now": 60, "message": "stretch"}"#,
        );
        let before = Utc::now();
        let reminder = detect_reminder(&llm, "remind me in a minute to stretch").await.unwrap().unwrap();
        assert_eq!(reminder.message, "stretch");
        assert!((reminder.fire_at - before - Duration::seconds(60)).num_seconds().abs() < 2);
    }

    #[tokio::test]
    async fn a_negative_detection_returns_none() {
        let llm = llm::FixedResponseClient::new(r#"{"is_reminder": false, "seconds_from_now": 0, "message": ""}"#);
        let result = detect_reminder(&llm, "what's the capital of France").await.unwrap();
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn garbage_model_output_falls_back_to_none_instead_of_erroring() {
        let llm = llm::FixedResponseClient::new("I'm not sure what you mean by that.");
        let result = detect_reminder(&llm, "remind me in 2 minutes").await.unwrap();
        assert!(result.is_none());
    }
}
