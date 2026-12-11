//! The conference room (`agent-chat/conference-room`;
//! `ui/src/pages/BoardChat.tsx`, `server/src/routes/board-chat.ts`): one thread
//! per company where the Board talks to several agents. Pure: who a message
//! is addressed to, and what each addressed agent is sent.
//!
//! Kite builds it on agent conversations: each addressed agent gets the
//! message (with the room's recent transcript) in its own conversation with
//! the Board, and its reply is copied into the room under its name. So an
//! agent answers with its usual tools and memory, and the room has no
//! execution of its own. Gated by the `experimental.conference-room` flag.

use crate::{OrgError, Result};

/// Recent room messages an agent is shown with a new one.
pub const TRANSCRIPT_LINES: usize = 12;
/// Longest message accepted, in characters.
pub const MAX_MESSAGE: usize = 8000;
/// Marks a conversation message that came from the conference room.
pub const ROOM_MARK: &str = "[Conference room]";

/// Agents named with `@Name` in `body` (longest names first, so "@Ada Lee"
/// isn't read as "@Ada"), in the order they appear, without repeats.
/// `agents` is (id, name).
pub fn addressed(body: &str, agents: &[(String, String)]) -> Vec<String> {
    let lower = body.to_lowercase();
    let mut sorted: Vec<&(String, String)> = agents.iter().collect();
    sorted.sort_by_key(|(_, n)| std::cmp::Reverse(n.chars().count()));
    let mut hits: Vec<(usize, String)> = Vec::new();
    let mut taken: Vec<(usize, usize)> = Vec::new();
    for (id, name) in sorted {
        let needle = format!("@{}", name.trim().to_lowercase());
        let mut from = 0;
        while let Some(pos) = lower[from..].find(&needle).map(|p| p + from) {
            let end = pos + needle.len();
            let boundary = lower[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric());
            if boundary && !taken.iter().any(|&(s, e)| pos < e && end > s) {
                taken.push((pos, end));
                if !hits.iter().any(|(_, h)| h == id) {
                    hits.push((pos, id.clone()));
                }
            }
            from = end;
        }
    }
    hits.sort_by_key(|(p, _)| *p);
    hits.into_iter().map(|(_, id)| id).collect()
}

/// Check a room message before it's posted.
pub fn check_message(body: &str) -> Result<&str> {
    let b = body.trim();
    if b.is_empty() {
        return Err(OrgError::invalid("Write something first"));
    }
    if b.chars().count() > MAX_MESSAGE {
        return Err(OrgError::invalid(format!(
            "A room message is limited to {MAX_MESSAGE} characters"
        )));
    }
    Ok(b)
}

/// What an addressed agent receives: the new message plus the room's recent
/// lines (`(speaker, text)`, oldest first), and how its reply is used.
pub fn agent_message(body: &str, transcript: &[(String, String)]) -> String {
    let recent: Vec<String> = transcript
        .iter()
        .rev()
        .take(TRANSCRIPT_LINES)
        .rev()
        .map(|(who, text)| format!("{who}: {}", text.replace('\n', " ")))
        .collect();
    let context = if recent.is_empty() {
        String::new()
    } else {
        format!("\n\nEarlier in the room:\n{}", recent.join("\n"))
    };
    format!("{ROOM_MARK} The Board wrote to the room:\n{}{context}\n\nYour reply is posted in the conference room under your name, so answer for everyone there.", body.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team() -> Vec<(String, String)> {
        vec![
            ("1".into(), "Ada".into()),
            ("2".into(), "Ada Lee".into()),
            ("3".into(), "Bo".into()),
        ]
    }

    #[test]
    fn mentions_pick_agents_in_order_longest_name_first() {
        assert_eq!(
            addressed("@bo and @Ada Lee, thoughts? @Bo again", &team()),
            ["3", "2"]
        );
        assert_eq!(addressed("@Ada please", &team()), ["1"]);
        assert!(addressed("@Adam isn't anyone; email bo@x.io", &team()).is_empty());
        assert!(addressed("no one", &team()).is_empty());
    }

    #[test]
    fn messages_are_checked_and_carry_the_room() {
        assert!(check_message("  ").is_err());
        assert!(check_message(&"x".repeat(MAX_MESSAGE + 1)).is_err());
        let transcript: Vec<(String, String)> = (0..20)
            .map(|i| ("You".to_string(), format!("line {i}")))
            .collect();
        let m = agent_message("Ship Friday?", &transcript);
        assert!(
            m.starts_with(ROOM_MARK)
                && m.contains("Ship Friday?")
                && m.contains("line 19")
                && !m.contains("line 7\n")
        );
        assert!(!agent_message("hi", &[]).contains("Earlier"));
    }
}
