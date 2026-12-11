//! Secret redaction for anything Kite writes to disk or hands to the user to
//! share (logs, log bundles). Rules follow the
//! `server/src/redaction.ts` shape (MIT): values of secret-looking fields in JSON,
//! `key=value` and CLI-flag form, `Authorization`/`Bearer` values, and known
//! token shapes (OpenAI/Anthropic `sk-`, GitHub, Slack, AWS, GitLab, JWTs).
//!
//! It runs on every log line before the line reaches disk, so it has to be
//! cheap. A quick hint check skips the regexes for lines that can't contain a
//! secret.

use std::sync::LazyLock;

use regex::Regex;

pub const REDACTED: &str = "***REDACTED***";

/// Secret field-name pattern.
const SECRET_NAME: &str = r"[A-Za-z0-9_-]*(?:api[-_]?key|access[-_]?token|refresh[-_]?token|auth(?:_?token)?|token|authorization(?:[-_]?code)?|bearer|secrets?|passwd|passwords?|credentials?|jwt|private[-_]?key|cookie|connectionstring|client[-_]?secret)(?:[-_]?(?:value|header|prod(?:uction)?|dev(?:elopment)?|test|staging|primary|secondary))*";

static JSON_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    // "token": "abc"  /  'password': 'x'  /  \"apiKey\": \"x\" (escaped JSON in a string)
    Regex::new(&format!(r#"(?i)((?:\\?["'])?{SECRET_NAME}(?:\\?["'])?\s*:\s*\\?["'])[^"'\\\r\n]+"#)).unwrap()
});
static KEY_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    // token=abc  /  API_KEY=abc  /  ?access_token=abc&x=1
    Regex::new(&format!(r#"(?i)\b({SECRET_NAME})=([^\s&"',;]+)"#)).unwrap()
});
static CLI_FLAG: LazyLock<Regex> = LazyLock::new(|| {
    // --api-key abc  /  --token=abc
    Regex::new(&format!(r#"(?i)(--?{SECRET_NAME})(?:=|\s+)([^\s"'-][^\s"']*)"#)).unwrap()
});
static AUTH_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    // Authorization: Bearer abc  /  authorization: Basic abc  /  Bearer abc
    Regex::new(r#"(?i)\b((?:proxy-)?authorization\s*[:=]\s*["']?(?:bearer|basic|token|digest)?\s*|bearer\s+)[A-Za-z0-9._~+/=-]{8,}"#).unwrap()
});
static TOKEN_SHAPES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:",
        r"sk-(?:ant-|proj-)?[A-Za-z0-9_-]{16,}", // OpenAI / Anthropic
        r"|gh[pousr]_[A-Za-z0-9]{20,}",          // GitHub tokens
        r"|github_pat_[A-Za-z0-9_]{20,}",
        r"|glpat-[A-Za-z0-9_-]{20,}",            // GitLab
        r"|xox[abposr]-[A-Za-z0-9-]{10,}",       // Slack
        r"|AKIA[0-9A-Z]{16}",                    // AWS access key id
        r"|eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}", // JWT
        r")",
    ))
    .unwrap()
});

/// Lowercase hints; a line with none of them can't match any rule.
const HINTS: &[&str] = &[
    "key", "token", "auth", "bearer", "secret", "pass", "credential", "jwt", "private", "cookie",
    "connectionstring", "sk-", "gh", "github_pat", "glpat", "xox", "akia", "eyj",
];

/// Replace every secret-looking value in `input` with [`REDACTED`].
pub fn redact(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    if !HINTS.iter().any(|h| lower.contains(h)) {
        return input.to_string();
    }
    let s = TOKEN_SHAPES.replace_all(input, REDACTED);
    let s = AUTH_HEADER.replace_all(&s, format!("${{1}}{REDACTED}"));
    let s = JSON_FIELD.replace_all(&s, format!("${{1}}{REDACTED}"));
    let s = KEY_VALUE.replace_all(&s, format!("${{1}}={REDACTED}"));
    let s = CLI_FLAG.replace_all(&s, format!("${{1}} {REDACTED}"));
    s.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_lines_are_untouched() {
        let line = r#"{"level":"INFO","message":"diagram saved","nodes":12}"#;
        assert_eq!(redact(line), line);
    }

    #[test]
    fn json_secret_fields() {
        let out = redact(r#"{"apiKey":"abc123","user":"divyam","refresh_token":"r-1","password": "hunter2"}"#);
        assert!(!out.contains("abc123") && !out.contains("r-1") && !out.contains("hunter2"), "{out}");
        assert!(out.contains(r#""user":"divyam""#), "{out}");
    }

    #[test]
    fn escaped_json_inside_a_log_message() {
        let out = redact(r#"{"message":"body {\"token\":\"s3cr3t\"}"}"#);
        assert!(!out.contains("s3cr3t"), "{out}");
    }

    #[test]
    fn key_value_and_query_strings() {
        let out = redact("GET https://x.dev/cb?code=1&access_token=xyz789&state=ok API_KEY=abc def");
        assert!(!out.contains("xyz789") && !out.contains("abc def"), "{out}");
        assert!(out.contains("state=ok") && out.contains("code=1"), "{out}");
    }

    #[test]
    fn cli_flags() {
        let out = redact("claude --api-key sk_live_1 --token=t0k3n --model opus");
        assert!(!out.contains("sk_live_1") && !out.contains("t0k3n"), "{out}");
        assert!(out.contains("--model opus"), "{out}");
    }

    #[test]
    fn auth_headers() {
        let out = redact("Authorization: Bearer abcdefgh12345678 then bearer zyxwvuts98765432");
        assert!(!out.contains("abcdefgh12345678") && !out.contains("zyxwvuts98765432"), "{out}");
    }

    #[test]
    fn known_token_shapes_anywhere() {
        let samples = [
            "sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAA",
            "sk-proj-BBBBBBBBBBBBBBBBBBBBBBBB",
            "ghp_CCCCCCCCCCCCCCCCCCCCCCCCCCCC",
            "github_pat_DDDDDDDDDDDDDDDDDDDDDDDD",
            "glpat-EEEEEEEEEEEEEEEEEEEEEEEE",
            "xoxb-1234567890-abcdefghij",
            "AKIAABCDEFGHIJKLMNOP",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.abcdefghijklmnop",
        ];
        for s in samples {
            let out = redact(&format!("value was {s} here"));
            assert!(!out.contains(s), "{s} leaked: {out}");
            assert!(out.contains(REDACTED));
        }
    }
}
