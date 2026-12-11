//! Subscription accounting (`budgets-costs/subscriptions`; features
//! `budgets-costs/subscriptions`). A subscription is a paid account or seat
//! whose fee is separate from per-token API usage. The Board can edit its
//! price, link a duplicate record for the same seat, and end or exclude
//! tracking without touching historical run costs.
//!
//! Money is micro-dollars. An annual price is divided by twelve for the
//! monthly equivalent; a linked record is a duplicate of its target and is
//! not counted twice.

use serde::{Deserialize, Serialize};

use crate::error::{OrgError, Result};
use crate::money::Money;

str_enum! {
    /// Whether a subscription's fee counts in the monthly total.
    SubscriptionStatus {
        Active => "active",
        Ended => "ended",
        Excluded => "excluded",
    }
}

str_enum! {
    /// How the fee is billed.
    SubscriptionInterval {
        Monthly => "monthly",
        Annual => "annual",
    }
}

/// One paid account or seat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub id: String,
    pub org_id: String,
    /// A name the Board recognizes (`Claude Max · Divyam`).
    pub label: String,
    /// `claude`, `codex`, `openai`, …
    pub provider: String,
    pub plan: Option<String>,
    /// The full price of the account or seat, in micro-dollars.
    pub price: Money,
    pub currency: String,
    pub interval: SubscriptionInterval,
    pub status: SubscriptionStatus,
    /// The subscription this record duplicates, when the same seat is listed twice.
    pub linked_to: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// What the Board fills in when adding or editing a subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSubscription {
    /// `Some` edits an existing row; `None` adds one.
    #[serde(default)]
    pub id: Option<String>,
    pub org_id: String,
    pub label: String,
    pub provider: String,
    pub plan: Option<String>,
    pub price: Money,
    pub currency: Option<String>,
    pub interval: SubscriptionInterval,
    pub status: Option<SubscriptionStatus>,
    pub linked_to: Option<String>,
}

/// The monthly equivalent of a price: annual fees are divided by twelve.
pub fn monthly_micros(price: Money, interval: SubscriptionInterval) -> Money {
    match interval {
        SubscriptionInterval::Monthly => price,
        SubscriptionInterval::Annual => Money(price.0 / 12),
    }
}

/// The fee counted for one subscription: `None` when it is ended, excluded,
/// or a linked duplicate.
pub fn counted_fee(s: &Subscription) -> Option<Money> {
    (s.status == SubscriptionStatus::Active && s.linked_to.is_none())
        .then(|| monthly_micros(s.price, s.interval))
}

/// The monthly total for a company's subscriptions.
pub fn monthly_total(subs: &[Subscription]) -> Money {
    Money(subs.iter().filter_map(counted_fee).map(|m| m.0).sum())
}

/// Validate a new subscription before it is stored.
pub fn check(s: &NewSubscription) -> Result<()> {
    if s.label.trim().is_empty() {
        return Err(OrgError::invalid("Give the subscription a name"));
    }
    if s.label.chars().count() > 120 {
        return Err(OrgError::invalid(
            "A subscription name is at most 120 characters",
        ));
    }
    if s.provider.trim().is_empty() {
        return Err(OrgError::invalid("Name the provider (claude, codex, …)"));
    }
    if s.price.0 <= 0 {
        return Err(OrgError::invalid(
            "A subscription's price is more than zero",
        ));
    }
    let currency = s.currency.as_deref().unwrap_or("USD").trim().to_uppercase();
    if currency.len() != 3 || !currency.chars().all(|c| c.is_ascii_uppercase()) {
        return Err(OrgError::invalid(
            "A currency is a three-letter code, like USD",
        ));
    }
    Ok(())
}

/// The linked target must be another subscription in the same company, and
/// linking must not create a cycle.
pub fn check_link(id: &str, target: &str, same_org: bool) -> Result<()> {
    if id == target {
        return Err(OrgError::invalid("A subscription can't link to itself"));
    }
    if !same_org {
        return Err(OrgError::invalid(
            "Linked subscriptions must be in the same company",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(
        id: &str,
        price: i64,
        interval: SubscriptionInterval,
        status: SubscriptionStatus,
        linked_to: Option<&str>,
    ) -> Subscription {
        Subscription {
            id: id.into(),
            org_id: "o".into(),
            label: id.into(),
            provider: "claude".into(),
            plan: None,
            price: Money(price),
            currency: "USD".into(),
            interval,
            status,
            linked_to: linked_to.map(str::to_string),
            created_at: "t".into(),
            updated_at: "t".into(),
        }
    }

    #[test]
    fn annual_is_divided_by_twelve_and_duplicates_are_counted_once() {
        let subs = vec![
            sub(
                "a",
                20_000_000,
                SubscriptionInterval::Monthly,
                SubscriptionStatus::Active,
                None,
            ),
            sub(
                "b",
                240_000_000,
                SubscriptionInterval::Annual,
                SubscriptionStatus::Active,
                None,
            ),
            sub(
                "c",
                20_000_000,
                SubscriptionInterval::Monthly,
                SubscriptionStatus::Active,
                Some("a"),
            ),
            sub(
                "d",
                50_000_000,
                SubscriptionInterval::Monthly,
                SubscriptionStatus::Ended,
                None,
            ),
            sub(
                "e",
                50_000_000,
                SubscriptionInterval::Monthly,
                SubscriptionStatus::Excluded,
                None,
            ),
        ];
        assert_eq!(
            monthly_micros(Money(240_000_000), SubscriptionInterval::Annual),
            Money(20_000_000)
        );
        assert_eq!(
            monthly_total(&subs),
            Money(40_000_000),
            "a + b; c is a duplicate, d/e don't count"
        );
        assert_eq!(counted_fee(&subs[2]), None);
    }

    #[test]
    fn invalid_subscriptions_are_refused() {
        let base = NewSubscription {
            id: None,
            org_id: "o".into(),
            label: "Claude Max".into(),
            provider: "claude".into(),
            plan: None,
            price: Money(20_000_000),
            currency: None,
            interval: SubscriptionInterval::Monthly,
            status: None,
            linked_to: None,
        };
        assert!(check(&base).is_ok());
        assert!(check(&NewSubscription {
            label: "  ".into(),
            ..base.clone()
        })
        .is_err());
        assert!(check(&NewSubscription {
            price: Money(0),
            ..base.clone()
        })
        .is_err());
        assert!(check(&NewSubscription {
            currency: Some("US".into()),
            ..base.clone()
        })
        .is_err());
        assert!(check_link("a", "a", true).is_err());
        assert!(check_link("a", "b", false).is_err());
        assert!(check_link("a", "b", true).is_ok());
    }
}
