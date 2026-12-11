//! The engine's health report (`instance-operations/diagnostics` and
//! `server-service`: `doctor`, `/api/health`). Each background
//! loop records a heartbeat after every pass ([`Engine::beat`]); [`Engine::doctor`]
//! reads those, the database's health, and whether the tools socket, vault,
//! assets and skills folders are in place, and words each with
//! `org_core::doctor`. It reads only, so it's safe to run any time.

use std::path::Path;

use org_core::doctor::{loop_check, overall, Check, CheckStatus};
use org_core::{AgentStatus, Result, Timestamp};
use serde::Serialize;

use crate::Engine;

/// The orchestrator (starts work, fires routines, briefs and daily cards).
pub const LOOP_ORCHESTRATOR: &str = "orchestrator";
/// Scheduled flows.
pub const LOOP_FLOWS: &str = "flows";
/// Chat channel polling.
pub const LOOP_CHANNELS: &str = "channels";
/// New-commit checks for the Map.
pub const LOOP_DRIFT: &str = "drift";

const LOOPS: [(&str, &str); 4] = [
    (LOOP_ORCHESTRATOR, "Orchestrator"),
    (LOOP_FLOWS, "Scheduled flows"),
    (LOOP_CHANNELS, "Chat channels"),
    (LOOP_DRIFT, "Map commit checks"),
];

/// The whole report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    /// The worst check.
    pub status: CheckStatus,
    pub checks: Vec<Check>,
    pub checked_at: Timestamp,
}

fn writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".kite-doctor-probe");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

impl Engine {
    /// Record a loop's pass (ok or failed) for the doctor.
    pub fn beat<T>(&self, loop_id: &'static str, result: &Result<T>) {
        let mut beats = self.heartbeats.lock().unwrap_or_else(|p| p.into_inner());
        let b = beats.entry(loop_id).or_default();
        b.last_pass_at = Some(chrono::Utc::now());
        match result {
            Ok(_) => {
                b.last_error = None;
                b.failures_in_a_row = 0;
            }
            Err(e) => {
                b.last_error = Some(e.to_string());
                b.failures_in_a_row += 1;
            }
        }
    }

    /// Check the engine now: database, background loops, tools, secrets and folders.
    pub fn doctor(&self) -> Result<DoctorReport> {
        let now = chrono::Utc::now();
        let mut checks = Vec::new();

        match self.store.db_health(now) {
            Ok(h) if h.integrity != "ok" => checks.push(Check::bad(
                "database",
                "Company database",
                CheckStatus::Fail,
                format!("Integrity check: {}", h.integrity),
                "Back up now, then restore a checked backup into a new data folder",
            )),
            Ok(h) if h.schema_version != h.latest_version => checks.push(Check::bad(
                "database",
                "Company database",
                CheckStatus::Fail,
                format!(
                    "Schema v{} but this build expects v{}",
                    h.schema_version, h.latest_version
                ),
                "Quit and reopen Kite so it can finish updating",
            )),
            Ok(h) => checks.push(Check::ok(
                "database",
                "Company database",
                format!(
                    "OK · schema v{} · {} · {} compan{}",
                    h.schema_version,
                    org_core::doctor::human_bytes(h.bytes),
                    h.orgs,
                    if h.orgs == 1 { "y" } else { "ies" }
                ),
            )),
            Err(e) => checks.push(Check::bad(
                "database",
                "Company database",
                CheckStatus::Fail,
                e.to_string(),
                "Quit and reopen Kite; if it stays, create a log bundle",
            )),
        }
        match (&self.config.codegraph_db, &self.codegraph) {
            (None, _) => checks.push(Check::bad(
                "codegraph",
                "Code intelligence",
                CheckStatus::Warn,
                "Off · the Map uses the old scanner",
                "Set a code-graph database to index projects and give agents codegraph_* tools",
            )),
            (Some(path), Some(intel)) => {
                let (repos, nodes, edges) = self
                    .store
                    .orgs()
                    .ok()
                    .and_then(|orgs| orgs.first().map(|org| intel.summary(&org.id)))
                    .unwrap_or_default();
                if path.exists() {
                    checks.push(Check::ok(
                        "codegraph",
                        "Code intelligence",
                        format!("{repos} repos · {nodes} symbols · {edges} edges"),
                    ));
                } else {
                    checks.push(Check::bad(
                        "codegraph",
                        "Code intelligence",
                        CheckStatus::Warn,
                        "No graph yet",
                        "Open a project with a repository and press Scan",
                    ));
                }
            }
            (Some(path), None) => checks.push(Check::bad(
                "codegraph",
                "Code intelligence",
                CheckStatus::Fail,
                format!("{} couldn't be opened", path.display()),
                "Check the data folder permissions, then restart Kite",
            )),
        }
        if let Ok(h) = self.store.db_health(now) {
            checks.push(if h.stuck_runs > 0 {
                Check::bad(
                    "runs",
                    "Runs",
                    CheckStatus::Warn,
                    format!(
                        "{} live, {} running for over 6 hours",
                        h.live_runs, h.stuck_runs
                    ),
                    "Open the agent and Stop the run, or Pause the agent",
                )
            } else {
                Check::ok("runs", "Runs", format!("{} live", h.live_runs))
            });
        }

        let spawned = self.spawned.load(std::sync::atomic::Ordering::Relaxed);
        let beats = self
            .heartbeats
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let every = self.config.tick_every.as_secs().max(1) as i64;
        for (id, label) in LOOPS {
            let check_id = format!("loop.{id}");
            checks.push(if spawned {
                loop_check(
                    &check_id,
                    label,
                    &beats.get(id).cloned().unwrap_or_default(),
                    every,
                    self.started_at,
                    now,
                )
            } else {
                Check::bad(
                    &check_id,
                    label,
                    CheckStatus::Warn,
                    "Not started in this process",
                    "Only the app starts background work",
                )
            });
        }

        match &self.config.tools {
            Some(t) if !t.socket_path.exists() => checks.push(Check::bad(
                "tools",
                "Agent tools",
                CheckStatus::Fail,
                "The tools socket is missing, so agents can't reach Kite",
                "Quit and reopen Kite",
            )),
            Some(t) if !t.mcp_command.exists() => checks.push(Check::bad(
                "tools",
                "Agent tools",
                CheckStatus::Fail,
                format!("{} is missing", t.mcp_command.display()),
                "Reinstall Kite",
            )),
            Some(_) => checks.push(Check::ok(
                "tools",
                "Agent tools",
                "Socket and kite-mcp in place",
            )),
            None => checks.push(Check::bad(
                "tools",
                "Agent tools",
                CheckStatus::Warn,
                "Off: runs use the CLI's own permission mode",
                "Only the app turns tools on",
            )),
        }
        checks.push(match &self.config.vault {
            Some(_) => Check::ok("secrets", "Secrets", "Keychain connected"),
            None => Check::bad(
                "secrets",
                "Secrets",
                CheckStatus::Warn,
                "Off: runs that need a secret wait for you",
                "Only the app connects the Keychain",
            ),
        });
        for (id, label, dir) in [
            ("assets", "Attachments folder", &self.config.assets_dir),
            ("skills", "Skills folder", &self.config.skills_dir),
        ] {
            checks.push(match dir {
                Some(d) if writable(d) => Check::ok(id, label, d.display().to_string()),
                Some(d) => Check::bad(
                    id,
                    label,
                    CheckStatus::Fail,
                    format!("Can't write to {}", d.display()),
                    "Check the folder's permissions and free space",
                ),
                None => Check::bad(
                    id,
                    label,
                    CheckStatus::Warn,
                    "Off",
                    "Only the app sets this folder",
                ),
            });
        }

        let mut errored = Vec::new();
        for org in self
            .store
            .orgs()?
            .into_iter()
            .filter(|o| o.archived_at.is_none())
        {
            errored.extend(
                self.store
                    .agents(&org.id)?
                    .into_iter()
                    .filter(|a| a.status == AgentStatus::Error)
                    .map(|a| a.name),
            );
        }
        checks.push(if errored.is_empty() {
            Check::ok("agents", "Agents", "None in error")
        } else {
            Check::bad(
                "agents",
                "Agents",
                CheckStatus::Warn,
                format!("In error: {}", errored.join(", ")),
                "Open each agent, read why, and Resume",
            )
        });

        checks.push(self.ledger_check());

        Ok(DoctorReport {
            status: overall(&checks),
            checks,
            checked_at: now,
        })
    }
}

impl Engine {
    /// The Ledger's hash chain, and the head last anchored in the Keychain.
    fn ledger_check(&self) -> Check {
        let anchor = self.ledger_anchor();
        match self.store.verify_ledger(anchor.as_ref()) {
            Ok(c) if c.ok() => Check::ok(
                "ledger",
                "Ledger",
                format!(
                    "{} entries chained{}{}",
                    c.checked,
                    if c.unchained > 0 { format!(", {} from before the chain", c.unchained) } else { String::new() },
                    if c.anchor_ok == Some(true) { ", anchor matches" } else { "" }
                ),
            ),
            Ok(c) => Check::bad(
                "ledger",
                "Ledger",
                CheckStatus::Fail,
                match c.broken_at {
                    Some(seq) => format!("The history was changed outside Kite at entry {seq}"),
                    None => "The anchored entry is missing or changed".into(),
                },
                "Compare with a backup (Back up now keeps copies) and find out what changed the database",
            ),
            Err(e) => Check::bad("ledger", "Ledger", CheckStatus::Fail, e.to_string(), "Check the database"),
        }
    }
}
