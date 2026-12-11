//! Agent-built maps: the Board picks a company agent to read a repository and
//! draw its system design, or one service's data flow, beside the automatic
//! Map scan. Kite-native (no V1 org equivalent); the run is a hidden task like a
//! status-card refresh (`crate::cases`).
//!
//! [`Engine::build_map`] starts it (the repo's project gives the worktree, the
//! scan is handed over as a head start, the commit is recorded), the agent saves
//! the drawing with `diagram_put` under the build's key (`tools.rs` refuses any
//! other key and anything that changes work), and `Engine::finish_map_build_run`
//! records the result when the turn ends. [`Engine::map_builds_view`] is what the
//! Map's System design and Data flow tabs draw.

use std::collections::BTreeSet;
use std::path::Path;

use org_core::documents::DocFormat;
use org_core::map_build::{self, MapBuildKind, MapBuildState};
use org_core::{Actor, AgentStatus, Id, OrgError, Result, Task, Timestamp};
use org_store::map_builds::{MapBuild, NewMapBuild};
use serde::Serialize;

use crate::{Engine, OrgEvent, TurnEnd, TurnOutcome};

/// Most lines of the automatic scan handed to the agent.
const MAX_SCAN_LINES: usize = 40;

/// An agent the Board can pick for a build, worded for the picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildAgent {
    pub id: Id,
    pub name: String,
    /// "Claude Code", "Codex", "OpenCode" or the provider as stored.
    pub harness: String,
    pub model: Option<String>,
    /// Idle or running, so a build would start; otherwise `why_not` says why.
    pub available: bool,
    pub why_not: Option<String>,
}

/// One map (a repo's system design, or one service's data flow) as the tab draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapCard {
    /// The newest build of this map, whatever its state.
    pub latest: MapBuild,
    pub latest_agent: String,
    /// The newest build that drew something: what the tab shows, even while a
    /// rebuild runs or after one failed.
    pub shown: Option<MapBuild>,
    pub shown_agent: Option<String>,
    /// The shown map's commit, short.
    pub shown_commit: Option<String>,
    /// The code moved on since the shown map was built.
    pub stale: bool,
}

/// A service on the Data flow tab, with its map if one was built.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceFlow {
    pub service_id: String,
    pub label: String,
    pub card: Option<MapCard>,
}

/// Everything the System design and Data flow tabs need for one repo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapBuildsView {
    pub repo_path: String,
    pub repo_name: String,
    pub system: Option<MapCard>,
    /// From the system design when there is one, else the automatic scan; plus
    /// any service that has a build.
    pub services: Vec<ServiceFlow>,
    pub agents: Vec<BuildAgent>,
    pub as_of: Timestamp,
}

/// The harness name the Board knows an agent's provider by.
fn harness_label(provider: &str) -> String {
    match provider {
        "claude" | "claude_code" | "claude-code" => "Claude Code".into(),
        "codex" | "openai" => "Codex".into(),
        "opencode" => "OpenCode".into(),
        other => other.to_string(),
    }
}

fn short(commit: &Option<String>) -> Option<String> {
    commit.as_ref().map(|c| c.chars().take(7).collect())
}

pub(crate) fn repo_name(repo: &str) -> String {
    repo.trim_end_matches('/').rsplit('/').next().unwrap_or(repo).to_string()
}

impl Engine {
    /// Start an agent build of a repo's system design (`service_id` None) or of
    /// one service's data flow. Board only; the repo must be one of the
    /// company's. The hidden task runs in the repo's project (so it gets a
    /// worktree), carries the automatic scan as a head start and says where the
    /// repo sits in the folder; the build records the commit it started from.
    #[allow(clippy::too_many_arguments)]
    pub fn build_map(
        &self,
        actor: &Actor,
        org_id: &Id,
        repo: &str,
        agent_id: &Id,
        kind: MapBuildKind,
        service_id: Option<&str>,
        service_label: Option<&str>,
    ) -> Result<MapBuild> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board builds maps"));
        }
        if !self.org_repos(org_id)?.iter().any(|r| r == repo) {
            return Err(OrgError::not_found("Repository"));
        }
        let service_id = match kind {
            MapBuildKind::System => None,
            MapBuildKind::Service => Some(service_id.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| OrgError::invalid("Pick the service to map"))?),
        };
        let label = service_label.map(str::trim).filter(|s| !s.is_empty()).or(service_id).map(str::to_string);
        let key = map_build::document_key(kind, service_id)?;
        let name = repo_name(repo);
        let scan = self.scan_lines(org_id, repo);
        let mut request = map_build::request(kind, &name, &key, &scan, label.as_deref());
        let project_id = self.project_for_repo(org_id, repo)?;
        if let Some(root) = project_id.as_ref().and_then(|p| self.store.project(p).ok()).and_then(|p| p.repo_path) {
            if let Some(rel) = repo.strip_prefix(root.trim_end_matches('/')).map(|r| r.trim_start_matches('/')).filter(|r| !r.is_empty()) {
                request.push_str(&format!("\n\nThe repository is the `{rel}` folder of your workspace."));
            }
        }
        let title = match kind {
            MapBuildKind::System => format!("Map: system design of {name}"),
            MapBuildKind::Service => format!("Map: data flow of {}", label.as_deref().unwrap_or("a service")),
        };
        let (build, task) = self.store.start_map_build(
            actor,
            NewMapBuild {
                org_id: org_id.clone(),
                repo_path: repo.to_string(),
                project_id,
                kind,
                service_id: service_id.map(str::to_string),
                service_label: label,
                agent_id: agent_id.clone(),
                document_key: key,
                commit: agent_map::head_commit(Path::new(repo)),
                request,
                title,
            },
        )?;
        self.emit(OrgEvent::Task(task.id));
        self.emit(OrgEvent::Org(org_id.clone()));
        self.poke();
        Ok(build)
    }

    /// The automatic scan of a repo as short lines for the agent; none when it
    /// hasn't been scanned. Each part carries its Map id in brackets for `ref`.
    pub(crate) fn scan_lines(&self, org_id: &str, repo: &str) -> Vec<String> {
        let Ok(map) = self.map_of(org_id, repo) else {
            return Vec::new();
        };
        let label = |id: &str| map.nodes.iter().find(|n| n.id == id).map(|n| n.label.clone()).unwrap_or_else(|| id.to_string());
        let mut out: Vec<String> = map
            .nodes
            .iter()
            .map(|n| {
                let kind = format!("{:?}", n.kind).to_lowercase();
                let routes = if n.routes.is_empty() { String::new() } else { format!(", {} routes", n.routes.len()) };
                format!("- {} ({kind}, {}{routes}) [{repo}#{}]", n.label, n.tech, n.id)
            })
            .collect();
        out.extend(map.edges.iter().map(|e| format!("- {} → {}", label(&e.from), label(&e.to))));
        out.truncate(MAX_SCAN_LINES);
        out
    }

    /// Stop a build: a run in flight is interrupted (the turn's end records
    /// "stopped"); one not started yet is closed at once. Board only.
    pub async fn stop_map_build(&self, actor: &Actor, build_id: &Id) -> Result<()> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board stops a map build"));
        }
        let build = self.store.map_build(build_id)?;
        if build.state != MapBuildState::Building {
            return Ok(());
        }
        if self.store.task_queue(&build.task_id)?.live_run_id.is_some() {
            return self.interrupt_task(actor, &build.task_id).await;
        }
        self.store.finish_map_build(build_id, Err("You stopped it before it started"))?;
        self.emit(OrgEvent::Org(build.org_id));
        Ok(())
    }

    /// Redraw a drawn map from the agent's saved spec with Kite's current
    /// layout, as a new revision of the same document: free (no agent run),
    /// for when the drawing rules improved. Refused when the Board edited the
    /// map in the Canvas, since that would replace their edits. Board only.
    pub fn redraw_map_build(&self, actor: &Actor, build_id: &Id) -> Result<MapBuild> {
        if !actor.is_human() {
            return Err(OrgError::forbidden("Only the Board redraws a map"));
        }
        let build = self.store.map_build(build_id)?;
        let doc_id = build.document_id.clone().ok_or_else(|| OrgError::invalid("This map hasn't been drawn yet"))?;
        let doc = self.store.document(&doc_id)?;
        let body = org_core::diagram::read_body(&doc.body)?;
        if !body.origin.spec_current {
            return Err(OrgError::conflict("You edited this map in the Canvas; rebuild it instead, so your edits aren't replaced", None));
        }
        let saved = self.store.put_document(
            actor,
            &doc.task_id,
            org_store::documents::DocumentInput {
                key: doc.key.clone(),
                title: doc.title.clone(),
                format: Some(DocFormat::Excalidraw),
                body: org_core::diagram::body(&body.spec),
                base_revision: Some(doc.revision),
                summary: Some("Redrawn with Kite's current layout".into()),
            },
            None,
        )?;
        let build = self.store.set_map_build_revision(actor, build_id, saved.revision)?;
        self.emit(OrgEvent::Org(build.org_id.clone()));
        Ok(build)
    }

    /// A map build's turn ended (from `apply_result`): done with a drawing under
    /// the build's key is ready, anything else failed with the reason. Its
    /// worktree is discarded either way; it never retries by itself.
    pub(crate) fn finish_map_build_run(&self, task: &Task, outcome: &TurnOutcome) -> Result<()> {
        let Some(build) = self.store.map_build_for_task(&task.id)? else {
            return Ok(());
        };
        let drawn = || match self.store.document_by_key(&task.id, &build.document_key) {
            Ok(doc) if doc.format == DocFormat::Excalidraw => Ok((doc.id, doc.revision)),
            _ => Err("The agent finished without drawing the map".to_string()),
        };
        let result: std::result::Result<(Id, i64), String> = match outcome.end {
            TurnEnd::Done => drawn(),
            TurnEnd::Interrupted => Err("The build was stopped".into()),
            TurnEnd::Error => Err(outcome.error.clone().unwrap_or_else(|| "The agent's run failed".into())),
        };
        self.store.finish_map_build(&build.id, result.as_ref().map(|(doc, rev)| (doc.clone(), *rev)).map_err(String::as_str))?;
        self.emit(OrgEvent::Org(build.org_id.clone()));
        if let Some(dir) = self.store.task(&task.id)?.worktree_path.as_deref() {
            let _ = self.workspaces.discard(self.repo_for(task)?.as_deref(), Path::new(dir));
        }
        Ok(())
    }

    /// The System design and Data flow tabs for one repo: the newest build and
    /// the newest drawn map per target, whether the code moved on since, the
    /// services to map, and the agents that could build.
    pub fn map_builds_view(&self, org_id: &Id, repo: &str) -> Result<MapBuildsView> {
        if !self.org_repos(org_id)?.iter().any(|r| r == repo) {
            return Err(OrgError::not_found("Repository"));
        }
        let builds = self.store.map_builds(org_id, Some(repo))?;
        let agents = self.store.agents(org_id)?;
        let agent_name = |id: &str| agents.iter().find(|a| a.id == id).map(|a| a.name.clone()).unwrap_or_else(|| "An agent".into());
        let head = agent_map::head_commit(Path::new(repo));
        let card = |kind: MapBuildKind, service: Option<&str>| -> Option<MapCard> {
            let mine: Vec<&MapBuild> = builds.iter().filter(|b| b.kind == kind && b.service_id.as_deref() == service).collect();
            let latest = (*mine.first()?).clone();
            let shown = mine.iter().find(|b| b.state == MapBuildState::Ready).map(|b| (*b).clone());
            Some(MapCard {
                latest_agent: agent_name(&latest.agent_id),
                shown_agent: shown.as_ref().map(|b| agent_name(&b.agent_id)),
                shown_commit: shown.as_ref().and_then(|b| short(&b.commit)),
                stale: shown.as_ref().is_some_and(|b| b.commit.is_some() && head.is_some() && b.commit != head),
                latest,
                shown,
            })
        };
        let system = card(MapBuildKind::System, None);

        // Services: the system design's service boxes when it's drawn, else the scan's.
        let mut services: Vec<(String, String)> = Vec::new();
        if let Some(doc) = system.as_ref().and_then(|c| c.shown.as_ref()).and_then(|b| b.document_id.as_ref()).and_then(|d| self.store.document(d).ok()) {
            if let Ok(body) = org_core::diagram::read_body(&doc.body) {
                for n in &body.spec.nodes {
                    if matches!(n.kind, org_core::diagram::NodeKind::Service | org_core::diagram::NodeKind::Component) {
                        services.push((n.id.clone(), n.label.clone()));
                    }
                }
            }
        }
        if services.is_empty() {
            if let Ok(map) = self.map_of(org_id, repo) {
                services = map.nodes.iter().filter(|n| n.kind == agent_map::NodeKind::Service).map(|n| (n.id.clone(), n.label.clone())).collect();
            }
        }
        let mut seen: BTreeSet<String> = services.iter().map(|(id, _)| id.clone()).collect();
        for b in builds.iter().filter(|b| b.kind == MapBuildKind::Service) {
            if let Some(id) = &b.service_id {
                if seen.insert(id.clone()) {
                    services.push((id.clone(), b.service_label.clone().unwrap_or_else(|| id.clone())));
                }
            }
        }
        let services = services
            .into_iter()
            .map(|(id, label)| ServiceFlow { card: card(MapBuildKind::Service, Some(&id)), service_id: id, label })
            .collect();

        let agents = agents
            .iter()
            .filter(|a| a.status != AgentStatus::Terminated)
            .map(|a| {
                let available = matches!(a.status, AgentStatus::Idle | AgentStatus::Running);
                BuildAgent {
                    id: a.id.clone(),
                    name: a.name.clone(),
                    harness: harness_label(&a.provider),
                    model: a.model.clone(),
                    available,
                    why_not: (!available).then(|| format!("{} is {}", a.name, a.status)),
                }
            })
            .collect();
        Ok(MapBuildsView {
            repo_name: repo_name(repo),
            repo_path: repo.to_string(),
            system,
            services,
            agents,
            as_of: chrono::Utc::now(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_names_are_the_ones_the_board_knows() {
        assert_eq!(harness_label("claude"), "Claude Code");
        assert_eq!(harness_label("codex"), "Codex");
        assert_eq!(harness_label("opencode"), "OpenCode");
        assert_eq!(harness_label("other"), "other");
        assert_eq!(short(&Some("abcdef123456".into())).as_deref(), Some("abcdef1"));
        assert_eq!(repo_name("/code/apps/web/"), "web");
    }
}
