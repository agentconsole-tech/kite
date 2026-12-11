//! Account pools, store v41 `account_pools`, `agent_account_pools`,
//! `account_pool_pins` (rules: `org_core::account_pools`). A pool's members
//! are saved as JSON with its cursor (`last_member`); an agent is bound to at
//! most one pool; a pin keeps a task on the account it started with.

use org_core::account_pools::{check_pool, PoolConfig};
use org_core::{Actor, Id, OrgError, Result, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use serde_json::json;

use crate::ledger::{self, Entry};
use crate::{sql, OrgStore};

/// A saved pool with the agents bound to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountPool {
    pub id: Id,
    pub org_id: Id,
    #[serde(flatten)]
    pub config: PoolConfig,
    /// The member picked last (round-robin cursor).
    pub last_member: Option<String>,
    pub agent_ids: Vec<Id>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

fn board_only(actor: &Actor) -> Result<()> {
    if matches!(actor, Actor::Board(_)) {
        Ok(())
    } else {
        Err(OrgError::forbidden(
            "Only the Board can change account pools",
        ))
    }
}

fn row(r: &Row<'_>) -> rusqlite::Result<(Id, Id, String, Option<String>, Timestamp, Timestamp)> {
    Ok((
        r.get("id")?,
        r.get("org_id")?,
        r.get("config")?,
        r.get("last_member")?,
        sql::get_ts(r, "created_at")?,
        sql::get_ts(r, "updated_at")?,
    ))
}

fn load(c: &Connection, id: &str) -> Result<AccountPool> {
    let (id, org_id, config, last_member, created_at, updated_at) = c
        .query_row("SELECT * FROM account_pools WHERE id = ?1", [id], row)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Account pool"))?;
    let config: PoolConfig =
        serde_json::from_str(&config).map_err(|e| OrgError::storage(e.to_string()))?;
    let mut stmt = c
        .prepare("SELECT agent_id FROM agent_account_pools WHERE pool_id = ?1 ORDER BY agent_id")
        .map_err(sql::err)?;
    let agent_ids = stmt
        .query_map([&id], |r| r.get(0))
        .map_err(sql::err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(sql::err)?;
    Ok(AccountPool {
        id,
        org_id,
        config,
        last_member,
        agent_ids,
        created_at,
        updated_at,
    })
}

impl OrgStore {
    /// Create a pool (checked by `check_pool`).
    pub fn create_account_pool(
        &self,
        actor: &Actor,
        org_id: &Id,
        config: PoolConfig,
    ) -> Result<AccountPool> {
        board_only(actor)?;
        let config = check_pool(config)?;
        self.write(|tx, now| {
            crate::orgs::load_org(tx, org_id)?;
            let id = sql::new_id();
            let text = serde_json::to_string(&config).map_err(|e| OrgError::storage(e.to_string()))?;
            tx.execute("INSERT INTO account_pools (id, org_id, name, config, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)", params![id, org_id, config.name, text, sql::ts(now)]).map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(org_id, actor, "account_pool.created", "org", org_id).details(json!({ "poolId": id, "name": config.name, "mode": config.mode, "members": config.members.len() })))?;
            load(tx, &id)
        })
    }

    /// Replace a pool's settings. Pins to accounts no longer in it are dropped.
    pub fn update_account_pool(
        &self,
        actor: &Actor,
        id: &Id,
        config: PoolConfig,
    ) -> Result<AccountPool> {
        board_only(actor)?;
        let config = check_pool(config)?;
        self.write(|tx, now| {
            let p = load(tx, id)?;
            let text = serde_json::to_string(&config).map_err(|e| OrgError::storage(e.to_string()))?;
            tx.execute("UPDATE account_pools SET name = ?2, config = ?3, updated_at = ?4 WHERE id = ?1", params![id, config.name, text, sql::ts(now)]).map_err(sql::err)?;
            let keep: Vec<String> = config.members.iter().map(|m| m.account_id.clone()).collect();
            let mut stmt = tx.prepare("SELECT DISTINCT account_id FROM account_pool_pins WHERE pool_id = ?1").map_err(sql::err)?;
            let pinned: Vec<String> = stmt.query_map([id], |r| r.get(0)).map_err(sql::err)?.collect::<rusqlite::Result<_>>().map_err(sql::err)?;
            for a in pinned.iter().filter(|a| !keep.contains(a)) {
                tx.execute("DELETE FROM account_pool_pins WHERE pool_id = ?1 AND account_id = ?2", params![id, a]).map_err(sql::err)?;
            }
            ledger::record(tx, now, Entry::new(&p.org_id, actor, "account_pool.updated", "org", &p.org_id).details(json!({ "poolId": id, "name": config.name, "mode": config.mode, "members": config.members.len() })))?;
            load(tx, id)
        })
    }

    /// Delete a pool; its agents go back to their own account.
    pub fn delete_account_pool(&self, actor: &Actor, id: &Id) -> Result<()> {
        board_only(actor)?;
        self.write(|tx, now| {
            let p = load(tx, id)?;
            tx.execute("DELETE FROM account_pools WHERE id = ?1", [id])
                .map_err(sql::err)?;
            ledger::record(
                tx,
                now,
                Entry::new(&p.org_id, actor, "account_pool.deleted", "org", &p.org_id)
                    .details(json!({ "poolId": id, "name": p.config.name })),
            )?;
            Ok(())
        })
    }

    /// One pool.
    pub fn account_pool(&self, id: &Id) -> Result<AccountPool> {
        self.read(|c| load(c, id))
    }

    /// An org's pools, by name.
    pub fn account_pools(&self, org_id: &Id) -> Result<Vec<AccountPool>> {
        self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT id FROM account_pools WHERE org_id = ?1 ORDER BY name COLLATE NOCASE",
                )
                .map_err(sql::err)?;
            let ids: Vec<String> = stmt
                .query_map([org_id], |r| r.get(0))
                .map_err(sql::err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(sql::err)?;
            ids.iter().map(|id| load(c, id)).collect()
        })
    }

    /// Bind an agent to a pool, or (`None`) back to its own account.
    pub fn set_agent_pool(
        &self,
        actor: &Actor,
        agent_id: &Id,
        pool_id: Option<&Id>,
    ) -> Result<Option<AccountPool>> {
        board_only(actor)?;
        self.write(|tx, now| {
            let agent = crate::agents::load_agent(tx, agent_id)?;
            tx.execute(
                "DELETE FROM agent_account_pools WHERE agent_id = ?1",
                [agent_id],
            )
            .map_err(sql::err)?;
            let out = match pool_id {
                Some(p) => {
                    let pool = load(tx, p)?;
                    if pool.org_id != agent.org_id {
                        return Err(OrgError::not_found("Account pool"));
                    }
                    tx.execute(
                        "INSERT INTO agent_account_pools (agent_id, pool_id) VALUES (?1, ?2)",
                        params![agent_id, p],
                    )
                    .map_err(sql::err)?;
                    Some(load(tx, p)?)
                }
                None => None,
            };
            ledger::record(
                tx,
                now,
                Entry::new(
                    &agent.org_id,
                    actor,
                    "agent.account_pool_set",
                    "agent",
                    agent_id,
                )
                .agent_opt(Some(agent_id))
                .details(json!({ "poolId": pool_id })),
            )?;
            Ok(out)
        })
    }

    /// The pool an agent is bound to, if any.
    pub fn agent_pool(&self, agent_id: &Id) -> Result<Option<AccountPool>> {
        self.read(|c| {
            let id: Option<String> = c
                .query_row(
                    "SELECT pool_id FROM agent_account_pools WHERE agent_id = ?1",
                    [agent_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql::err)?;
            id.map(|id| load(c, &id)).transpose()
        })
    }

    /// The account this agent used for this task in this pool before.
    pub fn pool_pin(&self, pool_id: &Id, agent_id: &Id, task_id: &Id) -> Result<Option<String>> {
        self.read(|c| c.query_row("SELECT account_id FROM account_pool_pins WHERE pool_id = ?1 AND agent_id = ?2 AND task_id = ?3", params![pool_id, agent_id, task_id], |r| r.get(0)).optional().map_err(sql::err))
    }

    /// Record a pick: moves the cursor, pins the task, and writes `run.account_routed`.
    pub fn record_pool_pick(
        &self,
        pool_id: &Id,
        agent_id: &Id,
        task_id: &Id,
        run_id: &Id,
        account_id: &str,
        pinned: bool,
    ) -> Result<()> {
        self.write(|tx, now| {
            let p = load(tx, pool_id)?;
            if !pinned {
                tx.execute("UPDATE account_pools SET last_member = ?2 WHERE id = ?1", params![pool_id, account_id]).map_err(sql::err)?;
            }
            tx.execute(
                "INSERT INTO account_pool_pins (pool_id, agent_id, task_id, account_id) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(pool_id, agent_id, task_id) DO UPDATE SET account_id = excluded.account_id",
                params![pool_id, agent_id, task_id, account_id],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&p.org_id, &Actor::System, "run.account_routed", "run", run_id).agent_opt(Some(agent_id)).details(json!({ "poolId": pool_id, "pool": p.config.name, "accountId": account_id, "kept": pinned, "taskId": task_id })))?;
            Ok(())
        })
    }
}
