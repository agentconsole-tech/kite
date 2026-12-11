//! Skill Studio records, store v32 (`skills/versions`, `skills/testing`).
//!
//! - **Versions**: every save of a library skill is a numbered row holding its
//!   text files (`skill_versions.files`, JSON). Saving names the version it
//!   started from; a save from an older one is a conflict, so two editors
//!   can't silently overwrite each other (the draft stays with the caller).
//! - **Test runs**: a bounded test is a hidden task (origin `skill_test`)
//!   for one agent, recorded with the version it tested; it finishes once,
//!   with the agent's final message or why it failed.
//!
//! Files on disk are `org-engine::skill_studio`'s job; this keeps the rows.

use org_core::skill_studio::SkillFile;
use org_core::skills::Inspection;
use org_core::{Actor, AgentStatus, Id, OrgError, Result, TaskOrigin, TaskStatus, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::load_agent;
use crate::ledger::{self, Entry};
use crate::skills::{row_to_skill, LibrarySkill};
use crate::sql;
use crate::tasks::{create_task_in_tx, transition_in_tx, NewTask};
use crate::OrgStore;

/// One saved version, without its files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillVersionMeta {
    pub skill_id: Id,
    pub version: i64,
    pub description: Option<String>,
    /// What changed, in the saver's words (or "Imported", "Restored v2", …).
    pub note: Option<String>,
    /// Set when this version came from the skill's source folder.
    pub source_hash: Option<String>,
    pub file_count: usize,
    pub created_by: Actor,
    pub created_at: Timestamp,
}

/// One saved version with its text files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillVersion {
    #[serde(flatten)]
    pub meta: SkillVersionMeta,
    pub files: Vec<SkillFile>,
}

/// What saving a version takes.
pub struct NewSkillVersion<'a> {
    pub skill_id: &'a str,
    /// The version the edit started from; `None` = the first version.
    pub base_version: Option<i64>,
    pub files: &'a [SkillFile],
    pub description: Option<&'a str>,
    /// `SKILL.md` without frontmatter, kept on the skill row for reading.
    pub body: &'a str,
    pub note: Option<&'a str>,
    pub source_hash: Option<&'a str>,
    /// Of the whole folder after the save (text and non-text files).
    pub inspection: &'a Inspection,
}

/// A Studio test's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TestStatus {
    Running,
    Passed,
    Failed,
}

/// One bounded test run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillTestRun {
    pub id: Id,
    pub org_id: Id,
    pub skill_id: Id,
    /// The saved version it tested.
    pub version: i64,
    pub agent_id: Id,
    pub input: String,
    pub task_id: Id,
    pub status: TestStatus,
    /// The agent's final message.
    pub output: Option<String>,
    pub error: Option<String>,
    pub created_at: Timestamp,
    pub finished_at: Option<Timestamp>,
}

fn row_to_meta(r: &Row<'_>) -> rusqlite::Result<SkillVersionMeta> {
    let files: String = r.get("files")?;
    Ok(SkillVersionMeta {
        skill_id: r.get("skill_id")?,
        version: r.get("version")?,
        description: r.get("description")?,
        note: r.get("note")?,
        source_hash: r.get("source_hash")?,
        file_count: serde_json::from_str::<Vec<SkillFile>>(&files)
            .map(|f| f.len())
            .unwrap_or(0),
        created_by: sql::get_actor(r, "created_by_type", "created_by_id")?,
        created_at: sql::get_ts(r, "created_at")?,
    })
}

fn row_to_test(r: &Row<'_>) -> rusqlite::Result<SkillTestRun> {
    let status: String = r.get("status")?;
    Ok(SkillTestRun {
        id: r.get("id")?,
        org_id: r.get("org_id")?,
        skill_id: r.get("skill_id")?,
        version: r.get("version")?,
        agent_id: r.get("agent_id")?,
        input: r.get("input")?,
        task_id: r.get("task_id")?,
        status: match status.as_str() {
            "passed" => TestStatus::Passed,
            "failed" => TestStatus::Failed,
            _ => TestStatus::Running,
        },
        output: r.get("output")?,
        error: r.get("error")?,
        created_at: sql::get_ts(r, "created_at")?,
        finished_at: sql::get_ts_opt(r, "finished_at")?,
    })
}

fn load_skill(c: &Connection, id: &str) -> Result<LibrarySkill> {
    c.query_row("SELECT * FROM org_skills WHERE id = ?1", [id], row_to_skill)
        .optional()
        .map_err(sql::err)?
        .ok_or_else(|| OrgError::not_found("Skill"))
}

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden(
            "Only the Board edits and tests library skills",
        ))
    }
}

impl OrgStore {
    /// One library skill.
    pub fn library_skill(&self, id: &str) -> Result<LibrarySkill> {
        self.read(|c| load_skill(c, id))
    }

    /// Save a new version (Board only). Refused as a conflict when the skill
    /// has moved past `base_version`, so a stale editor keeps their draft
    /// instead of overwriting someone else's save. Updates the skill row
    /// (description, body, sizes) in the same transaction.
    pub fn record_skill_version(
        &self,
        actor: &Actor,
        new: NewSkillVersion<'_>,
    ) -> Result<SkillVersionMeta> {
        board_only(actor)?;
        self.write(|tx, now| {
            let skill = load_skill(tx, new.skill_id)?;
            let base = new.base_version.unwrap_or(skill.current_version);
            let next = base + 1;
            let moved = tx
                .execute(
                    "UPDATE org_skills SET current_version = ?2, description = ?3, body = ?4, file_count = ?5, byte_size = ?6, has_scripts = ?7, updated_at = ?8
                     WHERE id = ?1 AND current_version = ?9",
                    params![skill.id, next, new.description, new.body, new.inspection.file_count as i64, new.inspection.byte_size as i64, new.inspection.has_scripts, sql::ts(now), base],
                )
                .map_err(sql::err)?;
            if moved == 0 {
                return Err(OrgError::conflict(format!("{} was saved as version {} since you opened it. Your draft is kept: reload to see theirs, then save again.", skill.name, skill.current_version), None));
            }
            let (kind, id) = (actor.type_str(), actor.id_str());
            tx.execute(
                "INSERT INTO skill_versions (id, org_id, skill_id, version, files, description, source_hash, note, created_by_type, created_by_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![sql::new_id(), skill.org_id, skill.id, next, json!(new.files).to_string(), new.description, new.source_hash, new.note, kind, id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&skill.org_id, actor, "skill.saved", "skill", &skill.id).details(json!({ "name": skill.name, "version": next, "note": new.note })))?;
            tx.query_row("SELECT * FROM skill_versions WHERE skill_id = ?1 AND version = ?2", params![skill.id, next], row_to_meta).map_err(sql::err)
        })
    }

    /// A skill's versions, newest first.
    pub fn skill_versions(&self, skill_id: &str) -> Result<Vec<SkillVersionMeta>> {
        self.read(|c| {
            load_skill(c, skill_id)?;
            let mut stmt = c
                .prepare("SELECT * FROM skill_versions WHERE skill_id = ?1 ORDER BY version DESC")
                .map_err(sql::err)?;
            let rows = stmt.query_map([skill_id], row_to_meta).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// One version with its files.
    pub fn skill_version(&self, skill_id: &str, version: i64) -> Result<SkillVersion> {
        self.read(|c| {
            let row: Option<(SkillVersionMeta, String)> = c
                .query_row(
                    "SELECT * FROM skill_versions WHERE skill_id = ?1 AND version = ?2",
                    params![skill_id, version],
                    |r| Ok((row_to_meta(r)?, r.get("files")?)),
                )
                .optional()
                .map_err(sql::err)?;
            let (meta, files) = row.ok_or_else(|| OrgError::not_found("Skill version"))?;
            Ok(SkillVersion {
                meta,
                files: serde_json::from_str(&files)
                    .map_err(|e| OrgError::storage(e.to_string()))?,
            })
        })
    }

    /// The hash of the newest version taken from the skill's source folder.
    pub fn skill_source_hash(&self, skill_id: &str) -> Result<Option<String>> {
        self.read(|c| c.query_row("SELECT source_hash FROM skill_versions WHERE skill_id = ?1 AND source_hash IS NOT NULL ORDER BY version DESC LIMIT 1", [skill_id], |r| r.get(0)).optional().map_err(sql::err).map(Option::flatten))
    }

    /// Start a bounded test of the skill's current version (Board only): a
    /// hidden task for `agent_id`, who must be idle or running in the same org.
    pub fn start_skill_test(
        &self,
        actor: &Actor,
        skill_id: &str,
        agent_id: &str,
        input: &str,
        request: String,
    ) -> Result<SkillTestRun> {
        board_only(actor)?;
        self.write(|tx, now| {
            let skill = load_skill(tx, skill_id)?;
            let agent = load_agent(tx, agent_id)?;
            if agent.org_id != skill.org_id {
                return Err(OrgError::not_found("Agent"));
            }
            if !matches!(agent.status, AgentStatus::Idle | AgentStatus::Running) {
                return Err(OrgError::conflict(format!("{} is {}, so the test wouldn't run. Resume them or pick someone else.", agent.name, agent.status), None));
            }
            if skill.current_version == 0 {
                return Err(OrgError::conflict("Open the skill in Studio first so it has a saved version to test", None));
            }
            let task = create_task_in_tx(
                tx,
                now,
                actor,
                NewTask { org_id: skill.org_id.clone(), title: format!("Skill test: {}", skill.name), description: Some(request), assignee_agent_id: Some(agent.id.clone()), origin: Some(TaskOrigin::SkillTest), ..Default::default() },
            )?
            .task;
            let id = sql::new_id();
            tx.execute(
                "INSERT INTO skill_test_runs (id, org_id, skill_id, version, agent_id, input, task_id, status, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', ?8)",
                params![id, skill.org_id, skill.id, skill.current_version, agent.id, input.trim(), task.id, sql::ts(now)],
            )
            .map_err(sql::err)?;
            ledger::record(tx, now, Entry::new(&skill.org_id, actor, "skill.test_started", "skill", &skill.id).agent(&agent.id).details(json!({ "name": skill.name, "version": skill.current_version })))?;
            tx.query_row("SELECT * FROM skill_test_runs WHERE id = ?1", [&id], row_to_test).map_err(sql::err)
        })
    }

    /// The test a hidden task belongs to, if any.
    pub fn skill_test_for_task(&self, task_id: &str) -> Result<Option<SkillTestRun>> {
        self.read(|c| {
            c.query_row(
                "SELECT * FROM skill_test_runs WHERE task_id = ?1",
                [task_id],
                row_to_test,
            )
            .optional()
            .map_err(sql::err)
        })
    }

    /// A skill's newest 20 tests.
    pub fn skill_tests(&self, skill_id: &str) -> Result<Vec<SkillTestRun>> {
        self.read(|c| {
            let mut stmt = c.prepare("SELECT * FROM skill_test_runs WHERE skill_id = ?1 ORDER BY created_at DESC LIMIT 20").map_err(sql::err)?;
            let rows = stmt.query_map([skill_id], row_to_test).map_err(sql::err)?;
            rows.collect::<rusqlite::Result<_>>().map_err(sql::err)
        })
    }

    /// Finish a test once: the output on success, the reason on failure. Its
    /// hidden task closes, and an agent the failure put in error is freed
    /// (a test going wrong shouldn't stop its real work). A second call is a no-op.
    pub fn finish_skill_test(
        &self,
        test_id: &str,
        result: std::result::Result<&str, &str>,
    ) -> Result<()> {
        self.write(|tx, now| {
            let test = tx.query_row("SELECT * FROM skill_test_runs WHERE id = ?1", [test_id], row_to_test).optional().map_err(sql::err)?.ok_or_else(|| OrgError::not_found("Skill test"))?;
            let (ok, text) = match result {
                Ok(t) if !t.trim().is_empty() => (true, t.trim()),
                Ok(_) => (false, "The agent finished without a result"),
                Err(why) => (false, why),
            };
            let at = sql::ts(now);
            let done = if ok {
                tx.execute("UPDATE skill_test_runs SET status = 'passed', output = ?2, finished_at = ?3 WHERE id = ?1 AND status = 'running'", params![test_id, text, at])
            } else {
                tx.execute("UPDATE skill_test_runs SET status = 'failed', error = ?2, finished_at = ?3 WHERE id = ?1 AND status = 'running'", params![test_id, text, at])
            }
            .map_err(sql::err)?;
            if done == 0 {
                return Ok(());
            }
            if !ok {
                tx.execute("UPDATE agents SET status = 'idle', error_reason = NULL, updated_at = ?2 WHERE id = ?1 AND status = 'error'", params![test.agent_id, at]).map_err(sql::err)?;
            }
            let status: TaskStatus = tx.query_row("SELECT status FROM tasks WHERE id = ?1", [&test.task_id], |r| sql::get_enum(r, "status", TaskStatus::parse)).map_err(sql::err)?;
            if !status.is_terminal() {
                let to = if ok && status == TaskStatus::InProgress { TaskStatus::Done } else { TaskStatus::Cancelled };
                transition_in_tx(tx, now, &Actor::System, &test.task_id, to, None)?;
            }
            ledger::record(tx, now, Entry::new(&test.org_id, &Actor::System, if ok { "skill.test_passed" } else { "skill.test_failed" }, "skill", &test.skill_id).agent(&test.agent_id).details(json!({ "version": test.version })))
        })
    }
}
