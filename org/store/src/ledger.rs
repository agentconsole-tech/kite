//! The Ledger (`activity_log`, feature `activity/activity`): an
//! append-only record of every change, with who did it, what, to which
//! record, and from which run. [`record`](crate::ledger::record) is the only writer and runs inside
//! the caller's transaction. The table's triggers reject UPDATE and DELETE.
//!
//! Reads page backwards by `seq` (keyset, never OFFSET) so large ledgers
//! stay fast, and the same filters drive the CSV export.
//!
//! **Hash chain (v49).** The triggers stop Kite's own code, not a process
//! that edits the file. So each row also stores `hash` = SHA-256 of the
//! previous row's hash and its own fields, and [`OrgStore::verify_ledger`]
//! recomputes the chain: an edited, inserted or deleted row breaks it from
//! there on. Anyone who can write the file could recompute the whole chain,
//! so the engine also keeps the latest head (a [`LedgerHead`](crate::ledger::LedgerHead)) somewhere the
//! database can't reach (the Keychain) and verification checks that row
//! still matches. Rows written before v49 have no hash and aren't checked.

use org_core::{Actor, Id, LedgerEntry, Result, Timestamp};
use rusqlite::{params_from_iter, types::Value, Row, Transaction};
use serde::{Deserialize, Serialize};

use crate::sql;
use crate::OrgStore;

/// What to write. Built with [`Entry::new`] and the optional setters.
pub struct Entry<'a> {
    org_id: &'a str,
    actor: &'a Actor,
    action: &'a str,
    entity_type: &'a str,
    entity_id: &'a str,
    agent_id: Option<&'a str>,
    run_id: Option<&'a str>,
    details: serde_json::Value,
}

impl<'a> Entry<'a> {
    /// An entry: who did `action` to which record.
    pub fn new(
        org_id: &'a str,
        actor: &'a Actor,
        action: &'a str,
        entity_type: &'a str,
        entity_id: &'a str,
    ) -> Self {
        // An agent acting is always the agent the entry is about, unless set.
        let agent_id = match actor {
            Actor::Agent(id) => Some(id.as_str()),
            _ => None,
        };
        Entry {
            org_id,
            actor,
            action,
            entity_type,
            entity_id,
            agent_id,
            run_id: None,
            details: serde_json::Value::Object(Default::default()),
        }
    }
    /// The agent the entry is about.
    pub fn agent(mut self, agent_id: &'a str) -> Self {
        self.agent_id = Some(agent_id);
        self
    }
    /// The agent the entry is about, if any (keeps an acting agent otherwise).
    pub fn agent_opt(mut self, agent_id: Option<&'a str>) -> Self {
        if agent_id.is_some() {
            self.agent_id = agent_id;
        }
        self
    }
    /// The run it came from.
    pub fn run(mut self, run_id: &'a str) -> Self {
        self.run_id = Some(run_id);
        self
    }
    /// The run it came from, if any.
    pub fn run_opt(mut self, run_id: Option<&'a str>) -> Self {
        self.run_id = run_id;
        self
    }
    /// Structured details (shown in Audit, exported in CSV).
    pub fn details(mut self, details: serde_json::Value) -> Self {
        self.details = details;
        self
    }
}

/// Where the chain starts (the hash before the first chained row).
pub const CHAIN_GENESIS: &str = "kite-ledger-v49";

/// SHA-256 (hex) of the previous hash and a row's stored fields, joined by
/// the unit separator (missing values are empty).
pub fn chain_hash(prev: &str, fields: [&str; 11]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(prev.as_bytes());
    for f in fields {
        h.update([0x1f]);
        h.update(f.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn last_hash(tx: &Transaction<'_>) -> Result<String> {
    use rusqlite::OptionalExtension;
    Ok(tx
        .query_row("SELECT hash FROM ledger WHERE hash IS NOT NULL ORDER BY seq DESC LIMIT 1", [], |r| r.get::<_, String>(0))
        .optional()
        .map_err(sql::err)?
        .unwrap_or_else(|| CHAIN_GENESIS.to_string()))
}

/// Append one entry inside `tx`, chained to the one before it.
pub fn record(tx: &Transaction<'_>, now: Timestamp, e: Entry<'_>) -> Result<()> {
    let id = sql::new_id();
    let details = e.details.to_string();
    let at = sql::ts(now);
    let hash = chain_hash(
        &last_hash(tx)?,
        [
            &id,
            e.org_id,
            e.actor.type_str(),
            e.actor.id_str(),
            e.action,
            e.entity_type,
            e.entity_id,
            e.agent_id.unwrap_or(""),
            e.run_id.unwrap_or(""),
            &details,
            &at,
        ],
    );
    tx.execute(
        "INSERT INTO ledger (id, org_id, actor_type, actor_id, action, entity_type, entity_id, agent_id, run_id, details, created_at, hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        rusqlite::params![
            id,
            e.org_id,
            e.actor.type_str(),
            e.actor.id_str(),
            e.action,
            e.entity_type,
            e.entity_id,
            e.agent_id,
            e.run_id,
            details,
            at,
            hash,
        ],
    )
    .map_err(sql::err)?;
    Ok(())
}

/// The newest chained row: what the engine anchors outside the database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerHead {
    pub seq: i64,
    pub hash: String,
}

impl LedgerHead {
    /// `seq:hash`, as kept in the Keychain.
    pub fn encode(&self) -> String {
        format!("{}:{}", self.seq, self.hash)
    }
    /// Parse [`LedgerHead::encode`]'s text.
    pub fn decode(s: &str) -> Option<LedgerHead> {
        let (seq, hash) = s.split_once(':')?;
        Some(LedgerHead { seq: seq.parse().ok()?, hash: hash.to_string() })
    }
}

/// What [`OrgStore::verify_ledger`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChainCheck {
    /// Chained rows checked.
    pub checked: u64,
    /// Rows from before the chain (not checkable).
    pub unchained: u64,
    /// The first row whose hash doesn't follow (edited, inserted, or the row
    /// before it was deleted). `None` = the chain holds.
    pub broken_at: Option<i64>,
    /// The anchored head: `Some(true)` = that row is there and unchanged,
    /// `Some(false)` = missing or different, `None` = no anchor given.
    pub anchor_ok: Option<bool>,
}

impl ChainCheck {
    /// The chain holds and the anchor (if any) matches.
    pub fn ok(&self) -> bool {
        self.broken_at.is_none() && self.anchor_ok != Some(false)
    }
}

/// Filters for Ledger → Activity (agent, responsible user,
/// action, entity, date range).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LedgerQuery {
    pub org_id: Id,
    /// `board` | `agent` | `system`.
    pub actor_type: Option<String>,
    pub agent_id: Option<Id>,
    /// Prefix match, e.g. `task.` for every task event.
    pub action_prefix: Option<String>,
    pub entity_type: Option<String>,
    pub entity_id: Option<Id>,
    pub from: Option<Timestamp>,
    pub to: Option<Timestamp>,
    /// Page cursor: only entries older than this `seq`.
    pub before_seq: Option<i64>,
    pub limit: Option<u32>,
}

/// A Ledger entry with its sequence number (the paging key).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerRow {
    pub seq: i64,
    #[serde(flatten)]
    pub entry: LedgerEntry,
}

/// One page of the Ledger, newest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerPage {
    pub rows: Vec<LedgerRow>,
    /// Pass as `beforeSeq` to load older rows; `None` = no more.
    pub next_before_seq: Option<i64>,
}

const DEFAULT_LIMIT: u32 = 100;
const MAX_LIMIT: u32 = 1000;

fn where_clause(q: &LedgerQuery) -> (String, Vec<Value>) {
    let mut clauses = vec!["org_id = ?".to_string()];
    let mut args: Vec<Value> = vec![q.org_id.clone().into()];
    let mut push = |clause: &str, v: Value| {
        clauses.push(clause.to_string());
        args.push(v);
    };
    if let Some(v) = &q.actor_type {
        push("actor_type = ?", v.clone().into());
    }
    if let Some(v) = &q.agent_id {
        push("agent_id = ?", v.clone().into());
    }
    if let Some(v) = &q.action_prefix {
        // Escape LIKE wildcards so `task_` doesn't match `taskX`.
        let escaped = v
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        push("action LIKE ? ESCAPE '\\'", format!("{escaped}%").into());
    }
    if let Some(v) = &q.entity_type {
        push("entity_type = ?", v.clone().into());
    }
    if let Some(v) = &q.entity_id {
        push("entity_id = ?", v.clone().into());
    }
    if let Some(v) = q.from {
        push("created_at >= ?", sql::ts(v).into());
    }
    if let Some(v) = q.to {
        push("created_at < ?", sql::ts(v).into());
    }
    if let Some(v) = q.before_seq {
        push("seq < ?", v.into());
    }
    (clauses.join(" AND "), args)
}

pub(crate) fn row_to_ledger(r: &Row<'_>) -> rusqlite::Result<LedgerRow> {
    Ok(LedgerRow {
        seq: r.get("seq")?,
        entry: LedgerEntry {
            id: r.get("id")?,
            org_id: r.get("org_id")?,
            actor: sql::get_actor(r, "actor_type", "actor_id")?,
            action: r.get("action")?,
            entity_type: r.get("entity_type")?,
            entity_id: r.get("entity_id")?,
            agent_id: r.get("agent_id")?,
            run_id: r.get("run_id")?,
            details: sql::get_json(r, "details")?,
            created_at: sql::get_ts(r, "created_at")?,
        },
    })
}

impl OrgStore {
    /// The newest chained Ledger row, if any.
    pub fn ledger_head(&self) -> Result<Option<LedgerHead>> {
        use rusqlite::OptionalExtension;
        self.read(|c| {
            c.query_row("SELECT seq, hash FROM ledger WHERE hash IS NOT NULL ORDER BY seq DESC LIMIT 1", [], |r| {
                Ok(LedgerHead { seq: r.get(0)?, hash: r.get(1)? })
            })
            .optional()
            .map_err(sql::err)
        })
    }

    /// Recompute the hash chain from its first row, and check `anchor` (a
    /// head saved outside the database) is still there unchanged.
    pub fn verify_ledger(&self, anchor: Option<&LedgerHead>) -> Result<ChainCheck> {
        self.read(|c| {
            let mut out = ChainCheck {
                unchained: c.query_row("SELECT COUNT(*) FROM ledger WHERE hash IS NULL", [], |r| r.get::<_, i64>(0)).map_err(sql::err)? as u64,
                ..Default::default()
            };
            let mut stmt = c
                .prepare("SELECT seq, id, org_id, actor_type, actor_id, action, entity_type, entity_id, COALESCE(agent_id, ''), COALESCE(run_id, ''), details, created_at, hash FROM ledger WHERE hash IS NOT NULL ORDER BY seq")
                .map_err(sql::err)?;
            let mut rows = stmt.query([]).map_err(sql::err)?;
            let mut prev = CHAIN_GENESIS.to_string();
            let mut anchor_seen = false;
            while let Some(r) = rows.next().map_err(sql::err)? {
                let seq: i64 = r.get(0).map_err(sql::err)?;
                let f: Vec<String> = (1..=11).map(|i| r.get::<_, String>(i)).collect::<rusqlite::Result<_>>().map_err(sql::err)?;
                let stored: String = r.get(12).map_err(sql::err)?;
                let want = chain_hash(&prev, [&f[0], &f[1], &f[2], &f[3], &f[4], &f[5], &f[6], &f[7], &f[8], &f[9], &f[10]]);
                if want != stored && out.broken_at.is_none() {
                    out.broken_at = Some(seq);
                }
                if let Some(a) = anchor.filter(|a| a.seq == seq) {
                    anchor_seen = a.hash == stored;
                }
                out.checked += 1;
                prev = stored;
            }
            out.anchor_ok = anchor.map(|_| anchor_seen);
            Ok(out)
        })
    }

    /// Does the chain still follow from `anchor` (that row unchanged, every
    /// row after it chained)? The cheap check before moving the anchor on;
    /// no anchor = the whole chain.
    pub fn chain_holds_since(&self, anchor: Option<&LedgerHead>) -> Result<bool> {
        let Some(a) = anchor else {
            return Ok(self.verify_ledger(None)?.ok());
        };
        self.read(|c| {
            let mut stmt = c
                .prepare("SELECT seq, id, org_id, actor_type, actor_id, action, entity_type, entity_id, COALESCE(agent_id, ''), COALESCE(run_id, ''), details, created_at, hash FROM ledger WHERE hash IS NOT NULL AND seq >= ?1 ORDER BY seq")
                .map_err(sql::err)?;
            let mut rows = stmt.query([a.seq]).map_err(sql::err)?;
            let mut prev: Option<String> = None;
            while let Some(r) = rows.next().map_err(sql::err)? {
                let seq: i64 = r.get(0).map_err(sql::err)?;
                let stored: String = r.get(12).map_err(sql::err)?;
                match &prev {
                    None => {
                        if seq != a.seq || stored != a.hash {
                            return Ok(false);
                        }
                    }
                    Some(p) => {
                        let f: Vec<String> = (1..=11).map(|i| r.get::<_, String>(i)).collect::<rusqlite::Result<_>>().map_err(sql::err)?;
                        if chain_hash(p, [&f[0], &f[1], &f[2], &f[3], &f[4], &f[5], &f[6], &f[7], &f[8], &f[9], &f[10]]) != stored {
                            return Ok(false);
                        }
                    }
                }
                prev = Some(stored);
            }
            Ok(prev.is_some())
        })
    }

    /// Newest first, one page.
    pub fn ledger(&self, q: &LedgerQuery) -> Result<LedgerPage> {
        let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let (clause, mut args) = where_clause(q);
        args.push(((limit + 1) as i64).into());
        self.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT * FROM ledger WHERE {clause} ORDER BY seq DESC LIMIT ?"
                ))
                .map_err(sql::err)?;
            let mut rows: Vec<LedgerRow> = stmt
                .query_map(params_from_iter(args), row_to_ledger)
                .map_err(sql::err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(sql::err)?;
            let next_before_seq = if rows.len() > limit as usize {
                rows.truncate(limit as usize);
                rows.last().map(|r| r.seq)
            } else {
                None
            };
            Ok(LedgerPage {
                rows,
                next_before_seq,
            })
        })
    }

    /// Every matching entry (ignores `limit` / `before_seq`), oldest first, as CSV.
    pub fn ledger_csv(&self, q: &LedgerQuery) -> Result<String> {
        let q = LedgerQuery {
            before_seq: None,
            limit: None,
            ..q.clone()
        };
        let (clause, args) = where_clause(&q);
        self.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT * FROM ledger WHERE {clause} ORDER BY seq ASC"
                ))
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(params_from_iter(args), row_to_ledger)
                .map_err(sql::err)?;
            let mut out = String::from(
                "time,actor_type,actor_id,action,entity_type,entity_id,agent_id,run_id,details\n",
            );
            for row in rows {
                let e = row.map_err(sql::err)?.entry;
                let cells = [
                    sql::ts(e.created_at),
                    e.actor.type_str().to_string(),
                    e.actor.id_str().to_string(),
                    e.action,
                    e.entity_type,
                    e.entity_id,
                    e.agent_id.unwrap_or_default(),
                    e.run_id.unwrap_or_default(),
                    e.details.to_string(),
                ];
                out.push_str(
                    &cells
                        .iter()
                        .map(|c| csv_cell(c))
                        .collect::<Vec<_>>()
                        .join(","),
                );
                out.push('\n');
            }
            Ok(out)
        })
    }
}

/// RFC 4180 quoting, plus a leading `'` on cells a spreadsheet would run as
/// a formula (CSV injection).
fn csv_cell(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::csv_cell;

    #[test]
    fn csv_quoting_and_formula_guard() {
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_cell("=SUM(A1)"), "'=SUM(A1)");
    }
}

// ─── Timeline ────────────────────────────────────────────────────────────────

/// One day of the company's history (feature `activity/timeline`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineDay {
    /// `YYYY-MM-DD` in the viewer's time zone.
    pub date: String,
    pub tasks_created: u32,
    pub tasks_done: u32,
    pub runs: u32,
    pub failed_runs: u32,
    pub decisions: u32,
    pub spend: org_core::Money,
    /// The moments worth reading, newest first (at most 8).
    pub highlights: Vec<LedgerRow>,
}

const HIGHLIGHT_LIMIT: usize = 8;

fn is_highlight(e: &LedgerEntry) -> bool {
    match e.action.as_str() {
        "task.status_changed" => e.details.get("to").and_then(|v| v.as_str()) == Some("done"),
        "run.finished" => matches!(
            e.details.get("status").and_then(|v| v.as_str()),
            Some("failed") | Some("timed_out")
        ),
        "agent.created"
        | "agent.terminated"
        | "budget.incident_opened"
        | "approval.decided"
        | "commentary.submitted"
        | "org.created" => true,
        _ => false,
    }
}

impl OrgStore {
    /// The last `days` days that had activity, newest first. Days are
    /// counted in the viewer's zone (`utc_offset_minutes`, east positive).
    pub fn timeline(
        &self,
        org_id: &str,
        days: u32,
        utc_offset_minutes: i32,
    ) -> Result<Vec<TimelineDay>> {
        let days = days.clamp(1, 366);
        let offset = chrono::Duration::minutes(utc_offset_minutes as i64);
        let from = self.now() - chrono::Duration::days(days as i64);
        let rows: Vec<LedgerRow> = self.read(|c| {
            let mut stmt = c
                .prepare(
                    "SELECT * FROM ledger WHERE org_id = ?1 AND created_at >= ?2 ORDER BY seq DESC",
                )
                .map_err(sql::err)?;
            let rows = stmt
                .query_map(rusqlite::params![org_id, sql::ts(from)], row_to_ledger)
                .map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })?;
        let mut out: Vec<TimelineDay> = Vec::new();
        for row in rows {
            let date = (row.entry.created_at + offset)
                .format("%Y-%m-%d")
                .to_string();
            if out.last().map(|d| d.date != date).unwrap_or(true) {
                out.push(TimelineDay {
                    date,
                    tasks_created: 0,
                    tasks_done: 0,
                    runs: 0,
                    failed_runs: 0,
                    decisions: 0,
                    spend: org_core::Money::ZERO,
                    highlights: Vec::new(),
                });
            }
            let day = out.last_mut().expect("pushed above");
            let e = &row.entry;
            match e.action.as_str() {
                "task.created" => day.tasks_created += 1,
                "task.status_changed"
                    if e.details.get("to").and_then(|v| v.as_str()) == Some("done") =>
                {
                    day.tasks_done += 1
                }
                "run.finished" => {
                    day.runs += 1;
                    if matches!(
                        e.details.get("status").and_then(|v| v.as_str()),
                        Some("failed") | Some("timed_out")
                    ) {
                        day.failed_runs += 1;
                    }
                }
                "approval.decided" => day.decisions += 1,
                "cost.recorded" => {
                    if let Some(m) = e.details.get("cost").and_then(|v| v.as_i64()) {
                        day.spend = day.spend.saturating_add(org_core::Money(m));
                    }
                }
                _ => {}
            }
            if is_highlight(e) && day.highlights.len() < HIGHLIGHT_LIMIT {
                day.highlights.push(row.clone());
            }
        }
        Ok(out)
    }
}
