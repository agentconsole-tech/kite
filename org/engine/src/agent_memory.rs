//! Agent memory: what an agent carries between tasks, shown on its Memory tab
//! and kept as Markdown files in the folder Kite assigns it,
//! `<app data>/org/memory/<org id>/<agent id>/` ([`EngineConfig::memory_dir`]).
//! Rules and file names are `org_core::agent_memory`; Kite-native (no V1 org
//! equivalent).
//!
//! - `notes.md`: running notes (`org_store::intake`), every agent.
//! - `repo-knowledge.md`: repo knowledge (`org_store::repo_agents`), repo agents only.
//!
//! The database stays the record. [`Engine::mirror_memory`] rewrites the files
//! after every write (an agent's tool call, the Board's save), and
//! [`Engine::sync_memory`] runs before memory is read (the Memory tab, a new
//! prompt, `note_read`, `repo_knowledge_read`): a file edited outside Kite and
//! newer than the stored copy is taken in as the Board's edit, through the same
//! capped writers. File trouble never fails the work around it; it's logged and
//! shown on the tab.
//!
//! [`EngineConfig::memory_dir`]: crate::EngineConfig::memory_dir

use std::path::{Path, PathBuf};

use org_core::agent_memory::{self as rules, MemoryKind};
use org_core::{Actor, Agent, Id, OrgError, Result, Timestamp};
use serde::Serialize;

use crate::{Engine, OrgEvent};

/// One memory file of an agent, ready to show and edit.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFile {
    pub kind: MemoryKind,
    /// "Running notes" / "Repo knowledge".
    pub label: String,
    /// One line on what it holds and how the agent keeps it.
    pub about: String,
    /// `notes.md` / `repo-knowledge.md`.
    pub file_name: String,
    /// Absolute path of the file on this Mac (`None` when memory files are off).
    pub path: Option<String>,
    /// The memory as stored (Markdown), after any outside edit was taken in.
    pub body: String,
    pub chars: usize,
    /// The cap, in characters (over is refused).
    pub limit: usize,
    pub updated_at: Option<Timestamp>,
    /// "the Board", the agent's name, or "Kite".
    pub updated_by: Option<String>,
    /// The agent tool that rewrites it.
    pub tool: String,
    /// Why the file and the stored memory differ right now (an outside edit
    /// over the cap, a write that failed), worded for the Board.
    pub problem: Option<String>,
}

/// An agent's memory: its folder and each file in it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemory {
    pub agent_id: Id,
    pub agent_name: String,
    /// The agent's memory folder (`<app data>/org/memory/<org>/<agent>`), or
    /// `None` when this engine keeps no memory files.
    pub folder: Option<String>,
    /// Whether this is a repo agent (it has repo knowledge as well as notes).
    pub repo_agent: bool,
    /// Repo knowledge first (repo agents), then running notes.
    pub files: Vec<MemoryFile>,
}

/// One memory as stored, for comparing with its file.
struct Stored {
    body: String,
    at: Option<Timestamp>,
    by: Option<Actor>,
}

fn modified(path: &Path) -> Option<Timestamp> {
    let t = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(Timestamp::from(t))
}

/// Write `text` to `path` through a temporary file and a rename, so a reader
/// never sees half a file. Creates the folder (0700 on Unix).
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

impl Engine {
    /// The agent's memory folder, or `None` when memory files are off (no
    /// `memory_dir`) or its ids can't name a folder.
    pub fn memory_folder(&self, agent: &Agent) -> Option<PathBuf> {
        let root = self.config.memory_dir.as_deref()?;
        rules::agent_folder(root, &agent.org_id, &agent.id).ok()
    }

    /// The memory kinds this agent has: repo knowledge for a repo agent, and
    /// running notes for everyone.
    fn memory_kinds(&self, agent: &Agent) -> Result<Vec<MemoryKind>> {
        let repo = self.store.repo_agent(&agent.id)?.is_some();
        Ok(MemoryKind::ALL
            .into_iter()
            .filter(|k| *k != MemoryKind::RepoKnowledge || repo)
            .collect())
    }

    fn stored(&self, agent: &Agent, kind: MemoryKind) -> Result<Stored> {
        Ok(match kind {
            MemoryKind::Notes => match self.store.agent_note_entry(&agent.org_id, &agent.id)? {
                Some(n) => Stored { body: n.body, at: Some(n.updated_at), by: Some(n.updated_by) },
                None => Stored { body: String::new(), at: None, by: None },
            },
            MemoryKind::RepoKnowledge => {
                let row = self
                    .store
                    .repo_agent(&agent.id)?
                    .ok_or_else(|| OrgError::invalid("This agent isn't a repo agent"))?;
                Stored { body: row.knowledge, at: row.knowledge_updated_at, by: row.knowledge_updated_by }
            }
        })
    }

    /// Store one memory through its capped writer (notes or repo knowledge).
    fn store_memory(&self, actor: &Actor, agent: &Agent, kind: MemoryKind, body: &str) -> Result<()> {
        match kind {
            MemoryKind::Notes => self.store.set_agent_note(actor, &agent.org_id, &agent.id, body),
            MemoryKind::RepoKnowledge => self.save_repo_knowledge(actor, &agent.id, body).map(|_| ()),
        }
    }

    /// Take in outside edits to one memory file, then make the file match
    /// what's stored. Returns the reason they still differ, if they do.
    fn sync_one(&self, agent: &Agent, folder: &Path, kind: MemoryKind) -> Result<Option<String>> {
        let path = folder.join(kind.file_name());
        let stored = self.stored(agent, kind)?;
        if let Ok(disk) = std::fs::read_to_string(&path) {
            if rules::disk_edit_wins(&disk, &stored.body, modified(&path), stored.at) {
                // Only the person at this Mac can write there (agents' runs
                // can't reach the folder), so an outside edit is the Board's.
                return match self.store_memory(&Actor::Board("board".into()), agent, kind, &disk) {
                    Ok(()) => {
                        self.emit(OrgEvent::Agent(agent.id.clone()));
                        self.write_file(&path, &self.stored(agent, kind)?.body)
                    }
                    // Keep what was typed in the file; say why it wasn't taken.
                    Err(e) => Ok(Some(format!(
                        "{} was edited outside Kite but not taken in: {}",
                        kind.file_name(),
                        e
                    ))),
                };
            }
        }
        self.write_file(&path, &stored.body)
    }

    /// Write the file when its text differs from `body`; a failure is
    /// logged and returned as a problem, never as an error.
    fn write_file(&self, path: &Path, body: &str) -> Result<Option<String>> {
        let text = rules::file_text(body);
        if std::fs::read_to_string(path).is_ok_and(|d| d == text) {
            return Ok(None);
        }
        Ok(write_atomic(path, &text).err().map(|e| {
            tracing::warn!(target: "kite::org", "couldn't write agent memory {}: {e}", path.display());
            format!("Couldn't write {}: {e}", path.display())
        }))
    }

    /// Before memory is read: take in outside edits to the agent's memory
    /// files and rewrite any that drifted. Best effort (logged, never fails);
    /// returns each kind's problem.
    pub fn sync_memory(&self, agent: &Agent) -> Vec<(MemoryKind, String)> {
        let Some(folder) = self.memory_folder(agent) else {
            return vec![];
        };
        let kinds = match self.memory_kinds(agent) {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!(target: "kite::org", "couldn't read agent memory: {e}");
                return vec![];
            }
        };
        kinds
            .into_iter()
            .filter_map(|k| match self.sync_one(agent, &folder, k) {
                Ok(p) => p.map(|p| (k, p)),
                Err(e) => Some((k, e.to_string())),
            })
            .collect()
    }

    /// After memory was written: rewrite the agent's memory files from the
    /// database (no outside edit is taken in here). Best effort.
    pub fn mirror_memory(&self, agent_id: &Id) {
        let Ok(agent) = self.store.agent(agent_id) else { return };
        let Some(folder) = self.memory_folder(&agent) else { return };
        for kind in self.memory_kinds(&agent).unwrap_or_default() {
            if let Ok(s) = self.stored(&agent, kind) {
                let _ = self.write_file(&folder.join(kind.file_name()), &s.body);
            }
        }
    }

    /// The agent's memory for its Memory tab: folder, and each file with its
    /// text, size, cap and last writer. Takes in outside edits first.
    pub fn agent_memory(&self, agent_id: &Id) -> Result<AgentMemory> {
        let agent = self.store.agent(agent_id)?;
        let problems = self.sync_memory(&agent);
        let folder = self.memory_folder(&agent);
        let kinds = self.memory_kinds(&agent)?;
        let mut files = Vec::with_capacity(kinds.len());
        for kind in kinds.iter().copied() {
            let s = self.stored(&agent, kind)?;
            files.push(MemoryFile {
                kind,
                label: kind.label().into(),
                about: kind.about().into(),
                file_name: kind.file_name().into(),
                path: folder.as_ref().map(|f| f.join(kind.file_name()).to_string_lossy().to_string()),
                chars: s.body.chars().count(),
                limit: kind.limit(),
                updated_at: s.at,
                updated_by: s.by.map(|a| match a {
                    Actor::Board(_) => "the Board".to_string(),
                    Actor::Agent(_) => agent.name.clone(),
                    Actor::System => "Kite".to_string(),
                }),
                tool: kind.tool().into(),
                problem: problems.iter().find(|(k, _)| *k == kind).map(|(_, p)| p.clone()),
                body: s.body,
            });
        }
        Ok(AgentMemory {
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            folder: folder.map(|f| f.to_string_lossy().to_string()),
            repo_agent: kinds.contains(&MemoryKind::RepoKnowledge),
            files,
        })
    }

    /// Save one memory as the Board (capped, Ledger as usual), write its file
    /// and return the updated view. Repo knowledge only for a repo agent.
    pub fn save_agent_memory(
        &self,
        actor: &Actor,
        agent_id: &Id,
        kind: MemoryKind,
        body: &str,
    ) -> Result<AgentMemory> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Agents change their memory with their tools"));
        }
        let agent = self.store.agent(agent_id)?;
        self.store_memory(actor, &agent, kind, body)?;
        self.mirror_memory(agent_id);
        self.emit(OrgEvent::Agent(agent_id.clone()));
        self.agent_memory(agent_id)
    }
}
