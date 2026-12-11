//! Budgets (`doc/SPEC.md` §6, SPEC-implementation §3 "monthly UTC
//! calendar window, soft alerts + hard limit auto-pause", schema
//! `budget_policies` / `budget_incidents`):
//!
//! - The window is the UTC calendar month.
//! - A policy has a limit, a warn percentage (default 80) and a hard-stop
//!   flag. A zero limit means no limit: the policy only tracks spend.
//! - Crossing the warn line opens a warning incident; reaching the limit
//!   opens a hard-stop incident, which pauses the scope's agents until the
//!   Board raises the limit or approves an override.
//! - **Admission** (Kite, plan/v2 D9): before a run starts, its estimate is
//!   reserved. A run that would take spend past a hard limit doesn't start.

use chrono::{Datelike, TimeZone, Utc};
use serde::Serialize;

use crate::model::{BudgetThreshold, Timestamp};
use crate::money::Money;

/// Warn at this share of the limit unless the policy says otherwise.
pub const DEFAULT_WARN_PERCENT: u8 = 80;

/// The monthly budget every new company starts with: $100, warn-only (no
/// hard stop), so spend is visible from day one without pausing anyone. The
/// Board can raise it, lower it or turn the hard stop on.
pub const DEFAULT_ORG_BUDGET: crate::Money = crate::Money(100_000_000);

/// `[start, end)` of the UTC month containing `now`.
pub fn month_window(now: Timestamp) -> (Timestamp, Timestamp) {
    let start = Utc
        .with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
        .unwrap();
    let (y, m) = if now.month() == 12 {
        (now.year() + 1, 1)
    } else {
        (now.year(), now.month() + 1)
    };
    let end = Utc.with_ymd_and_hms(y, m, 1, 0, 0, 0).unwrap();
    (start, end)
}

/// `2026-10`: the key spend counters reset on (the `spend_month_utc` shape).
pub fn month_key(now: Timestamp) -> String {
    format!("{:04}-{:02}", now.year(), now.month())
}

/// The limit part of a policy, as the rules need it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub amount: Money,
    pub warn_percent: u8,
    pub hard_stop: bool,
}

impl Limit {
    /// A zero or negative amount means no limit.
    pub fn is_unlimited(&self) -> bool {
        self.amount.micros() <= 0
    }

    fn warn_line(&self) -> Money {
        Money((self.amount.micros() as i128 * self.warn_percent.min(100) as i128 / 100) as i64)
    }
}

/// Where spend stands against a limit, with the percentage used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum BudgetState {
    Unlimited,
    Ok {
        percent: i64,
    },
    Warn {
        percent: i64,
    },
    /// At or over the limit.
    Exceeded {
        percent: i64,
    },
}

/// Compare `observed` spend with `limit`: unlimited, ok, past the warn line, or exceeded.
pub fn evaluate(limit: &Limit, observed: Money) -> BudgetState {
    if limit.is_unlimited() {
        return BudgetState::Unlimited;
    }
    let percent = observed.percent_of(limit.amount).unwrap_or(0);
    if observed >= limit.amount {
        BudgetState::Exceeded { percent }
    } else if observed >= limit.warn_line() {
        BudgetState::Warn { percent }
    } else {
        BudgetState::Ok { percent }
    }
}

/// Thresholds crossed by going from `before` to `after` spend, lowest first.
/// An incident is opened once per threshold per window, so only crossings
/// count, not every event that lands above the line.
pub fn crossed(limit: &Limit, before: Money, after: Money) -> Vec<BudgetThreshold> {
    if limit.is_unlimited() || after <= before {
        return Vec::new();
    }
    let mut out = Vec::new();
    let warn = limit.warn_line();
    if before < warn && after >= warn && warn < limit.amount {
        out.push(BudgetThreshold::Warn);
    }
    if before < limit.amount && after >= limit.amount {
        out.push(BudgetThreshold::HardStop);
    }
    out
}

/// Whether a run may start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "camelCase")]
pub enum Admission {
    Allowed,
    /// Starts, but spend will pass the warn line; shown to the Board.
    AllowedNearLimit,
    /// Doesn't start: spend + reservations + estimate would pass the hard limit.
    Blocked {
        limit: Money,
        committed: Money,
    },
}

/// `observed` is spend this window, `reserved` the estimates of runs already
/// admitted but not yet billed, `estimate` this run's estimate.
pub fn admit(limit: &Limit, observed: Money, reserved: Money, estimate: Money) -> Admission {
    if limit.is_unlimited() {
        return Admission::Allowed;
    }
    let committed = observed.saturating_add(reserved);
    let projected = committed.saturating_add(estimate);
    if limit.hard_stop && (committed >= limit.amount || projected > limit.amount) {
        return Admission::Blocked {
            limit: limit.amount,
            committed,
        };
    }
    if projected >= limit.warn_line() {
        Admission::AllowedNearLimit
    } else {
        Admission::Allowed
    }
}

str_enum!(
    /// How a run's cost is paid (`budgets-costs/subscriptions`):
    /// API usage is billed per token; a subscription (Claude Pro/Max) covers it,
    /// so its dollar figure is what the usage would have cost, not a charge.
    Billing {
        Api => "api",
        Subscription => "subscription",
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(dollars: i64) -> Limit {
        Limit {
            amount: Money::from_dollars(dollars),
            warn_percent: DEFAULT_WARN_PERCENT,
            hard_stop: true,
        }
    }

    #[test]
    fn utc_month_windows() {
        let now = Utc.with_ymd_and_hms(2026, 12, 31, 23, 59, 59).unwrap();
        let (s, e) = month_window(now);
        assert_eq!(s, Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap());
        assert_eq!(e, Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap());
        assert_eq!(month_key(now), "2026-12");
        let (s, e) = month_window(Utc.with_ymd_and_hms(2026, 2, 14, 5, 0, 0).unwrap());
        assert_eq!((s.day(), e.month()), (1, 3));
    }

    #[test]
    fn evaluate_states() {
        let l = limit(100);
        assert_eq!(
            evaluate(&l, Money::from_dollars(10)),
            BudgetState::Ok { percent: 10 }
        );
        assert_eq!(
            evaluate(&l, Money::from_dollars(80)),
            BudgetState::Warn { percent: 80 }
        );
        assert_eq!(
            evaluate(&l, Money::from_dollars(100)),
            BudgetState::Exceeded { percent: 100 }
        );
        assert_eq!(
            evaluate(&l, Money::from_dollars(130)),
            BudgetState::Exceeded { percent: 130 }
        );
        assert_eq!(
            evaluate(&limit(0), Money::from_dollars(999)),
            BudgetState::Unlimited
        );
    }

    #[test]
    fn crossings_fire_once() {
        let l = limit(100);
        let d = Money::from_dollars;
        assert_eq!(crossed(&l, d(70), d(85)), vec![BudgetThreshold::Warn]);
        assert!(crossed(&l, d(85), d(90)).is_empty());
        assert_eq!(crossed(&l, d(90), d(100)), vec![BudgetThreshold::HardStop]);
        assert_eq!(
            crossed(&l, d(10), d(150)),
            vec![BudgetThreshold::Warn, BudgetThreshold::HardStop]
        );
        assert!(crossed(&l, d(150), d(160)).is_empty());
        assert!(crossed(&limit(0), d(0), d(500)).is_empty());
        // warn at 100% collapses into the hard stop
        let l100 = Limit {
            warn_percent: 100,
            ..l
        };
        assert_eq!(
            crossed(&l100, d(10), d(100)),
            vec![BudgetThreshold::HardStop]
        );
    }

    #[test]
    fn admission() {
        let l = limit(100);
        let d = Money::from_dollars;
        assert_eq!(admit(&l, d(10), d(0), d(5)), Admission::Allowed);
        assert_eq!(admit(&l, d(70), d(5), d(6)), Admission::AllowedNearLimit);
        assert_eq!(
            admit(&l, d(90), d(5), d(6)),
            Admission::Blocked {
                limit: d(100),
                committed: d(95)
            }
        );
        assert_eq!(
            admit(&l, d(100), d(0), d(0)),
            Admission::Blocked {
                limit: d(100),
                committed: d(100)
            }
        );
        // Soft-only budgets warn but never block.
        let soft = Limit {
            hard_stop: false,
            ..l
        };
        assert_eq!(
            admit(&soft, d(150), d(0), d(10)),
            Admission::AllowedNearLimit
        );
        assert_eq!(admit(&limit(0), d(1_000), d(0), d(10)), Admission::Allowed);
    }
}
