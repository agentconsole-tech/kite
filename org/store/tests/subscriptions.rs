//! Subscription accounting: monthly equivalents, duplicate links and
//! end/exclude, with the monthly total counted once per seat.

use org_core::subscriptions::{
    monthly_total, NewSubscription, SubscriptionInterval, SubscriptionStatus,
};
use org_core::{Actor, Money, OrgError};
use org_store::orgs::NewOrg;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("board".into())
}

fn org(s: &OrgStore) -> String {
    s.create_org(
        &board(),
        NewOrg {
            name: "Kite".into(),
            ..Default::default()
        },
    )
    .unwrap()
    .id
}

fn sub(org_id: &str, label: &str, price: i64, interval: SubscriptionInterval) -> NewSubscription {
    NewSubscription {
        id: None,
        org_id: org_id.into(),
        label: label.into(),
        provider: "claude".into(),
        plan: None,
        price: Money(price),
        currency: None,
        interval,
        status: None,
        linked_to: None,
    }
}

#[test]
fn fees_are_monthly_and_a_linked_duplicate_counts_once() {
    let s = OrgStore::open_in_memory().unwrap();
    let o = org(&s);
    let a = s
        .save_subscription(
            &board(),
            &sub(
                &o,
                "Claude Max · me",
                20_000_000,
                SubscriptionInterval::Monthly,
            ),
        )
        .unwrap();
    let b = s
        .save_subscription(
            &board(),
            &sub(
                &o,
                "Claude Max · annual",
                240_000_000,
                SubscriptionInterval::Annual,
            ),
        )
        .unwrap();
    let dup = s
        .save_subscription(
            &board(),
            &sub(
                &o,
                "Claude Max · duplicate",
                20_000_000,
                SubscriptionInterval::Monthly,
            ),
        )
        .unwrap();
    assert_eq!(
        monthly_total(&s.subscriptions(&o).unwrap()),
        Money(60_000_000)
    );
    s.link_subscription(&board(), &dup.id, Some(&a.id)).unwrap();
    assert_eq!(
        monthly_total(&s.subscriptions(&o).unwrap()),
        Money(40_000_000),
        "the duplicate is not counted"
    );
    s.set_subscription_status(&board(), &b.id, SubscriptionStatus::Ended)
        .unwrap();
    assert_eq!(
        monthly_total(&s.subscriptions(&o).unwrap()),
        Money(20_000_000)
    );
    assert!(matches!(
        s.set_subscription_status(&Actor::Agent("a".into()), &a.id, SubscriptionStatus::Ended),
        Err(OrgError::Forbidden { .. })
    ));
    assert!(
        s.link_subscription(&board(), &a.id, Some(&a.id)).is_err(),
        "no self-link"
    );
}

#[test]
fn another_company_cannot_be_linked() {
    let s = OrgStore::open_in_memory().unwrap();
    let (o1, o2) = (org(&s), org(&s));
    let a = s
        .save_subscription(
            &board(),
            &sub(&o1, "A", 10_000_000, SubscriptionInterval::Monthly),
        )
        .unwrap();
    let b = s
        .save_subscription(
            &board(),
            &sub(&o2, "B", 10_000_000, SubscriptionInterval::Monthly),
        )
        .unwrap();
    assert!(s.link_subscription(&board(), &a.id, Some(&b.id)).is_err());
    assert!(s.subscriptions(&o1).unwrap().iter().all(|x| x.org_id == o1));
}
