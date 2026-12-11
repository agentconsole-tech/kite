//! iMessage on this Mac (feature `chat-channels/providers`): [`MessagesApp`](crate::imessage::MessagesApp)
//! implements `org_engine::ports::LocalMessages`.
//!
//! - **Reading**: `~/Library/Messages/chat.db`, opened read-only (macOS asks for
//!   Full Disk Access the first time; without it the channel's last error says
//!   so). Text comes from `message.text`, or from `attributedBody` on newer
//!   macOS (`org_core::channels::imessage_attributed_text`). Attachments are
//!   listed by their path on this Mac.
//! - **Sending**: the Messages app through `osascript`, with the recipient and
//!   text passed as script arguments (never spliced into the script), so no
//!   text can change what runs. macOS asks once to let Kite control Messages.
//! - A group chat is addressed by its chat id (`chat…`); anyone else by handle.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use org_engine::ports::LocalMessages;
use serde_json::{json, Value};

/// The Messages app's script: argv 1 is the recipient (handle or `chat…` id), argv 2 the text.
const SEND_SCRIPT: &str = r#"on run argv
  set target to item 1 of argv
  set body to item 2 of argv
  tell application "Messages"
    if target starts with "chat" then
      send body to chat id ("iMessage;+;" & target)
    else
      set svc to 1st account whose service type = iMessage
      send body to participant target of svc
    end if
  end tell
end run"#;

/// Sends a file: argv 1 the recipient, argv 2 the file's path.
const SEND_FILE_SCRIPT: &str = r#"on run argv
  set target to item 1 of argv
  set f to POSIX file (item 2 of argv)
  tell application "Messages"
    if target starts with "chat" then
      send f to chat id ("iMessage;+;" & target)
    else
      set svc to 1st account whose service type = iMessage
      send f to participant target of svc
    end if
  end tell
end run"#;

/// How long a send may take.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// This Mac's Messages: its database to read, the app to send through.
#[derive(Debug, Clone)]
pub struct MessagesApp {
    db: PathBuf,
}

impl Default for MessagesApp {
    fn default() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        MessagesApp {
            db: home.join("Library/Messages/chat.db"),
        }
    }
}

impl MessagesApp {
    /// Read from another database (tests).
    pub fn with_db(db: PathBuf) -> Self {
        MessagesApp { db }
    }

    fn read(&self, target: &str, after: Option<i64>, limit: u32) -> Result<Value, String> {
        let uri = format!("file:{}?mode=ro", self.db.display());
        let c = rusqlite::Connection::open_with_flags(
            uri,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )
        .map_err(|e| denied(&e.to_string()))?;
        let base = "SELECT m.ROWID, m.guid, m.text, m.attributedBody, m.is_from_me, COALESCE(h.id, ''), COALESCE(c.chat_identifier, '')
             FROM message m
             LEFT JOIN handle h ON h.ROWID = m.handle_id
             LEFT JOIN chat_message_join cmj ON cmj.message_id = m.ROWID
             LEFT JOIN chat c ON c.ROWID = cmj.chat_id
             WHERE (h.id = ?1 OR c.chat_identifier = ?1)";
        // With no position yet, only the newest row: the first poll marks "now".
        let (sql, after, limit) = match after {
            Some(a) => (
                format!("{base} AND m.ROWID > ?2 ORDER BY m.ROWID LIMIT ?3"),
                a,
                limit,
            ),
            None => (
                format!("{base} AND m.ROWID > ?2 ORDER BY m.ROWID DESC LIMIT ?3"),
                0,
                1,
            ),
        };
        let mut stmt = c.prepare(&sql).map_err(|e| denied(&e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params![target, after, limit], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<Vec<u8>>>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            let (rowid, guid, text, blob, me, handle, chat) = row.map_err(|e| e.to_string())?;
            let text = text
                .filter(|t| !t.trim().is_empty())
                .or_else(|| {
                    blob.as_deref()
                        .and_then(org_core::channels::imessage_attributed_text)
                })
                .unwrap_or_default();
            let attachments = attachments(&c, rowid);
            // A 1:1 chat's identifier is the handle; a group's is `chat…`.
            let chat = if chat.starts_with("chat") {
                chat
            } else {
                String::new()
            };
            out.push(json!({ "rowid": rowid, "guid": guid, "text": text, "is_from_me": me != 0, "handle": handle, "chat": chat, "attachments": attachments }));
        }
        Ok(json!({ "messages": out }))
    }
}

fn attachments(c: &rusqlite::Connection, rowid: i64) -> Vec<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let Ok(mut stmt) = c.prepare("SELECT a.filename FROM attachment a JOIN message_attachment_join j ON j.attachment_id = a.ROWID WHERE j.message_id = ?1") else { return Vec::new() };
    let Ok(rows) = stmt.query_map([rowid], |r| r.get::<_, Option<String>>(0)) else {
        return Vec::new();
    };
    rows.flatten()
        .flatten()
        .map(|f| {
            f.strip_prefix("~/")
                .map(|rest| format!("{home}/{rest}"))
                .unwrap_or(f)
        })
        .collect()
}

/// Worded for the Board: the usual cause is missing Full Disk Access.
fn denied(e: &str) -> String {
    format!("Couldn't read Messages ({e}). Give Kite Full Disk Access in System Settings → Privacy & Security, then try again.")
}

#[async_trait]
impl LocalMessages for MessagesApp {
    async fn fetch(&self, target: &str, after: Option<i64>, limit: u32) -> Result<Value, String> {
        let me = self.clone();
        let target = target.to_string();
        tokio::task::spawn_blocking(move || me.read(&target, after, limit))
            .await
            .map_err(|e| e.to_string())?
    }

    async fn send(&self, to: &str, text: &str) -> Result<(), String> {
        if to.trim().is_empty() || text.trim().is_empty() {
            return Err("Nothing to send".into());
        }
        osascript(SEND_SCRIPT, to, text).await
    }

    async fn send_file(&self, to: &str, path: &std::path::Path) -> Result<(), String> {
        if !path.is_file() {
            return Err(format!("{} isn't there any more", path.display()));
        }
        osascript(SEND_FILE_SCRIPT, to, &path.display().to_string()).await
    }
}

/// Run a Messages script with two arguments; worded errors for the usual refusals.
async fn osascript(script: &str, a: &str, b: &str) -> Result<(), String> {
    let mut cmd = tokio::process::Command::new("/usr/bin/osascript");
    cmd.arg("-e")
        .arg(script)
        .arg(a)
        .arg(b)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(SEND_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "Messages didn't answer in 30 s".to_string())?
        .map_err(|e| format!("Couldn't run osascript: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(if err.contains("-1743") {
        "Kite isn't allowed to control Messages: allow it in System Settings → Privacy & Security → Automation".into()
    } else {
        format!("Messages refused: {}", err.trim())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A database with the columns Kite reads, shaped like Messages'.
    fn fixture(path: &std::path::Path) {
        let c = rusqlite::Connection::open(path).unwrap();
        c.execute_batch(
            "CREATE TABLE handle (ROWID INTEGER PRIMARY KEY, id TEXT);
             CREATE TABLE message (ROWID INTEGER PRIMARY KEY, guid TEXT, text TEXT, attributedBody BLOB, is_from_me INTEGER, handle_id INTEGER);
             CREATE TABLE chat (ROWID INTEGER PRIMARY KEY, chat_identifier TEXT);
             CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER);
             CREATE TABLE attachment (ROWID INTEGER PRIMARY KEY, filename TEXT);
             CREATE TABLE message_attachment_join (message_id INTEGER, attachment_id INTEGER);
             INSERT INTO handle VALUES (1, '+1555'), (2, '+1999');
             INSERT INTO chat VALUES (1, '+1555'), (2, 'chat42');
             INSERT INTO message VALUES (1, 'G1', 'first', NULL, 0, 1), (2, 'G2', NULL, NULL, 1, 1), (3, 'G3', 'other person', NULL, 0, 2), (4, 'G4', 'with a photo', NULL, 0, 1), (5, 'G5', 'group hello', NULL, 0, 2);
             INSERT INTO chat_message_join VALUES (1, 1), (1, 2), (1, 4), (2, 5);
             INSERT INTO attachment VALUES (1, '~/Library/Messages/Attachments/ab/photo.heic');
             INSERT INTO message_attachment_join VALUES (4, 1);",
        )
        .unwrap();
        let mut blob = b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@\x84\x84\x84\x12NSAttributedString\x00\x84\x84\x08NSObject\x00\x85\x92\x84\x84\x84\x08NSString\x01\x94\x84\x01+".to_vec();
        blob.push(4);
        blob.extend_from_slice(b"ok!!\x86");
        c.execute(
            "UPDATE message SET attributedBody = ?1 WHERE ROWID = 2",
            [blob],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn reads_one_conversation_after_a_row() {
        let dir = std::env::temp_dir().join(format!("kite-imessage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("chat.db");
        let _ = std::fs::remove_file(&db);
        fixture(&db);
        let app = MessagesApp::with_db(db);
        // No cursor: just the newest, to mark "now".
        let now = app.fetch("+1555", None, 50).await.unwrap();
        assert_eq!(now["messages"].as_array().unwrap().len(), 1);
        assert_eq!(now["messages"][0]["rowid"], 4);
        let got = app.fetch("+1555", Some(0), 50).await.unwrap();
        let rows = got["messages"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| r["rowid"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            [1, 2, 4],
            "only this person's conversation"
        );
        assert_eq!(
            (rows[1]["text"].as_str(), rows[1]["is_from_me"].as_bool()),
            (Some("ok!!"), Some(true)),
            "text from attributedBody"
        );
        assert!(rows[2]["attachments"][0]
            .as_str()
            .unwrap()
            .ends_with("/Library/Messages/Attachments/ab/photo.heic"));
        let group = app.fetch("chat42", Some(0), 50).await.unwrap();
        assert_eq!(
            (
                group["messages"][0]["text"].as_str(),
                group["messages"][0]["chat"].as_str()
            ),
            (Some("group hello"), Some("chat42"))
        );
        // Read-only: a missing database is worded, not created.
        let missing = MessagesApp::with_db(dir.join("nope.db"))
            .fetch("+1555", Some(0), 5)
            .await
            .unwrap_err();
        assert!(missing.contains("Full Disk Access") && !dir.join("nope.db").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
