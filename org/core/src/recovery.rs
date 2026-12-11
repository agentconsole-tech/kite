//! Recovery rules (`doc/SPEC-implementation.md` §8.2 liveness
//! rules, `doc/execution-semantics.md`; features `recovery/*`):
//!
//! - **Classify** a failed run from its error: transient problems (crash,
//!   signal, network, provider overload, Kite closing) can be continued;
//!   quota limits wait for the reset; sign-in, workspace and unknown failures
//!   go to the Board.
//! - **Bounded continuation:** the *same* agent continues in the same chat,
//!   at most 5 attempts, at 0 / 60 / 120 / 240 / 480 s, each ±10% jitter.
//!   Never a substitute agent, never an automatic replay of tool calls.
//! - When attempts are exhausted, or the cause isn't retryable, the Board
//!   owns a recovery action and chooses: retry, reassign or resolve.
//! - A run that died during a tool call has an **uncertain outcome**: the
//!   Board must confirm it checked before a retry.

use serde::{Deserialize, Serialize};

/// Why a run failed, as far as recovery is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// Crash, signal, network blip, provider overload, Kite closed.
    Transient,
    /// Provider usage or rate limit; wait for the window to reset.
    Quota,
    /// The provider account is out of funds or credits. Retrying can't help
    /// until the Board tops it up or switches the agent's account or model.
    Billing,
    /// The CLI isn't signed in or its credentials were rejected.
    Auth,
    /// The task's folder or branch is missing or broken.
    Workspace,
    /// A required secret has no value or the vault couldn't be read.
    Secret,
    /// Anything else: surfaced, not guessed at.
    Unknown,
}

impl Cause {
    /// The stored text.
    pub fn as_str(self) -> &'static str {
        match self {
            Cause::Transient => "transient",
            Cause::Quota => "quota",
            Cause::Billing => "billing",
            Cause::Auth => "auth",
            Cause::Workspace => "workspace",
            Cause::Secret => "secret",
            Cause::Unknown => "unknown",
        }
    }

    /// From the stored text.
    pub fn parse(s: &str) -> Option<Cause> {
        Some(match s {
            "transient" => Cause::Transient,
            "quota" => Cause::Quota,
            "billing" => Cause::Billing,
            "auth" => Cause::Auth,
            "workspace" => Cause::Workspace,
            "secret" => Cause::Secret,
            "unknown" => Cause::Unknown,
            _ => return None,
        })
    }

    /// Can the same agent just continue?
    pub fn retryable(self) -> bool {
        matches!(self, Cause::Transient | Cause::Quota)
    }

    /// What the Board reads in the Inbox.
    pub fn explain(self) -> &'static str {
        match self {
            Cause::Transient => "The run stopped unexpectedly (crash, network or provider hiccup).",
            Cause::Quota => "The account hit its usage limit.",
            Cause::Billing => {
                "The agent's provider account is out of funds or credits. Add funds to that account, or switch the agent to another account or model, then retry."
            }
            Cause::Auth => {
                "The agent's Claude Code login was rejected. Sign in again in Settings → Accounts."
            }
            Cause::Workspace => "The task's workspace (folder or git branch) is missing or broken.",
            Cause::Secret => "Set the missing value in Company → Secrets, then retry.",
            Cause::Unknown => "The run failed for a reason Kite couldn't classify.",
        }
    }
}

/// Classify a failure from the run's error text.
pub fn classify(error: &str) -> Cause {
    let e = error.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| e.contains(w));
    if has(&[
        "usage limit",
        "rate limit",
        "rate_limit",
        "quota",
        "429",
        "limit reached",
        "too many requests",
    ]) {
        Cause::Quota
    } else if has(&[
        "insufficient account funds",
        "insufficient funds",
        "insufficient credit",
        "insufficient balance",
        "credit balance",
        "out of credits",
        "no credits",
        "account balance",
        "add funds",
        "payment required",
        "402",
        "billing",
    ]) {
        Cause::Billing
    } else if has(&[
        "not logged in",
        "unauthorized",
        "401",
        "invalid api key",
        "authentication",
        "credential",
        "please run /login",
        "auth login",
    ]) {
        Cause::Auth
    } else if has(&[
        "worktree",
        "workspace",
        "not a git repository",
        "no such file or directory",
        "couldn't prepare",
    ]) {
        Cause::Workspace
    } else if has(&[
        "kite closed",
        "interrupted",
        "signal",
        "killed",
        "crash",
        "exited",
        "timed out",
        "timeout",
        "econnreset",
        "econnrefused",
        "network",
        "overloaded",
        "529",
        "500",
        "502",
        "503",
        "socket hang up",
        "without a result",
    ]) {
        Cause::Transient
    } else {
        Cause::Unknown
    }
}

/// Claude Code reports quota hits as `Claude AI usage limit reached|<epoch>`;
/// the number is when the window resets (unix seconds).
pub fn quota_reset_epoch(error: &str) -> Option<i64> {
    let (_, tail) = error.rsplit_once('|')?;
    let digits: String = tail
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok().filter(|n: &i64| *n > 1_000_000_000)
}

/// Base delays for attempts 1–5, seconds (immediate, then 60,
/// 120, 240 and 480 seconds).
pub const ATTEMPT_DELAYS_S: [u64; 5] = [0, 60, 120, 240, 480];
/// Automatic attempts before the Board owns the recovery.
pub const MAX_ATTEMPTS: u32 = ATTEMPT_DELAYS_S.len() as u32;

/// Delay before `attempt` (1-based), with deterministic ±10% jitter from
/// `seed` (so tests are stable and two tasks don't retry in lockstep).
/// `None` once attempts are exhausted.
pub fn next_delay_secs(attempt: u32, seed: &str) -> Option<u64> {
    let base = *ATTEMPT_DELAYS_S.get(attempt.checked_sub(1)? as usize)?;
    if base == 0 {
        return Some(0);
    }
    let mut h: u64 = 0xcbf29ce484222325;
    for b in seed.bytes().chain(attempt.to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    // −10% … +10% in whole seconds.
    let span = base / 5; // 20% of base
    let jitter = (h % (span + 1)) as i64 - (span / 2) as i64;
    Some((base as i64 + jitter).max(1) as u64)
}

/// What to do after a failed run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Continue with the same agent after this many seconds.
    RetryIn(u64),
    /// Wait for the provider quota to reset, then continue.
    WaitForQuota,
    /// The Board decides.
    Escalate,
}

/// `attempt` is this failure's number (1 for the first failure).
pub fn plan(cause: Cause, attempt: u32, uncertain: bool, seed: &str) -> Plan {
    // An uncertain outcome is never retried automatically.
    if uncertain {
        return Plan::Escalate;
    }
    match cause {
        Cause::Quota => Plan::WaitForQuota,
        c if c.retryable() => next_delay_secs(attempt, seed)
            .map(Plan::RetryIn)
            .unwrap_or(Plan::Escalate),
        _ => Plan::Escalate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_real_world_errors() {
        assert_eq!(
            classify("Kite closed before this run finished"),
            Cause::Transient
        );
        assert_eq!(
            classify("claude exited without a result (code 1)"),
            Cause::Transient
        );
        assert_eq!(classify("API Error: 529 Overloaded"), Cause::Transient);
        assert_eq!(
            classify("Claude AI usage limit reached|1761700000"),
            Cause::Quota
        );
        assert_eq!(
            classify("Insufficient account funds"),
            Cause::Billing,
            "OpenCode's provider balance is out; retrying can't help"
        );
        assert_eq!(classify("402 Payment Required"), Cause::Billing);
        assert_eq!(classify("Invalid API key · Please run /login"), Cause::Auth);
        assert_eq!(
            classify("Couldn't prepare a workspace for KIT-3: fatal: not a git repository"),
            Cause::Workspace
        );
        assert_eq!(classify("something odd happened"), Cause::Unknown);
        for cause in [
            Cause::Transient,
            Cause::Quota,
            Cause::Billing,
            Cause::Auth,
            Cause::Workspace,
            Cause::Secret,
            Cause::Unknown,
        ] {
            assert_eq!(Cause::parse(cause.as_str()), Some(cause), "{cause:?}");
        }
    }

    #[test]
    fn schedule_matches_with_bounded_jitter() {
        assert_eq!(next_delay_secs(1, "t1"), Some(0));
        for (attempt, base) in [(2u32, 60u64), (3, 120), (4, 240), (5, 480)] {
            let d = next_delay_secs(attempt, "task-abc").unwrap();
            assert!(
                d >= base * 9 / 10 && d <= base * 11 / 10,
                "attempt {attempt}: {d}s not within ±10% of {base}s"
            );
            assert_eq!(
                next_delay_secs(attempt, "task-abc"),
                Some(d),
                "deterministic"
            );
        }
        assert_eq!(next_delay_secs(6, "x"), None);
        assert_eq!(next_delay_secs(0, "x"), None);
        // Different tasks don't all retry at the same second.
        let spread: std::collections::HashSet<_> = (0..20)
            .map(|i| next_delay_secs(5, &format!("task-{i}")))
            .collect();
        assert!(spread.len() > 5);
    }

    #[test]
    fn quota_reset_times() {
        assert_eq!(
            quota_reset_epoch("Claude AI usage limit reached|1761700000"),
            Some(1761700000)
        );
        assert_eq!(quota_reset_epoch("usage limit reached"), None);
        assert_eq!(quota_reset_epoch("a|b"), None);
    }

    #[test]
    fn plans() {
        assert_eq!(plan(Cause::Transient, 1, false, "s"), Plan::RetryIn(0));
        assert!(matches!(
            plan(Cause::Transient, 3, false, "s"),
            Plan::RetryIn(_)
        ));
        assert_eq!(
            plan(Cause::Transient, 6, false, "s"),
            Plan::Escalate,
            "exhausted"
        );
        assert_eq!(plan(Cause::Quota, 1, false, "s"), Plan::WaitForQuota);
        assert_eq!(plan(Cause::Billing, 1, false, "s"), Plan::Escalate);
        assert_eq!(plan(Cause::Auth, 1, false, "s"), Plan::Escalate);
        assert_eq!(plan(Cause::Unknown, 1, false, "s"), Plan::Escalate);
        assert_eq!(
            plan(Cause::Transient, 1, true, "s"),
            Plan::Escalate,
            "uncertain outcomes wait for the Board"
        );
    }
}
