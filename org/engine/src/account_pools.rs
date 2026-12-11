//! Account pools at run start (feature `runs-adapters/model-accounts`; rules
//! `org_core::account_pools`, rows `org_store::account_pools`). An agent bound
//! to a pool runs on the member the router picks: the account (and model, if
//! the member sets one) replace the agent's own for that run only. The pick
//! is pinned to the task and written to the Ledger (`run.account_routed`).
//! When every account is over its threshold the run waits, without a retry
//! loop, until the earliest reset (at most an hour, at least a minute); when
//! no account can run at all, the Board gets a recovery item.

use org_core::account_pools::{route, PoolConfig, Route};
use org_core::{Actor, Agent, Id, Result, Task};
use org_store::account_pools::AccountPool;

use crate::{Engine, OrgEvent};

/// What routing decided for one run.
pub(crate) enum Routed {
    /// Run as this agent (account and model possibly from the pool).
    Run(Box<Agent>),
    /// Don't start now; the message says why, and when to look again (seconds).
    Wait(String, u64),
    /// Nothing in the pool can run; the Board must act.
    Stuck(String),
}

impl Engine {
    /// Pick the account for this run (see the module doc).
    pub(crate) fn route_account(&self, agent: &Agent, task: &Task, run_id: &Id) -> Result<Routed> {
        let Some(pool) = self.store.agent_pool(&agent.id)? else {
            return Ok(Routed::Run(Box::new(agent.clone())));
        };
        let usage: Vec<_> = pool
            .config
            .members
            .iter()
            .map(|m| self.executor.account_usage(&m.account_id))
            .collect();
        let pinned = self.store.pool_pin(&pool.id, &agent.id, &task.id)?;
        match route(&pool.config, &usage, pool.last_member.as_deref(), pinned.as_deref()) {
            Route::Selected { member, pinned } => {
                self.store.record_pool_pick(&pool.id, &agent.id, &task.id, run_id, &member.account_id, pinned)?;
                let mut a = agent.clone();
                a.account_id = Some(member.account_id);
                if member.model.is_some() {
                    a.model = member.model;
                }
                Ok(Routed::Run(Box::new(a)))
            }
            Route::Exhausted { retry_at } => {
                let wait = (retry_at - chrono::Utc::now().timestamp()).clamp(60, 3600) as u64;
                Ok(Routed::Wait(format!("Every account in the pool {} is over {}% of its limit; waiting for the first reset.", pool.config.name, pool.config.threshold_percent), wait))
            }
            Route::Unavailable => Ok(Routed::Stuck(format!("No account in the pool {} is signed in. Sign one in (Settings → Agents) or change the pool.", pool.config.name))),
        }
    }

    /// An org's account pools.
    pub fn account_pools(&self, org_id: &Id) -> Result<Vec<AccountPool>> {
        self.store.account_pools(org_id)
    }

    /// Create a pool.
    pub fn create_account_pool(
        &self,
        actor: &Actor,
        org_id: &Id,
        config: PoolConfig,
    ) -> Result<AccountPool> {
        let p = self.store.create_account_pool(actor, org_id, config)?;
        self.emit(OrgEvent::Org(org_id.clone()));
        Ok(p)
    }

    /// Change a pool.
    pub fn update_account_pool(
        &self,
        actor: &Actor,
        id: &Id,
        config: PoolConfig,
    ) -> Result<AccountPool> {
        let p = self.store.update_account_pool(actor, id, config)?;
        self.emit(OrgEvent::Org(p.org_id.clone()));
        Ok(p)
    }

    /// Delete a pool; its agents use their own account again.
    pub fn delete_account_pool(&self, actor: &Actor, id: &Id) -> Result<()> {
        let org = self.store.account_pool(id)?.org_id;
        self.store.delete_account_pool(actor, id)?;
        self.emit(OrgEvent::Org(org));
        Ok(())
    }

    /// Bind an agent to a pool (or back to its own account) and look for work.
    pub fn set_agent_pool(
        &self,
        actor: &Actor,
        agent_id: &Id,
        pool_id: Option<&Id>,
    ) -> Result<Option<AccountPool>> {
        let out = self.store.set_agent_pool(actor, agent_id, pool_id)?;
        self.emit(OrgEvent::Agent(agent_id.clone()));
        self.poke();
        Ok(out)
    }
}
