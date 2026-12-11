//! Account pools and routing (`ai_connection_pools`,
//! `ai_connection_router_cursors`, `ai_connection_task_pins`;
//! feature `runs-adapters/model-accounts`). Pure rules; storage is
//! `org_store::account_pools`, the choice is made at run start in the engine.
//!
//! A pool is a named list of the agent CLI's accounts (each with an optional
//! model). An agent bound to a pool gets one member per run:
//! - **Affinity**: a task keeps the member it started on while that member can
//!   still run, so a conversation never hops accounts mid-task.
//! - **round_robin**: the next signed-in member after the last one picked.
//! - **usage_aware**: the same, skipping members whose latest known usage (the
//!   CLI's own rate-limit report) is at or above `threshold_percent`. Unknown
//!   usage counts as free. When every signed-in member is over, the run waits
//!   until the earliest reset.
//!
//! Kite differences: members are local accounts (`agent-store`), not delegated
//! connection grants, and there's no plugin router: these two modes are built in.

use serde::{Deserialize, Serialize};

use crate::error::{OrgError, Result};

str_enum!(
    /// How a pool picks a member.
    #[derive(Default)]
    PoolMode {
        #[default]
        RoundRobin => "round_robin",
        UsageAware => "usage_aware",
    }
);

/// One account in a pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolMember {
    pub account_id: String,
    /// Model to use on this account; `None` = the agent's own.
    #[serde(default)]
    pub model: Option<String>,
}

/// A pool's settings, as the Board edits them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolConfig {
    pub name: String,
    #[serde(default)]
    pub mode: PoolMode,
    /// usage_aware skips a member at or above this (1–100).
    #[serde(default = "default_threshold")]
    pub threshold_percent: u8,
    pub members: Vec<PoolMember>,
}

fn default_threshold() -> u8 {
    90
}

/// Most members a pool may have.
pub const MAX_MEMBERS: usize = 20;

/// Checks a pool: a name, 1–[`MAX_MEMBERS`] distinct accounts, a threshold of 1–100.
/// Returns it trimmed.
pub fn check_pool(mut cfg: PoolConfig) -> Result<PoolConfig> {
    cfg.name = cfg.name.trim().to_string();
    if cfg.name.is_empty() || cfg.name.chars().count() > 80 {
        return Err(OrgError::invalid(
            "Give the pool a name of up to 80 characters",
        ));
    }
    if cfg.members.is_empty() || cfg.members.len() > MAX_MEMBERS {
        return Err(OrgError::invalid(format!(
            "A pool has 1 to {MAX_MEMBERS} accounts"
        )));
    }
    if !(1..=100).contains(&cfg.threshold_percent) {
        return Err(OrgError::invalid("The usage threshold is 1 to 100 percent"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for m in &mut cfg.members {
        m.account_id = m.account_id.trim().to_string();
        m.model = m
            .model
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if m.account_id.is_empty() || !seen.insert(m.account_id.clone()) {
            return Err(OrgError::invalid("Each account can be in a pool once"));
        }
    }
    Ok(cfg)
}

/// What's known about one member's account right now.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MemberUsage {
    pub account_id: String,
    /// `false` = known to be signed out; such a member is skipped.
    pub signed_in: bool,
    /// Highest window use, 0.0–1.0, from the CLI's last report; `None` = unknown.
    pub utilization: Option<f64>,
    /// When that window resets (unix seconds).
    pub resets_at: Option<i64>,
}

/// The router's answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Route {
    /// Use this member. `pinned`: kept from earlier in the same task.
    Selected { member: PoolMember, pinned: bool },
    /// Every signed-in member is over the threshold; try again at `retry_at` (unix seconds).
    Exhausted { retry_at: i64 },
    /// No member can run (all signed out or missing).
    Unavailable,
}

/// Pick a member for one run (see the module doc). `last` is the pool's
/// cursor, `pinned` the member this task used before.
pub fn route(
    cfg: &PoolConfig,
    usage: &[MemberUsage],
    last: Option<&str>,
    pinned: Option<&str>,
) -> Route {
    let info = |id: &str| usage.iter().find(|u| u.account_id == id);
    let can_run = |m: &PoolMember| info(&m.account_id).is_none_or(|u| u.signed_in);
    let under = |m: &PoolMember| match cfg.mode {
        PoolMode::RoundRobin => true,
        PoolMode::UsageAware => info(&m.account_id)
            .and_then(|u| u.utilization)
            .is_none_or(|x| x * 100.0 < f64::from(cfg.threshold_percent)),
    };
    if let Some(m) = pinned.and_then(|p| cfg.members.iter().find(|m| m.account_id == p)) {
        if can_run(m) && under(m) {
            return Route::Selected {
                member: m.clone(),
                pinned: true,
            };
        }
    }
    let n = cfg.members.len();
    let start = last
        .and_then(|l| cfg.members.iter().position(|m| m.account_id == l))
        .map_or(0, |i| i + 1);
    let order = (0..n).map(|k| &cfg.members[(start + k) % n]);
    let runnable: Vec<&PoolMember> = order.filter(|m| can_run(m)).collect();
    if let Some(m) = runnable.iter().find(|m| under(m)) {
        return Route::Selected {
            member: (*m).clone(),
            pinned: false,
        };
    }
    if runnable.is_empty() {
        return Route::Unavailable;
    }
    let retry_at = runnable
        .iter()
        .filter_map(|m| info(&m.account_id).and_then(|u| u.resets_at))
        .min()
        .unwrap_or(0);
    Route::Exhausted { retry_at }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(mode: PoolMode) -> PoolConfig {
        let m = |id: &str| PoolMember {
            account_id: id.into(),
            model: None,
        };
        PoolConfig {
            name: "Max plans".into(),
            mode,
            threshold_percent: 80,
            members: vec![m("a"), m("b"), m("c")],
        }
    }
    fn used(id: &str, u: f64, reset: i64) -> MemberUsage {
        MemberUsage {
            account_id: id.into(),
            signed_in: true,
            utilization: Some(u),
            resets_at: Some(reset),
        }
    }
    fn picked(r: Route) -> String {
        match r {
            Route::Selected { member, .. } => member.account_id,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn round_robin_rotates_and_skips_signed_out() {
        let p = pool(PoolMode::RoundRobin);
        assert_eq!(picked(route(&p, &[], None, None)), "a");
        assert_eq!(picked(route(&p, &[], Some("a"), None)), "b");
        assert_eq!(picked(route(&p, &[], Some("c"), None)), "a", "wraps");
        let out = [MemberUsage {
            account_id: "b".into(),
            signed_in: false,
            ..Default::default()
        }];
        assert_eq!(picked(route(&p, &out, Some("a"), None)), "c");
        // Round robin ignores usage.
        assert_eq!(
            picked(route(&p, &[used("b", 0.99, 5)], Some("a"), None)),
            "b"
        );
        let all_out: Vec<_> = ["a", "b", "c"]
            .iter()
            .map(|id| MemberUsage {
                account_id: (*id).into(),
                signed_in: false,
                ..Default::default()
            })
            .collect();
        assert_eq!(route(&p, &all_out, None, None), Route::Unavailable);
    }

    #[test]
    fn usage_aware_skips_busy_accounts_and_waits_for_the_first_reset() {
        let p = pool(PoolMode::UsageAware);
        assert_eq!(picked(route(&p, &[used("a", 0.85, 100)], None, None)), "b");
        assert_eq!(
            picked(route(&p, &[used("a", 0.79, 100)], None, None)),
            "a",
            "below 80%"
        );
        let full = [
            used("a", 0.9, 300),
            used("b", 0.95, 200),
            used("c", 0.8, 250),
        ];
        assert_eq!(
            route(&p, &full, None, None),
            Route::Exhausted { retry_at: 200 }
        );
    }

    #[test]
    fn a_task_keeps_its_account_while_it_can() {
        let p = pool(PoolMode::UsageAware);
        assert_eq!(
            route(&p, &[], Some("a"), Some("c")),
            Route::Selected {
                member: p.members[2].clone(),
                pinned: true
            }
        );
        // Over the threshold: moves on.
        assert_eq!(
            picked(route(&p, &[used("c", 0.9, 1)], Some("a"), Some("c"))),
            "b"
        );
        // A pin to an account no longer in the pool is ignored.
        assert_eq!(picked(route(&p, &[], None, Some("gone"))), "a");
    }

    #[test]
    fn pools_are_checked() {
        let ok = check_pool(PoolConfig {
            name: "  P ".into(),
            mode: PoolMode::RoundRobin,
            threshold_percent: 90,
            members: vec![PoolMember {
                account_id: " a ".into(),
                model: Some(" ".into()),
            }],
        })
        .unwrap();
        assert_eq!(
            (
                ok.name.as_str(),
                ok.members[0].account_id.as_str(),
                ok.members[0].model.clone()
            ),
            ("P", "a", None)
        );
        assert!(check_pool(PoolConfig {
            members: vec![],
            ..ok.clone()
        })
        .is_err());
        assert!(check_pool(PoolConfig {
            members: vec![ok.members[0].clone(), ok.members[0].clone()],
            ..ok.clone()
        })
        .is_err());
        assert!(check_pool(PoolConfig {
            threshold_percent: 0,
            ..ok
        })
        .is_err());
    }
}
