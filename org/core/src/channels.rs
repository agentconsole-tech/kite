//! External chat channels (`chat-channels/*`): people message an
//! agent from Slack, Gmail, Telegram, a GitHub issue, Discord, Microsoft Teams
//! or iMessage, and the agent's reply
//! goes back to the same thread. Pure rules: which Composio action reads new
//! messages and which sends a reply for each provider, reading their results,
//! and who may talk to an agent. `org-store::channels` keeps the records and
//! `org-engine::channels` polls and sends.
//!
//! Kite differences (on purpose):
//! - **Through Composio and polled**, not provider webhooks: Kite runs on a
//!   laptop with no public URL, and Composio already holds the sign-ins (D16).
//!   **iMessage is local** ([`Provider::is_local`](crate::channels::Provider::is_local)): this Mac's Messages database is
//!   read (read-only; needs Full Disk Access) and replies go through the
//!   Messages app, by the engine's `LocalMessages` port.
//! - **Action names are defaults a channel can override.** They follow
//!   Composio's naming but haven't been checked against a live account; a
//!   wrong name shows up as the channel's last error.
//! - **Strangers are held.** A message from someone not yet allowed on the
//!   channel never reaches the agent; the Board allows or blocks them first.
//!
//! Each external thread is one Kite conversation with the channel's agent.
//! Inbound text is posted as a Kite note starting with [`INBOUND_MARK`](crate::channels::INBOUND_MARK), which
//! the conversation prompt keeps (other Kite notes are left out of it).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{OrgError, Result};

/// Start of a comment that carries an inbound channel message.
pub const INBOUND_MARK: &str = "📨 ";
/// Longest message body kept, in characters.
pub const MAX_BODY: usize = 8_000;
/// Most messages read per poll.
pub const FETCH_LIMIT: u32 = 50;

str_enum!(
    /// Where messages come from.
    Provider {
        Slack => "slack",
        Gmail => "gmail",
        Telegram => "telegram",
        /// Comments on one GitHub issue.
        Github => "github",
        /// One Discord channel, through a Composio Discord bot.
        Discord => "discord",
        /// One Microsoft Teams channel (`team-id/channel-id`).
        Teams => "teams",
        /// One iMessage conversation on this Mac (a phone number, email or group chat id).
        Imessage => "imessage",
    }
);

str_enum!(
    /// Whether a sender may talk to the channel's agent.
    IdentityStatus {
        Allowed => "allowed",
        /// Seen, waiting for the Board.
        Pending => "pending",
        Blocked => "blocked",
    }
);

str_enum!(
    /// A message's journey.
    MessageState {
        /// Inbound, delivered to the agent's conversation.
        Delivered => "delivered",
        /// Inbound from a sender who isn't allowed yet.
        Held => "held",
        /// Inbound from a blocked sender: kept, never delivered.
        Dropped => "dropped",
        /// Outbound, waiting to send.
        Pending => "pending",
        Sent => "sent",
        Failed => "failed",
    }
);

impl Provider {
    /// Display name.
    pub fn label(self) -> &'static str {
        match self {
            Provider::Slack => "Slack",
            Provider::Gmail => "Gmail",
            Provider::Telegram => "Telegram",
            Provider::Github => "GitHub",
            Provider::Discord => "Discord",
            Provider::Teams => "Microsoft Teams",
            Provider::Imessage => "iMessage",
        }
    }

    /// Read and sent on this Mac (not through Composio).
    pub fn is_local(self) -> bool {
        self == Provider::Imessage
    }

    /// The Composio toolkit the channel uses (`None` for a local provider).
    pub fn toolkit(self) -> &'static str {
        match self {
            Provider::Discord => "discordbot",
            Provider::Teams => "microsoft_teams",
            other => other.as_str(),
        }
    }

    /// Default action that reads new messages.
    pub fn default_fetch_action(self) -> &'static str {
        match self {
            Provider::Slack => "SLACK_FETCH_CONVERSATION_HISTORY",
            Provider::Gmail => "GMAIL_FETCH_EMAILS",
            Provider::Telegram => "TELEGRAM_GET_UPDATES",
            Provider::Github => "GITHUB_LIST_ISSUE_COMMENTS",
            Provider::Discord => "DISCORDBOT_LIST_MESSAGES",
            Provider::Teams => "MICROSOFT_TEAMS_TEAMS_LIST_CHANNEL_MESSAGES",
            Provider::Imessage => "local:messages.read",
        }
    }

    /// Default action that sends a reply.
    pub fn default_send_action(self) -> &'static str {
        match self {
            Provider::Slack => "SLACK_SEND_MESSAGE",
            Provider::Gmail => "GMAIL_REPLY_TO_THREAD",
            Provider::Telegram => "TELEGRAM_SEND_MESSAGE",
            Provider::Github => "GITHUB_CREATE_AN_ISSUE_COMMENT",
            Provider::Discord => "DISCORDBOT_CREATE_MESSAGE",
            Provider::Teams => "MICROSOFT_TEAMS_REPLY_TO_CHANNEL_MESSAGE",
            Provider::Imessage => "local:messages.send",
        }
    }

    /// What `target` means for this provider, for the setup form.
    pub fn target_hint(self) -> &'static str {
        match self {
            Provider::Slack => "Channel ID, e.g. C0123ABCD",
            Provider::Gmail => "Gmail search, e.g. label:support is:unread",
            Provider::Telegram => "Chat ID (blank = any chat with the bot)",
            Provider::Github => "Issue, e.g. owner/repo#42",
            Provider::Discord => "Channel ID, e.g. 1234567890123456789",
            Provider::Teams => "Team ID/channel ID, e.g. 0f1e…/19:abc…@thread.tacv2",
            Provider::Imessage => "Phone number, email, or group chat id (chat…)",
        }
    }
}

/// One provider as the setup form shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInfo {
    pub id: Provider,
    pub label: String,
    pub target_hint: String,
    pub fetch_action: String,
    pub send_action: String,
    /// How it's set up, in words.
    pub setup: String,
}

/// Every provider, for the setup form.
pub fn providers() -> Vec<ProviderInfo> {
    Provider::ALL
        .iter()
        .map(|p| ProviderInfo {
            id: *p,
            label: p.label().into(),
            target_hint: p.target_hint().into(),
            fetch_action: p.default_fetch_action().into(),
            send_action: p.default_send_action().into(),
            setup: if p.is_local() {
                "Reads this Mac's Messages and replies through the Messages app. macOS asks once for Full Disk Access (to read) and to let Kite control Messages (to send). Only the conversation you name is read.".into()
            } else {
                format!("Reads with {} and replies with {} through Composio. Sign in to {} in Org → Connectors first.", p.default_fetch_action(), p.default_send_action(), p.label())
            },
        })
        .collect()
}

/// Checks a channel's target for its provider.
pub fn check_target(provider: Provider, target: &str) -> Result<()> {
    let t = target.trim();
    let ok = match provider {
        Provider::Slack => !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric()),
        Provider::Gmail => !t.is_empty(),
        Provider::Telegram => {
            t.is_empty()
                || t.trim_start_matches('-')
                    .chars()
                    .all(|c| c.is_ascii_digit())
        }
        Provider::Github => parse_issue(t).is_some(),
        Provider::Discord => !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()),
        Provider::Teams => t.split_once('/').is_some_and(|(team, chan)| {
            !team.is_empty() && !chan.is_empty() && !t.contains(char::is_whitespace)
        }),
        // Never blank: that would read every conversation on this Mac.
        Provider::Imessage => !t.is_empty() && t.len() <= 200 && !t.contains(char::is_control),
    };
    if ok {
        Ok(())
    } else {
        Err(OrgError::invalid(format!(
            "That isn't a {} target: {}",
            provider.label(),
            provider.target_hint()
        )))
    }
}

fn parse_issue(t: &str) -> Option<(&str, &str, u64)> {
    let (repo, num) = t.split_once('#')?;
    let (owner, name) = repo.split_once('/')?;
    let n = num.parse().ok()?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/')).then_some((owner, name, n))
}

/// Arguments for the fetch action. `cursor` is the provider's position from
/// the last poll (Slack ts, Gmail epoch seconds, Telegram update id, GitHub ISO time).
pub fn fetch_args(provider: Provider, target: &str, cursor: Option<&str>) -> Value {
    match provider {
        Provider::Slack => {
            let mut a = json!({ "channel": target.trim(), "limit": FETCH_LIMIT });
            if let Some(c) = cursor {
                a["oldest"] = json!(c);
            }
            a
        }
        Provider::Gmail => {
            let q = match cursor {
                Some(c) => format!("{} after:{c}", target.trim()),
                None => target.trim().to_string(),
            };
            // (`target` may already be `gmail_query`'s widened search.)
            json!({ "query": q, "max_results": FETCH_LIMIT, "include_payload": true })
        }
        Provider::Telegram => {
            let mut a = json!({ "limit": FETCH_LIMIT });
            if let Some(c) = cursor.and_then(|c| c.parse::<i64>().ok()) {
                a["offset"] = json!(c + 1);
            }
            a
        }
        Provider::Github => {
            let (owner, repo, n) = parse_issue(target.trim()).unwrap_or(("", "", 0));
            let mut a =
                json!({ "owner": owner, "repo": repo, "issue_number": n, "per_page": FETCH_LIMIT });
            if let Some(c) = cursor {
                a["since"] = json!(c);
            }
            a
        }
        Provider::Discord => {
            let mut a = json!({ "channel_id": target.trim(), "limit": FETCH_LIMIT });
            if let Some(c) = cursor.filter(|c| !c.is_empty()) {
                a["after"] = json!(c);
            }
            a
        }
        Provider::Teams => {
            let (team, chan) = target.trim().split_once('/').unwrap_or(("", ""));
            json!({ "team_id": team, "channel_id": chan, "top": FETCH_LIMIT })
        }
        Provider::Imessage => {
            json!({ "target": target.trim(), "after_rowid": cursor.and_then(|c| c.parse::<i64>().ok()), "limit": FETCH_LIMIT })
        }
    }
}

/// One message read from a provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inbound {
    /// The provider's id for the message (dedup key).
    pub external_id: String,
    /// The thread it belongs to (Slack thread ts, Gmail thread id, Telegram
    /// chat id, the issue).
    pub thread: String,
    pub sender_id: String,
    pub sender_name: String,
    pub text: String,
    /// Where the next poll starts.
    pub cursor: String,
    /// File names the message carried.
    pub files: Vec<String>,
    /// Where each file can be fetched from (same order as `files`).
    #[serde(default)]
    pub file_refs: Vec<InboundFile>,
    /// Sent by a bot (ours included): never delivered back to the agent.
    pub from_bot: bool,
}

/// Where an inbound file's bytes are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum FileSource {
    /// A file on this Mac (iMessage).
    Local { path: String },
    /// A link anyone holding it can download (Discord's CDN).
    Url { url: String },
    /// A Gmail attachment, fetched through Composio.
    Gmail {
        message_id: String,
        attachment_id: String,
    },
    /// Known by name only: this provider's files can't be fetched here.
    Unavailable,
}

/// One file an inbound message carried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboundFile {
    pub name: String,
    pub source: FileSource,
}

str_enum!(
    /// A channel file's journey.
    FileState {
        /// Its message is held: waits for the sender to be allowed.
        Waiting => "waiting",
        Pending => "pending",
        /// In the conversation's attachments (inbound) or sent (outbound).
        Transferred => "transferred",
        Failed => "failed",
        /// This provider's files can't be moved here; the reason is kept.
        Unsupported => "unsupported",
    }
);

/// Composio action that fetches a Gmail attachment.
pub const GMAIL_ATTACHMENT_ACTION: &str = "GMAIL_GET_ATTACHMENT";

/// Why a provider can't move files in `inbound` (true) or outbound direction; `None` = it can.
pub fn file_unsupported(provider: Provider, inbound: bool) -> Option<&'static str> {
    match (provider, inbound) {
        (Provider::Imessage, _) | (Provider::Discord, true) | (Provider::Gmail, true) => None,
        (Provider::Slack, true) => Some("Slack files need the workspace's own token to download; Composio doesn't hand them over"),
        (Provider::Telegram, true) => Some("Telegram files need the bot token to download; Composio doesn't hand them over"),
        (Provider::Teams, true) => Some("Teams files live in SharePoint and need their own sign-in"),
        (Provider::Github, true) => Some("GitHub comments link files instead of attaching them"),
        (_, false) => Some("Sending files through Composio isn't supported yet; only the text was sent"),
    }
}

/// Arguments for [`GMAIL_ATTACHMENT_ACTION`].
pub fn gmail_attachment_args(message_id: &str, attachment_id: &str, file_name: &str) -> Value {
    json!({ "message_id": message_id, "attachment_id": attachment_id, "file_name": file_name, "user_id": "me" })
}

/// What a fetch-attachment answer holds: the bytes, or a link to download them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentPayload {
    Bytes(Vec<u8>),
    Url(String),
}

/// Reads an attachment answer: base64 (standard or URL-safe) under `data`,
/// or a download link under `s3url` / `url` / `downloadUrl`, anywhere in it.
pub fn attachment_payload(body: &Value) -> Option<AttachmentPayload> {
    match body {
        Value::Object(map) => {
            if let Some(d) = map
                .get("data")
                .and_then(Value::as_str)
                .and_then(base64_decode)
            {
                return Some(AttachmentPayload::Bytes(d));
            }
            if let Some(u) = ["s3url", "downloadUrl", "url"]
                .iter()
                .find_map(|k| map.get(*k).and_then(Value::as_str))
                .filter(|u| u.starts_with("https://"))
            {
                return Some(AttachmentPayload::Url(u.to_string()));
            }
            map.values().find_map(attachment_payload)
        }
        Value::Array(a) => a.iter().find_map(attachment_payload),
        _ => None,
    }
}

/// Decodes base64, standard or URL-safe, padded or not; `None` if it isn't base64.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = s
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
        .collect();
    if clean.len() < 4 || clean.len() % 4 == 1 {
        return None;
    }
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        })
    };
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// A file name safe to save: the last path part, no control characters, not empty.
pub fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let cleaned: String = base.chars().filter(|c| !c.is_control()).take(120).collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "file".into()
    } else {
        cleaned
    }
}

/// The first array found under any of `keys`, searching nested objects and
/// arrays (Composio wraps action results in a few layers).
fn find_array<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Vec<Value>> {
    match v {
        Value::Object(map) => {
            for k in keys {
                if let Some(Value::Array(a)) = map.get(*k) {
                    return Some(a);
                }
            }
            map.values().find_map(|x| find_array(x, keys))
        }
        Value::Array(a) => a.iter().find_map(|x| find_array(x, keys)),
        _ => None,
    }
}

fn s(v: &Value, path: &[&str]) -> String {
    let mut cur = v;
    for p in path {
        cur = match cur.get(*p) {
            Some(x) => x,
            None => return String::new(),
        };
    }
    match cur {
        Value::String(x) => x.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// File refs from a provider's list of file objects: the name under `name_key`, the source from `source`.
fn refs(
    list: Option<&Value>,
    name_key: &str,
    source: impl Fn(&Value) -> FileSource,
) -> Vec<InboundFile> {
    list.and_then(Value::as_array)
        .map(|f| {
            f.iter()
                .filter(|x| !s(x, &[name_key]).is_empty())
                .map(|x| InboundFile {
                    name: safe_file_name(&s(x, &[name_key])),
                    source: source(x),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn clip(t: &str) -> String {
    t.trim().chars().take(MAX_BODY).collect()
}

/// Messages in a fetch result, oldest first. Items it can't read are skipped.
pub fn parse_fetch(provider: Provider, target: &str, body: &Value) -> Vec<Inbound> {
    let mut out: Vec<Inbound> = match provider {
        Provider::Slack => find_array(body, &["messages"])
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let ts = s(m, &["ts"]);
                (!ts.is_empty()).then(|| Inbound {
                    thread: Some(s(m, &["thread_ts"]))
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| ts.clone()),
                    sender_id: s(m, &["user"]),
                    sender_name: Some(s(m, &["user_name"]))
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| s(m, &["user"])),
                    text: clip(&s(m, &["text"])),
                    cursor: ts.clone(),
                    files: m
                        .get("files")
                        .and_then(Value::as_array)
                        .map(|f| {
                            f.iter()
                                .map(|x| s(x, &["name"]))
                                .filter(|n| !n.is_empty())
                                .collect()
                        })
                        .unwrap_or_default(),
                    file_refs: refs(m.get("files"), "name", |_| FileSource::Unavailable),
                    from_bot: m.get("bot_id").is_some_and(|b| !b.is_null())
                        || s(m, &["subtype"]) == "bot_message",
                    external_id: ts,
                })
            })
            .collect(),
        Provider::Gmail => find_array(body, &["messages"])
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = Some(s(m, &["messageId"]))
                    .filter(|x| !x.is_empty())
                    .unwrap_or_else(|| s(m, &["id"]));
                (!id.is_empty()).then(|| {
                    let sender = s(m, &["sender"]);
                    let email = sender
                        .rsplit_once('<')
                        .map(|(_, e)| e.trim_end_matches('>').to_string())
                        .unwrap_or_else(|| sender.clone());
                    let at = s(m, &["messageTimestamp"]);
                    let secs = chrono::DateTime::parse_from_rfc3339(&at)
                        .map(|d| d.timestamp().to_string())
                        .unwrap_or(at);
                    Inbound {
                        thread: Some(s(m, &["threadId"]))
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| id.clone()),
                        sender_name: sender
                            .split('<')
                            .next()
                            .unwrap_or(&sender)
                            .trim()
                            .trim_matches('"')
                            .to_string(),
                        sender_id: email.to_lowercase(),
                        text: clip(
                            &Some(s(m, &["messageText"]))
                                .filter(|t| !t.is_empty())
                                .unwrap_or_else(|| s(m, &["preview", "body"])),
                        ),
                        cursor: secs,
                        files: m
                            .get("attachmentList")
                            .and_then(Value::as_array)
                            .map(|f| {
                                f.iter()
                                    .map(|x| s(x, &["filename"]))
                                    .filter(|n| !n.is_empty())
                                    .collect()
                            })
                            .unwrap_or_default(),
                        file_refs: refs(m.get("attachmentList"), "filename", |x| {
                            match s(x, &["attachmentId"]) {
                                a if a.is_empty() => FileSource::Unavailable,
                                a => FileSource::Gmail {
                                    message_id: id.clone(),
                                    attachment_id: a,
                                },
                            }
                        }),
                        from_bot: false,
                        external_id: id,
                    }
                })
            })
            .collect(),
        Provider::Telegram => find_array(body, &["result", "updates"])
            .into_iter()
            .flatten()
            .filter_map(|u| {
                let update = s(u, &["update_id"]);
                let m = u.get("message")?;
                let chat = s(m, &["chat", "id"]);
                let wanted = target.trim().is_empty() || chat == target.trim();
                (!update.is_empty() && wanted).then(|| Inbound {
                    external_id: format!("{chat}:{}", s(m, &["message_id"])),
                    thread: chat,
                    sender_id: s(m, &["from", "id"]),
                    sender_name: [s(m, &["from", "first_name"]), s(m, &["from", "last_name"])]
                        .join(" ")
                        .trim()
                        .to_string(),
                    text: clip(&s(m, &["text"])),
                    cursor: update,
                    files: m
                        .get("document")
                        .map(|d| vec![s(d, &["file_name"])])
                        .unwrap_or_default(),
                    file_refs: m
                        .get("document")
                        .map(|d| {
                            vec![InboundFile {
                                name: s(d, &["file_name"]),
                                source: FileSource::Unavailable,
                            }]
                        })
                        .unwrap_or_default(),
                    from_bot: m
                        .pointer("/from/is_bot")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })
            })
            .collect(),
        Provider::Github => find_array(body, &["comments", "data", "items"])
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let id = s(c, &["id"]);
                (!id.is_empty()).then(|| Inbound {
                    external_id: id,
                    thread: target.trim().to_string(),
                    sender_id: s(c, &["user", "login"]),
                    sender_name: s(c, &["user", "login"]),
                    text: clip(&s(c, &["body"])),
                    cursor: Some(s(c, &["updated_at"]))
                        .filter(|x| !x.is_empty())
                        .unwrap_or_else(|| s(c, &["created_at"])),
                    files: Vec::new(),
                    file_refs: Vec::new(),
                    from_bot: s(c, &["user", "type"]) == "Bot",
                })
            })
            .collect(),
        Provider::Discord => find_array(body, &["messages", "data"])
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = s(m, &["id"]);
                (!id.is_empty()).then(|| Inbound {
                    thread: Some(s(m, &["message_reference", "message_id"]))
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| id.clone()),
                    sender_id: s(m, &["author", "id"]),
                    sender_name: Some(s(m, &["author", "global_name"]))
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| s(m, &["author", "username"])),
                    text: clip(&s(m, &["content"])),
                    cursor: id.clone(),
                    files: m
                        .get("attachments")
                        .and_then(Value::as_array)
                        .map(|f| {
                            f.iter()
                                .map(|x| s(x, &["filename"]))
                                .filter(|n| !n.is_empty())
                                .collect()
                        })
                        .unwrap_or_default(),
                    file_refs: refs(m.get("attachments"), "filename", |x| match s(x, &["url"]) {
                        u if u.starts_with("https://") => FileSource::Url { url: u },
                        _ => FileSource::Unavailable,
                    }),
                    from_bot: m
                        .pointer("/author/bot")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    external_id: id,
                })
            })
            .collect(),
        Provider::Teams => find_array(body, &["value", "messages"])
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = s(m, &["id"]);
                let at = s(m, &["createdDateTime"]);
                let html = s(m, &["body", "content"]);
                (!id.is_empty() && s(m, &["messageType"]) != "systemEventMessage").then(|| {
                    Inbound {
                        thread: Some(s(m, &["replyToId"]))
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| id.clone()),
                        sender_id: s(m, &["from", "user", "id"]),
                        sender_name: s(m, &["from", "user", "displayName"]),
                        text: clip(&if s(m, &["body", "contentType"]) == "html" {
                            strip_html(&html)
                        } else {
                            html
                        }),
                        cursor: at,
                        files: m
                            .get("attachments")
                            .and_then(Value::as_array)
                            .map(|f| {
                                f.iter()
                                    .map(|x| s(x, &["name"]))
                                    .filter(|n| !n.is_empty())
                                    .collect()
                            })
                            .unwrap_or_default(),
                        file_refs: refs(m.get("attachments"), "name", |_| FileSource::Unavailable),
                        from_bot: m.pointer("/from/application").is_some_and(|a| !a.is_null()),
                        external_id: id,
                    }
                })
            })
            .collect(),
        Provider::Imessage => find_array(body, &["messages"])
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let rowid = s(m, &["rowid"]);
                (!rowid.is_empty()).then(|| Inbound {
                    external_id: Some(s(m, &["guid"]))
                        .filter(|g| !g.is_empty())
                        .unwrap_or_else(|| rowid.clone()),
                    thread: Some(s(m, &["chat"]))
                        .filter(|c| !c.is_empty())
                        .unwrap_or_else(|| s(m, &["handle"])),
                    sender_id: s(m, &["handle"]),
                    sender_name: s(m, &["handle"]),
                    text: clip(&s(m, &["text"])),
                    cursor: rowid,
                    files: m
                        .get("attachments")
                        .and_then(Value::as_array)
                        .map(|f| {
                            f.iter()
                                .filter_map(|x| x.as_str())
                                .map(|p| p.rsplit('/').next().unwrap_or(p).to_string())
                                .collect()
                        })
                        .unwrap_or_default(),
                    file_refs: m
                        .get("attachments")
                        .and_then(Value::as_array)
                        .map(|f| {
                            f.iter()
                                .filter_map(|x| x.as_str())
                                .map(|p| InboundFile {
                                    name: safe_file_name(p),
                                    source: FileSource::Local {
                                        path: p.to_string(),
                                    },
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    from_bot: m
                        .get("is_from_me")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })
            })
            .collect(),
    };
    out.retain(|m| !m.text.is_empty() || !m.files.is_empty());
    // Providers answer newest-first or oldest-first; deliver in time order.
    out.sort_by(|a, b| cursor_cmp(provider, &a.cursor, &b.cursor));
    out
}

/// Orders two cursors of the same provider.
pub fn cursor_cmp(provider: Provider, a: &str, b: &str) -> std::cmp::Ordering {
    match provider {
        Provider::Telegram | Provider::Gmail => a
            .parse::<f64>()
            .unwrap_or(0.0)
            .total_cmp(&b.parse::<f64>().unwrap_or(0.0)),
        Provider::Slack => a
            .parse::<f64>()
            .unwrap_or(0.0)
            .total_cmp(&b.parse::<f64>().unwrap_or(0.0)),
        Provider::Github | Provider::Teams => a.cmp(b),
        // Discord snowflakes and iMessage row ids: integers, compared as such.
        Provider::Discord | Provider::Imessage => a
            .parse::<u128>()
            .unwrap_or(0)
            .cmp(&b.parse::<u128>().unwrap_or(0)),
    }
}

/// Teams bodies are HTML: tags out, the common entities back, whitespace squeezed.
pub fn strip_html(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text of an iMessage `attributedBody` (a typedstream archive), for
/// messages whose `text` column is empty (newer macOS). Finds the first
/// `NSString` and reads its length-prefixed UTF-8; `None` if it isn't there.
pub fn imessage_attributed_text(blob: &[u8]) -> Option<String> {
    let at = blob.windows(8).position(|w| w == b"NSString")? + 8;
    // After the class name: a few marker bytes, then 0x2B ('+') and the length.
    let rest = &blob[at..];
    let plus = rest.iter().position(|b| *b == 0x2B)?;
    let mut i = plus + 1;
    let first = *rest.get(i)?;
    let len = match first {
        0x81 => {
            let n = u16::from_le_bytes([*rest.get(i + 1)?, *rest.get(i + 2)?]) as usize;
            i += 3;
            n
        }
        0x82 => {
            let n = u32::from_le_bytes([
                *rest.get(i + 1)?,
                *rest.get(i + 2)?,
                *rest.get(i + 3)?,
                *rest.get(i + 4)?,
            ]) as usize;
            i += 5;
            n
        }
        n => {
            i += 1;
            n as usize
        }
    };
    let bytes = rest.get(i..i + len)?;
    String::from_utf8(bytes.to_vec())
        .ok()
        .filter(|t| !t.trim().is_empty())
}

/// Arguments for the send action: a reply into `thread`.
pub fn send_args(
    provider: Provider,
    target: &str,
    thread: &str,
    text: &str,
    to: Option<&str>,
) -> Value {
    match provider {
        Provider::Slack => json!({ "channel": target.trim(), "text": text, "thread_ts": thread }),
        Provider::Gmail => {
            json!({ "thread_id": thread, "message_body": text, "recipient_email": to.unwrap_or("") })
        }
        Provider::Telegram => json!({ "chat_id": thread, "text": text }),
        Provider::Github => {
            let (owner, repo, n) = parse_issue(target.trim()).unwrap_or(("", "", 0));
            json!({ "owner": owner, "repo": repo, "issue_number": n, "body": text })
        }
        // A reply to the first message of the thread.
        Provider::Discord => {
            json!({ "channel_id": target.trim(), "content": text, "message_reference": { "message_id": thread } })
        }
        Provider::Teams => {
            let (team, chan) = target.trim().split_once('/').unwrap_or(("", ""));
            json!({ "team_id": team, "channel_id": chan, "message_id": thread, "content": text })
        }
        Provider::Imessage => json!({ "to": thread, "text": text }),
    }
}

/// The thread a new outbound email has until the provider names it.
pub const NEW_THREAD_PREFIX: &str = "new:";
/// Default action that starts a new email (Gmail).
pub const NEW_EMAIL_ACTION: &str = "GMAIL_SEND_EMAIL";
/// Longest subject.
pub const MAX_SUBJECT: usize = 200;

/// Checks a new email: one plain address, a subject, a body.
pub fn check_email(to: &str, subject: &str, body: &str) -> Result<()> {
    let to = to.trim();
    let ok_to = to.len() <= 254
        && !to.contains(char::is_whitespace)
        && !to.contains(['<', '>', ',', ';'])
        && to.split_once('@').is_some_and(|(u, d)| {
            !u.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.')
        });
    if !ok_to {
        return Err(OrgError::invalid(
            "Give one email address, like ann@example.com",
        ));
    }
    if subject.trim().is_empty()
        || subject.chars().count() > MAX_SUBJECT
        || subject.contains(['\r', '\n'])
    {
        return Err(OrgError::invalid(format!(
            "A subject is one line of up to {MAX_SUBJECT} characters"
        )));
    }
    if body.trim().is_empty() || body.chars().count() > MAX_BODY {
        return Err(OrgError::invalid(format!(
            "The email needs text, at most {MAX_BODY} characters"
        )));
    }
    Ok(())
}

/// A stable idempotency key for a new email from its content (a repeat click sends nothing new).
pub fn email_key(task_id: &str, to: &str, subject: &str, body: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(
        format!(
            "{task_id}\u{0}{}\u{0}{}\u{0}{body}",
            to.trim().to_lowercase(),
            subject.trim()
        )
        .as_bytes(),
    );
    format!(
        "auto-{}",
        h.iter()
            .take(12)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Arguments for [`NEW_EMAIL_ACTION`].
pub fn new_email_args(to: &str, subject: &str, body: &str) -> Value {
    json!({ "recipient_email": to.trim(), "subject": subject.trim(), "body": body })
}

/// The thread id a send answered with (Gmail `threadId`), searched anywhere in the result.
pub fn sent_thread_id(body: &Value) -> Option<String> {
    match body {
        Value::Object(map) => ["threadId", "thread_id"]
            .iter()
            .find_map(|k| {
                map.get(*k)
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| map.values().find_map(sent_thread_id)),
        Value::Array(a) => a.iter().find_map(sent_thread_id),
        _ => None,
    }
}

/// The Gmail search for a poll: the channel's own, plus mail from people this
/// channel emailed first, so their replies come back even outside the search.
pub fn gmail_query(target: &str, recipients: &[String]) -> String {
    if recipients.is_empty() {
        return target.trim().to_string();
    }
    let from: Vec<String> = recipients
        .iter()
        .take(10)
        .map(|r| format!("from:{}", r.trim()))
        .collect();
    format!("({}) OR ({})", target.trim(), from.join(" OR "))
}

/// What happens to a message from a sender with this status.
pub fn route(status: Option<IdentityStatus>) -> MessageState {
    match status {
        Some(IdentityStatus::Allowed) => MessageState::Delivered,
        Some(IdentityStatus::Blocked) => MessageState::Dropped,
        Some(IdentityStatus::Pending) | None => MessageState::Held,
    }
}

/// The comment an inbound message becomes in the agent's conversation.
pub fn inbound_comment(provider: Provider, m: &Inbound) -> String {
    let files = if m.files.is_empty() {
        String::new()
    } else {
        format!("\n(attached: {})", m.files.join(", "))
    };
    format!(
        "{INBOUND_MARK}{} via {}: {}{files}",
        if m.sender_name.is_empty() {
            &m.sender_id
        } else {
            &m.sender_name
        },
        provider.label(),
        m.text
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_are_checked_per_provider() {
        assert!(check_target(Provider::Slack, "C0123ABCD").is_ok());
        assert!(check_target(Provider::Slack, "#general").is_err());
        assert!(check_target(Provider::Github, "acme/api#42").is_ok());
        assert!(check_target(Provider::Github, "acme/api").is_err());
        assert!(check_target(Provider::Telegram, "").is_ok());
        assert!(check_target(Provider::Telegram, "-100123").is_ok());
        assert!(check_target(Provider::Gmail, " ").is_err());
    }

    #[test]
    fn slack_history_reads_threads_bots_and_order() {
        let body = json!({ "data": { "results": [{ "response": { "data": { "messages": [
            { "ts": "1700000002.0002", "user": "U2", "text": "and the logs?", "thread_ts": "1700000001.0001" },
            { "ts": "1700000001.0001", "user": "U1", "text": "Is the API down?" },
            { "ts": "1700000003.0003", "bot_id": "B1", "text": "I'm on it" },
            { "ts": "1700000004.0004", "user": "U1", "text": "" }
        ] } } }] } });
        let got = parse_fetch(Provider::Slack, "C1", &body);
        assert_eq!(got.len(), 3);
        assert_eq!(
            (got[0].external_id.as_str(), got[0].thread.as_str()),
            ("1700000001.0001", "1700000001.0001")
        );
        assert_eq!(
            got[1].thread, "1700000001.0001",
            "a thread reply keeps its thread"
        );
        assert!(got[2].from_bot);
        assert_eq!(
            fetch_args(Provider::Slack, "C1", Some("1700000004.0004"))["oldest"],
            "1700000004.0004"
        );
    }

    #[test]
    fn gmail_telegram_and_github_shapes() {
        let mail = json!({ "messages": [{ "messageId": "m1", "threadId": "t1", "sender": "Ann Lee <Ann@x.io>", "messageText": "Refund please", "messageTimestamp": "2026-11-07T10:00:00Z" }] });
        let m = &parse_fetch(Provider::Gmail, "label:support", &mail)[0];
        assert_eq!(
            (
                m.sender_id.as_str(),
                m.sender_name.as_str(),
                m.thread.as_str()
            ),
            ("ann@x.io", "Ann Lee", "t1")
        );
        assert_eq!(
            send_args(
                Provider::Gmail,
                "label:support",
                "t1",
                "Done",
                Some("ann@x.io")
            )["recipient_email"],
            "ann@x.io"
        );

        let tg = json!({ "result": [{ "update_id": 7, "message": { "message_id": 3, "chat": { "id": 55 }, "from": { "id": 9, "first_name": "Raj" }, "text": "hi" } },
                                     { "update_id": 8, "message": { "message_id": 4, "chat": { "id": 66 }, "from": { "id": 9 }, "text": "other chat" } }] });
        let got = parse_fetch(Provider::Telegram, "55", &tg);
        assert_eq!(got.len(), 1, "only the configured chat");
        assert_eq!(
            (got[0].external_id.as_str(), got[0].cursor.as_str()),
            ("55:3", "7")
        );
        assert_eq!(fetch_args(Provider::Telegram, "55", Some("7"))["offset"], 8);

        let gh = json!({ "data": [{ "id": 11, "body": "LGTM?", "user": { "login": "octo", "type": "User" }, "created_at": "2026-11-07T10:00:00Z" }] });
        let got = parse_fetch(Provider::Github, "acme/api#42", &gh);
        assert_eq!(
            (got[0].sender_id.as_str(), got[0].thread.as_str()),
            ("octo", "acme/api#42")
        );
        assert_eq!(
            send_args(Provider::Github, "acme/api#42", "acme/api#42", "Yes", None)["issue_number"],
            42
        );
    }

    #[test]
    fn only_allowed_senders_reach_the_agent() {
        assert_eq!(
            route(Some(IdentityStatus::Allowed)),
            MessageState::Delivered
        );
        assert_eq!(route(None), MessageState::Held);
        assert_eq!(route(Some(IdentityStatus::Pending)), MessageState::Held);
        assert_eq!(route(Some(IdentityStatus::Blocked)), MessageState::Dropped);
        let m = Inbound {
            external_id: "1".into(),
            thread: "t".into(),
            sender_id: "U1".into(),
            sender_name: "Ann".into(),
            text: "hi".into(),
            cursor: "1".into(),
            files: vec!["a.pdf".into()],
            file_refs: vec![],
            from_bot: false,
        };
        assert_eq!(
            inbound_comment(Provider::Slack, &m),
            "📨 Ann via Slack: hi\n(attached: a.pdf)"
        );
    }

    #[test]
    fn discord_teams_and_imessage_shapes() {
        assert!(
            check_target(Provider::Discord, "1234567890").is_ok()
                && check_target(Provider::Discord, "#general").is_err()
        );
        assert!(
            check_target(Provider::Teams, "team-1/19:abc@thread.tacv2").is_ok()
                && check_target(Provider::Teams, "team-1").is_err()
        );
        assert!(
            check_target(Provider::Imessage, "+15551234567").is_ok()
                && check_target(Provider::Imessage, " ").is_err(),
            "never every conversation"
        );

        let dc = json!({ "data": [
            { "id": "1000000000000000002", "content": "and staging?", "author": { "id": "7", "username": "raj" }, "message_reference": { "message_id": "1000000000000000001" } },
            { "id": "1000000000000000001", "content": "Is prod down?", "author": { "id": "7", "username": "raj", "global_name": "Raj" }, "attachments": [{ "filename": "log.txt" }] },
            { "id": "1000000000000000003", "content": "On it", "author": { "id": "9", "username": "kite", "bot": true } }
        ] });
        let got = parse_fetch(Provider::Discord, "42", &dc);
        assert_eq!(
            got.iter()
                .map(|m| m.external_id.as_str())
                .collect::<Vec<_>>(),
            [
                "1000000000000000001",
                "1000000000000000002",
                "1000000000000000003"
            ],
            "snowflake order"
        );
        assert_eq!(
            (got[0].sender_name.as_str(), got[0].files.clone()),
            ("Raj", vec!["log.txt".to_string()])
        );
        assert_eq!(got[1].thread, "1000000000000000001");
        assert!(got[2].from_bot);
        assert_eq!(
            fetch_args(Provider::Discord, "42", Some("1000000000000000003"))["after"],
            "1000000000000000003"
        );
        assert_eq!(
            send_args(
                Provider::Discord,
                "42",
                "1000000000000000001",
                "Fixed",
                None
            )["message_reference"]["message_id"],
            "1000000000000000001"
        );

        let teams = json!({ "value": [
            { "id": "m1", "createdDateTime": "2026-11-07T10:00:00Z", "messageType": "message", "from": { "user": { "id": "u1", "displayName": "Ann" } }, "body": { "contentType": "html", "content": "<p>Deploy &amp; <b>check</b></p>" } },
            { "id": "m0", "createdDateTime": "2026-11-07T09:00:00Z", "messageType": "systemEventMessage", "body": { "content": "joined" } }
        ] });
        let got = parse_fetch(Provider::Teams, "t/c", &teams);
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].text.as_str(), got[0].sender_name.as_str()),
            ("Deploy & check", "Ann")
        );
        assert_eq!(
            send_args(Provider::Teams, "t/c", "m1", "Done", None)["message_id"],
            "m1"
        );

        let im = json!({ "messages": [
            { "rowid": 12, "guid": "G2", "handle": "+1555", "text": "thanks", "is_from_me": false, "attachments": ["/Users/me/Library/Messages/Attachments/ab/photo.heic"] },
            { "rowid": 11, "guid": "G1", "handle": "+1555", "text": "my reply", "is_from_me": true }
        ] });
        let got = parse_fetch(Provider::Imessage, "+1555", &im);
        assert_eq!(
            (
                got[0].cursor.as_str(),
                got[0].thread.as_str(),
                got[0].from_bot
            ),
            ("11", "+1555", true),
            "my own messages never go to the agent"
        );
        assert_eq!(got[1].files, ["photo.heic"]);
        assert_eq!(
            send_args(Provider::Imessage, "+1555", "+1555", "ok", None),
            json!({ "to": "+1555", "text": "ok" })
        );
        assert!(Provider::Imessage.is_local() && !Provider::Slack.is_local());
    }

    #[test]
    fn imessage_bodies_from_typedstream() {
        let mut blob = b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@\x84\x84\x84\x12NSAttributedString\x00\x84\x84\x08NSObject\x00\x85\x92\x84\x84\x84\x08NSString\x01\x94\x84\x01+".to_vec();
        blob.push(5);
        blob.extend_from_slice(b"hello");
        blob.extend_from_slice(b"\x86\x84");
        assert_eq!(imessage_attributed_text(&blob).as_deref(), Some("hello"));
        assert_eq!(imessage_attributed_text(b"nothing here"), None);
        assert_eq!(strip_html("<div>a&nbsp;&lt;b&gt;</div>"), "a <b>");
    }

    #[test]
    fn new_emails_are_checked_and_find_their_thread() {
        assert!(check_email("ann@example.com", "Your refund", "Done.").is_ok());
        for (to, subj) in [
            ("ann", "x"),
            ("a@b@c", "x"),
            ("a@x.io, b@y.io", "x"),
            ("Ann <a@x.io>", "x"),
            ("a@x.io", "two\nlines"),
            ("a@x.io", " "),
        ] {
            assert!(check_email(to, subj, "hi").is_err(), "{to:?} {subj:?}");
        }
        assert!(check_email("a@x.io", "s", " ").is_err());
        assert_eq!(
            new_email_args(" a@x.io ", " Hi ", "Body")["recipient_email"],
            "a@x.io"
        );
        assert_eq!(
            sent_thread_id(
                &json!({ "data": { "response_data": { "id": "m9", "threadId": "t9" } } })
            )
            .as_deref(),
            Some("t9")
        );
        assert_eq!(sent_thread_id(&json!({ "ok": true })), None);
        assert_eq!(gmail_query("label:support", &[]), "label:support");
        assert_eq!(
            gmail_query("label:support", &["a@x.io".into(), "b@y.io".into()]),
            "(label:support) OR (from:a@x.io OR from:b@y.io)"
        );
    }

    #[test]
    fn files_say_where_their_bytes_are() {
        let dc = json!({ "data": [{ "id": "1", "content": "", "author": { "id": "7" }, "attachments": [{ "filename": "../../etc/log.txt", "url": "https://cdn.discordapp.com/a/log.txt" }] }] });
        let m = &parse_fetch(Provider::Discord, "1", &dc)[0];
        assert_eq!(
            m.file_refs,
            vec![InboundFile {
                name: "log.txt".into(),
                source: FileSource::Url {
                    url: "https://cdn.discordapp.com/a/log.txt".into()
                }
            }],
            "names are made safe"
        );
        let mail = json!({ "messages": [{ "messageId": "m1", "threadId": "t1", "sender": "a@x.io", "messageText": "see attached", "attachmentList": [{ "filename": "invoice.pdf", "attachmentId": "att-1" }] }] });
        assert_eq!(
            parse_fetch(Provider::Gmail, "q", &mail)[0].file_refs[0].source,
            FileSource::Gmail {
                message_id: "m1".into(),
                attachment_id: "att-1".into()
            }
        );
        let slack = json!({ "messages": [{ "ts": "1.0", "user": "U1", "text": "x", "files": [{ "name": "a.png" }] }] });
        assert_eq!(
            parse_fetch(Provider::Slack, "C1", &slack)[0].file_refs[0].source,
            FileSource::Unavailable
        );
        assert!(
            file_unsupported(Provider::Slack, true).is_some()
                && file_unsupported(Provider::Imessage, false).is_none()
                && file_unsupported(Provider::Discord, false).is_some()
        );

        assert_eq!(
            base64_decode("aGVsbG8gd29ybGQ=").as_deref(),
            Some(&b"hello world"[..])
        );
        assert_eq!(
            base64_decode("aGk_-w").as_deref(),
            Some(&[0x68, 0x69, 0x3f, 0xfb][..]),
            "URL-safe, unpadded"
        );
        assert_eq!(base64_decode("not base64!"), None);
        assert_eq!(
            attachment_payload(&json!({ "data": { "size": 5, "data": "aGVsbG8" } })),
            Some(AttachmentPayload::Bytes(b"hello".to_vec()))
        );
        assert_eq!(
            attachment_payload(&json!({ "data": { "file": { "s3url": "https://s3/x" } } })),
            Some(AttachmentPayload::Url("https://s3/x".into()))
        );
        assert_eq!(safe_file_name(".."), "file");
    }
}
