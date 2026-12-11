//! Subscription rows (`ai_subscriptions`; feature
//! `budgets-costs/subscriptions`). Fees live apart from per-token cost events:
//! the Board edits a price, links a duplicate record for the same seat, and
//! ends or excludes tracking without rewriting history.
//!
//! Board-only writes, each with a Ledger entry. The pure rules are
//! `org_core::subscriptions`.

use org_core::subscriptions::{self, NewSubscription, Subscription, SubscriptionStatus};
use org_core::{Actor, Id, OrgError, Result};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::sql;
use crate::OrgStore;

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden("Only the Board changes subscriptions"))
    }
}

fn row_to_subscription(r: &Row<'_>) -> rusqlite::Result<Subscription> {
    Ok(Subscription {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        label: r.get("label")?,
        provider: r.get("provider")?,
        plan: r.get("plan")?,
        price: org_core::Money(r.get("price_micros")?),
        currency: r.get("currency")?,
        interval: sql::get_enum(
            r,
            "interval",
            org_core::subscriptions::SubscriptionInterval::parse,
        )?,
        status: sql::get_enum(r, "status", SubscriptionStatus::parse)?,
        linked_to: r.get("linked_to")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
    })
}

fn load(tx: &rusqlite::Connection, id: &str) -> Result<Subscription> {
    tx.query_row(
        "SELECT * FROM ai_subscriptions WHERE id = ?1",
        [id],
        row_to_subscription,
    )
    .optional()
    .map_err(sql::err)?
    .ok_or_else(|| OrgError::not_found("Subscription"))
}

impl OrgStore {
    /// Every subscription in a company, newest first.
    pub fn subscriptions(&self, org_id: &str) -> Result<Vec<Subscription>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT * FROM ai_subscriptions WHERE org_id = ?1 ORDER BY created_at DESC",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map([org_id], row_to_subscription)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Add or edit a subscription (Board only).
    pub fn save_subscription(&self, actor: &Actor, new: &NewSubscription) -> Result<Subscription> {
        board_only(actor)?;
        subscriptions::check(new)?;
        self.write(|tx, now| {
            let id = match &new.id {
                Some(id) => {
                    let existing = load(tx, id)?;
                    if existing.org_id != new.org_id {
                        return Err(OrgError::not_found("Subscription"));
                    }
                    if let Some(target) = &new.linked_to {
                        let linked = load(tx, target)?;
                        subscriptions::check_link(id, target, linked.org_id == new.org_id)?;
                    }
                    tx.execute(
                        "UPDATE ai_subscriptions SET label = ?2, provider = ?3, plan = ?4, price_micros = ?5, currency = ?6, interval = ?7, status = ?8, linked_to = ?9, updated_at = ?10 WHERE id = ?1",
                        params![id, new.label.trim(), new.provider.trim(), new.plan, new.price.0, new.currency.as_deref().unwrap_or("USD").trim().to_uppercase(), new.interval.as_str(), new.status.unwrap_or(SubscriptionStatus::Active).as_str(), new.linked_to, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                    id.clone()
                }
                None => {
                    let id = sql::new_id();
                    tx.execute(
                        "INSERT INTO ai_subscriptions (id, org_id, label, provider, plan, price_micros, currency, interval, status, linked_to, created_at, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                        params![id, new.org_id, new.label.trim(), new.provider.trim(), new.plan, new.price.0, new.currency.as_deref().unwrap_or("USD").trim().to_uppercase(), new.interval.as_str(), new.status.unwrap_or(SubscriptionStatus::Active).as_str(), new.linked_to, sql::ts(now)],
                    )
                    .map_err(sql::err)?;
                    id
                }
            };
            ledger::record(tx, now, Entry::new(&new.org_id, actor, "subscription.saved", "subscription", &id).details(json!({ "label": new.label, "price": new.price.0 })))?;
            load(tx, &id)
        })
    }

    /// End, exclude or reactivate a subscription (Board only).
    pub fn set_subscription_status(
        &self,
        actor: &Actor,
        id: &Id,
        status: SubscriptionStatus,
    ) -> Result<Subscription> {
        board_only(actor)?;
        self.write(|tx, now| {
            let s = load(tx, id)?;
            tx.execute(
                "UPDATE ai_subscriptions SET status = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, status.as_str(), sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(
                    &s.org_id,
                    actor,
                    "subscription.status_changed",
                    "subscription",
                    id,
                )
                .details(json!({ "status": status })),
            )?;
            load(tx, id)
        })
    }

    /// Mark this record as a duplicate of `linked_to`, or clear the link (Board only).
    pub fn link_subscription(
        &self,
        actor: &Actor,
        id: &Id,
        linked_to: Option<&str>,
    ) -> Result<Subscription> {
        board_only(actor)?;
        self.write(|tx, now| {
            let s = load(tx, id)?;
            if let Some(target) = linked_to {
                let t = load(tx, target)?;
                subscriptions::check_link(id, target, t.org_id == s.org_id)?;
            }
            tx.execute(
                "UPDATE ai_subscriptions SET linked_to = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, linked_to, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&s.org_id, actor, "subscription.linked", "subscription", id)
                    .details(json!({ "linkedTo": linked_to })),
            )?;
            load(tx, id)
        })
    }
}
