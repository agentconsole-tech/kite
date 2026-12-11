//! Health checks for the company engine (`instance-operations/diagnostics`
//! and `server-service`: `kite doctor`, `/api/health`). Pure rules:
//! the check shape, how a background loop's last pass reads (running, late,
//! never ran, failing), and the overall verdict. `org-engine::doctor` gathers
//! the facts; nothing here touches a file or the clock.
//!
//! The point is to tell "ready" from "listening": a loop
//! that exists but hasn't finished a pass in a while is late, and a loop
//! whose last pass failed says why.

use serde::{Deserialize, Serialize};

use crate::Timestamp;

/// How one check came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckStatus {
    Ok,
    /// Works, but worth a look.
    Warn,
    /// Broken: something the Board expects won't happen.
    Fail,
}

/// One line of the health report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    /// Stable id, e.g. `database`, `loop.orchestrator`.
    pub id: String,
    pub label: String,
    pub status: CheckStatus,
    /// What was found, in words.
    pub detail: String,
    /// What to do about a warning or failure.
    pub fix: Option<String>,
}

impl Check {
    /// A check that passed.
    pub fn ok(id: &str, label: &str, detail: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            status: CheckStatus::Ok,
            detail: detail.into(),
            fix: None,
        }
    }

    /// A warning or failure with what to do about it.
    pub fn bad(
        id: &str,
        label: &str,
        status: CheckStatus,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            status,
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }
}

/// What a background loop last reported.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heartbeat {
    /// When its last pass finished, ok or not.
    pub last_pass_at: Option<Timestamp>,
    /// The error of the last pass, if it failed.
    pub last_error: Option<String>,
    /// Passes that failed in a row.
    pub failures_in_a_row: u32,
}

/// Judge a loop that should pass every `every_secs`: never ran (after a grace
/// of 3 intervals since `started_at`) or no pass in 3 intervals is a failure;
/// a failing last pass is a warning, and a failure after 3 in a row.
pub fn loop_check(
    id: &str,
    label: &str,
    beat: &Heartbeat,
    every_secs: i64,
    started_at: Timestamp,
    now: Timestamp,
) -> Check {
    let grace = chrono::Duration::seconds(every_secs.max(1) * 3);
    let Some(last) = beat.last_pass_at else {
        return if now - started_at > grace {
            Check::bad(
                id,
                label,
                CheckStatus::Fail,
                "Hasn't finished a pass since Kite started",
                "Quit and reopen Kite; if it stays, create a log bundle",
            )
        } else {
            Check::ok(id, label, "Starting")
        };
    };
    if now - last > grace {
        let mins = (now - last).num_minutes();
        return Check::bad(
            id,
            label,
            CheckStatus::Fail,
            format!("Last pass {mins} min ago; it should run every {every_secs} s"),
            "Quit and reopen Kite; if it stays, create a log bundle",
        );
    }
    match &beat.last_error {
        Some(e) if beat.failures_in_a_row >= 3 => Check::bad(
            id,
            label,
            CheckStatus::Fail,
            format!("Failing ({} in a row): {e}", beat.failures_in_a_row),
            "Read the error; the log bundle has the details",
        ),
        Some(e) => Check::bad(
            id,
            label,
            CheckStatus::Warn,
            format!("Last pass failed: {e}"),
            "Usually passes on the next try; check again in a minute",
        ),
        None => Check::ok(id, label, "Running"),
    }
}

/// The worst status in the report (`Ok` when empty).
pub fn overall(checks: &[Check]) -> CheckStatus {
    checks
        .iter()
        .map(|c| c.status)
        .max()
        .unwrap_or(CheckStatus::Ok)
}

/// Bytes in words: `512 B`, `3.4 MB`.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64 / 1024.0;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    format!("{v:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone, Utc};

    fn t(secs: i64) -> Timestamp {
        Utc.timestamp_opt(1_800_000_000 + secs, 0).unwrap()
    }

    #[test]
    fn a_loop_is_starting_then_running_then_late() {
        let never = Heartbeat::default();
        assert_eq!(
            loop_check("l", "L", &never, 5, t(0), t(10)).status,
            CheckStatus::Ok
        );
        assert_eq!(
            loop_check("l", "L", &never, 5, t(0), t(20)).status,
            CheckStatus::Fail
        );
        let fresh = Heartbeat {
            last_pass_at: Some(t(18)),
            ..Default::default()
        };
        assert_eq!(
            loop_check("l", "L", &fresh, 5, t(0), t(20)).detail,
            "Running"
        );
        let late = loop_check("l", "L", &fresh, 5, t(0), t(18) + Duration::minutes(2));
        assert_eq!(late.status, CheckStatus::Fail);
        assert!(late.detail.contains("2 min ago"), "{}", late.detail);
    }

    #[test]
    fn failures_warn_then_fail() {
        let once = Heartbeat {
            last_pass_at: Some(t(18)),
            last_error: Some("db locked".into()),
            failures_in_a_row: 1,
        };
        assert_eq!(
            loop_check("l", "L", &once, 5, t(0), t(20)).status,
            CheckStatus::Warn
        );
        let thrice = Heartbeat {
            failures_in_a_row: 3,
            ..once
        };
        let c = loop_check("l", "L", &thrice, 5, t(0), t(20));
        assert_eq!(c.status, CheckStatus::Fail);
        assert!(c.detail.contains("db locked") && c.fix.is_some());
    }

    #[test]
    fn the_worst_check_wins_and_bytes_read_well() {
        let checks = [
            Check::ok("a", "A", "fine"),
            Check::bad("b", "B", CheckStatus::Warn, "meh", "do x"),
        ];
        assert_eq!(overall(&checks), CheckStatus::Warn);
        assert_eq!(overall(&[]), CheckStatus::Ok);
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(3 * 1024 * 1024 + 400 * 1024), "3.4 MB");
    }
}
