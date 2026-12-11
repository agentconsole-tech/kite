//! Money as integer **micro-dollars** (1 USD = 1,000,000). Token prices are
//! fractions of a cent, so whole cents (`cost_cents`) lose
//! precision over thousands of turns. Floats lose it in a different way.
//! Budgets are entered in dollars or cents and converted once.

use serde::{Deserialize, Serialize};

/// An amount in micro-dollars (1 USD = 1,000,000).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Money(pub i64);

impl Money {
    /// Nothing.
    pub const ZERO: Money = Money(0);
    /// Micro-dollars in one dollar.
    pub const MICROS_PER_DOLLAR: i64 = 1_000_000;
    /// Micro-dollars in one cent.
    pub const MICROS_PER_CENT: i64 = 10_000;

    /// From whole cents (saturating).
    pub fn from_cents(cents: i64) -> Self {
        Money(cents.saturating_mul(Self::MICROS_PER_CENT))
    }

    /// From whole dollars (saturating).
    pub fn from_dollars(dollars: i64) -> Self {
        Money(dollars.saturating_mul(Self::MICROS_PER_DOLLAR))
    }

    /// The raw micro-dollar amount.
    pub fn micros(self) -> i64 {
        self.0
    }

    /// Whole cents, rounded half away from zero.
    pub fn cents_rounded(self) -> i64 {
        let half = Self::MICROS_PER_CENT / 2;
        if self.0 >= 0 {
            (self.0 + half) / Self::MICROS_PER_CENT
        } else {
            (self.0 - half) / Self::MICROS_PER_CENT
        }
    }

    /// Add without overflowing.
    pub fn saturating_add(self, other: Money) -> Money {
        Money(self.0.saturating_add(other.0))
    }

    /// `self` as a percentage of `of`, rounded down. `None` when `of` is zero.
    pub fn percent_of(self, of: Money) -> Option<i64> {
        (of.0 > 0).then(|| ((self.0 as i128 * 100) / of.0 as i128) as i64)
    }
}

impl std::fmt::Display for Money {
    /// `$12.34` (cents precision, for people).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let cents = self.cents_rounded();
        let sign = if cents < 0 { "-" } else { "" };
        write!(f, "{sign}${}.{:02}", cents.abs() / 100, cents.abs() % 100)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions_and_display() {
        assert_eq!(Money::from_cents(1234).to_string(), "$12.34");
        assert_eq!(Money::from_dollars(300).micros(), 300_000_000);
        assert_eq!(Money(4_999).cents_rounded(), 0);
        assert_eq!(Money(5_000).cents_rounded(), 1);
        assert_eq!(Money(-15_000).to_string(), "-$0.02");
    }

    #[test]
    fn percent_of() {
        assert_eq!(
            Money::from_dollars(80).percent_of(Money::from_dollars(100)),
            Some(80)
        );
        assert_eq!(Money::from_dollars(1).percent_of(Money::ZERO), None);
        assert_eq!(
            Money(i64::MAX / 2).percent_of(Money(i64::MAX / 2)),
            Some(100)
        );
    }
}
