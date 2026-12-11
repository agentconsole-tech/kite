//! Repo agents: a project folder holding several repositories, one agent
//! crafted for one of them. Its task worktree comes from that repository only,
//! its prompt carries the repository and its knowledge, it keeps the knowledge
//! with `repo_knowledge_write`, the prompt says when the code moved on, and an
//! ordinary agent is unchanged. Its memory is also Markdown files in the
//! folder Kite assigns it (`<memory>/<org>/<agent>/`), and edits there are taken in.
//!
//! Run with `cargo test -p org-engine --test repo_agents`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use org_core::{Actor, AgentRole};
use org_engine::git::GitWorkspaces;
use org_engine::ports::{ChatRequest, Executor, TurnEnd, TurnOutcome};
use org_engine::repo_agents::CreateRepoAgent;
use org_engine::{Engine, EngineConfig, NoSink};
use org_store::agents::NewAgent;
use org_store::orgs::NewOrg;
use org_store::tasks::NewTask;
use org_store::work::NewProject;
use org_store::OrgStore;

fn board() -> Actor {
    Actor::Board("user-1".into())
}

#[derive(Default)]
struct FakeExec {
    /// (chat, workdir, prompt) per send.
    sent: Mutex<Vec<(String, PathBuf, String)>>,
    workdirs: Mutex<Vec<(String, PathBuf)>>,
    next: Mutex<u32>,
}

#[async_trait]
impl Executor for FakeExec {
    async fn open_chat(&self, req: &ChatRequest) -> Result<String, String> {
        let mut n = self.next.lock().unwrap();
        *n += 1;
        let chat = format!("chat-{n}");
        self.workdirs.lock().unwrap().push((chat.clone(), req.workdir.clone()));
        Ok(chat)
    }
    async fn send(&self, chat_id: &str, prompt: &str) -> Result<(), String> {
        let dir = self
            .workdirs
            .lock()
            .unwrap()
            .iter()
            .find(|(c, _)| c == chat_id)
            .map(|(_, d)| d.clone())
            .unwrap_or_default();
        self.sent.lock().unwrap().push((chat_id.into(), dir, prompt.into()));
        Ok(())
    }
    async fn stop(&self, _chat_id: &str) {}
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success();
    assert!(ok, "git {args:?}");
}

fn commit(repo: &Path, file: &str, text: &str) {
    std::fs::write(repo.join(file), text).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", file]);
}

struct World {
    engine: Arc<Engine>,
    exec: Arc<FakeExec>,
    store: Arc<OrgStore>,
    org: String,
    project: String,
    umbrella: PathBuf,
    root: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A "Finance" project whose folder holds `ledger-api` and `payments-svc`.
fn world(name: &str) -> World {
    let root = std::env::temp_dir().join(format!("org-repo-agents-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let umbrella = root.join("finance");
    for repo in ["ledger-api", "payments-svc"] {
        let dir = umbrella.join(repo);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.name", "Founder"]);
        git(&dir, &["config", "user.email", "founder@example.com"]);
        commit(&dir, "README.md", &format!("{repo}\n"));
    }
    let store = Arc::new(OrgStore::open_in_memory().unwrap());
    let org = store
        .create_org(&board(), NewOrg { name: "Kite".into(), ..Default::default() })
        .unwrap()
        .id;
    let project = store
        .create_project(
            &board(),
            NewProject {
                org_id: org.clone(),
                name: "Finance".into(),
                repo_path: Some(umbrella.to_string_lossy().to_string()),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
    let exec = Arc::new(FakeExec::default());
    let ws = Arc::new(GitWorkspaces { scratch_root: root.join("scratch") });
    let config = EngineConfig { memory_dir: Some(root.join("memory")), ..Default::default() };
    let engine = Engine::new(store.clone(), exec.clone(), ws, Arc::new(NoSink), config);
    World { engine, exec, store, org, project, umbrella, root }
}

impl World {
    fn craft(&self, name: &str, repo: &str, study: bool) -> String {
        self.engine
            .create_repo_agent(
                &board(),
                CreateRepoAgent {
                    org_id: self.org.clone(),
                    project_id: self.project.clone(),
                    repo: repo.into(),
                    name: name.into(),
                    title: None,
                    provider: "claude".into(),
                    model: None,
                    effort: None,
                    autonomy: None,
                    reports_to: None,
                    focus: Some("Money movement.".into()),
                    instructions: Some("Prefer small changes.".into()),
                    study,
                    start: true,
                },
            )
            .unwrap()
            .agent_id
    }

    fn last_sent(&self) -> (String, PathBuf, String) {
        self.exec.sent.lock().unwrap().last().cloned().expect("nothing sent")
    }

    async fn finish(&self, chat: &str) {
        self.engine
            .turn_finished(TurnOutcome {
                chat_id: chat.into(),
                end: TurnEnd::Done,
                provider: "claude".into(),
                model: Some("opus".into()),
                cost_usd: None,
                input_tokens: 1,
                output_tokens: 1,
                error: None,
                final_text: Some("done".into()),
                unfinished_tool: None,
            })
            .await
            .unwrap();
    }

    fn token_for(&self, chat: &str) -> String {
        let run = self.store.run_by_chat(chat).unwrap().expect("run");
        let task = self.store.task(run.task_id.as_deref().unwrap()).unwrap();
        self.engine.tokens.issue(org_engine::tools::RunContext {
            run_id: run.id,
            agent_id: run.agent_id,
            org_id: run.org_id,
            task_id: run.task_id,
            workdir: PathBuf::from(task.worktree_path.unwrap()),
        })
    }
}

#[test]
fn a_project_lists_its_repositories_and_who_owns_them() {
    let w = world("list");
    let listed = w.engine.project_repos(&w.project).unwrap();
    let repos: Vec<_> = listed.repos.iter().map(|r| r.repo.as_str()).collect();
    assert_eq!(repos, ["ledger-api", "payments-svc"]);
    assert!(listed.repos.iter().all(|r| r.owner.is_none()));

    let pay = w.craft("Pay", "payments-svc", false);
    let listed = w.engine.project_repos(&w.project).unwrap();
    let owner = listed.repos.iter().find(|r| r.repo == "payments-svc").unwrap().owner.as_ref().unwrap();
    assert_eq!(owner.agent_id, pay);

    // One agent per repository; a folder that isn't a repository is refused.
    let mut again = CreateRepoAgent {
        org_id: w.org.clone(),
        project_id: w.project.clone(),
        repo: "payments-svc".into(),
        name: "Pay 2".into(),
        title: None,
        provider: "claude".into(),
        model: None,
        effort: None,
        autonomy: None,
        reports_to: None,
        focus: None,
        instructions: None,
        study: false,
        start: false,
    };
    let err = w.engine.create_repo_agent(&board(), again.clone()).unwrap_err();
    assert!(err.to_string().contains("Pay already owns"), "{err}");
    again.repo = "../elsewhere".into();
    assert!(w.engine.create_repo_agent(&board(), again.clone()).is_err());
    again.repo = "nothing-here".into();
    assert!(w.engine.create_repo_agent(&board(), again).is_err());
    // The refused crafts left no agent behind.
    assert_eq!(w.store.agents(&w.org).unwrap().len(), 1);

    let agent = w.store.agent(&pay).unwrap();
    assert_eq!(agent.title.as_deref(), Some("payments-svc engineer"));
    let caps = agent.capabilities.unwrap();
    assert!(caps.contains("Owns the `payments-svc` repository in the Finance project") && caps.ends_with("Money movement."), "{caps}");
    assert!(agent.instructions.ends_with("Prefer small changes."));
}

#[tokio::test]
async fn a_repo_agent_works_in_its_own_repository_and_keeps_its_knowledge() {
    let w = world("work");
    let pay = w.craft("Pay", "payments-svc", true);

    // The study task runs in payments-svc only, and says there's no knowledge yet.
    w.engine.tick().await.unwrap();
    let (chat, workdir, prompt) = w.last_sent();
    assert!(prompt.contains("Study the payments-svc repository"), "{prompt}");
    assert!(prompt.contains("## Your repository") && prompt.contains("no repo knowledge yet"), "{prompt}");
    assert!(workdir.join("README.md").exists());
    assert_eq!(std::fs::read_to_string(workdir.join("README.md")).unwrap(), "payments-svc\n");
    assert!(!workdir.join("ledger-api").exists(), "a sibling repo leaked into {workdir:?}");

    let token = w.token_for(&chat);
    let saved = w
        .engine
        .call_tool(&token, "repo_knowledge_write", serde_json::json!({ "body": "## Purpose\nMoves money." }))
        .await
        .unwrap();
    assert!(saved["commit"].as_str().is_some_and(|c| c.len() == 40), "{saved}");
    let read = w.engine.call_tool(&token, "repo_knowledge_read", serde_json::json!({})).await.unwrap();
    assert_eq!(read["knowledge"], "## Purpose\nMoves money.");
    assert_eq!(read["commitsSince"], 0);
    w.finish(&chat).await;

    // The code moves on; the next task's prompt carries the knowledge and says so.
    commit(&w.umbrella.join("payments-svc"), "refunds.md", "refunds\n");
    let view = w.engine.repo_agent_view(&pay).unwrap().unwrap();
    assert_eq!(view.commits_since, Some(1));
    w.store
        .create_task(
            &board(),
            NewTask {
                org_id: w.org.clone(),
                title: "Add refunds".into(),
                assignee_agent_id: Some(pay.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    w.engine.tick().await.unwrap();
    let (_, workdir, prompt) = w.last_sent();
    assert!(prompt.contains("Add refunds"), "{prompt}");
    assert!(prompt.contains("Moves money.") && prompt.contains("1 commit landed"), "{prompt}");
    // A task with no project still runs in the agent's repository.
    assert!(workdir.join("refunds.md").exists(), "{workdir:?}");

    // The Board can edit it; over the cap is refused.
    let edited = w.engine.save_repo_knowledge(&board(), &pay, "## Purpose\nPayments.").unwrap();
    assert_eq!(edited.knowledge_updated_by.as_deref(), Some("the Board"));
    let long = "x".repeat(org_core::repo_agents::MAX_KNOWLEDGE_CHARS + 1);
    assert!(w.engine.save_repo_knowledge(&board(), &pay, &long).is_err());
}

#[tokio::test]
async fn an_ordinary_agent_is_unchanged() {
    let w = world("ordinary");
    let id = w
        .store
        .hire_agent(
            &board(),
            NewAgent {
                org_id: w.org.clone(),
                name: "Generalist".into(),
                role: AgentRole::Engineer,
                title: None,
                icon: None,
                reports_to: None,
                capabilities: None,
                provider: "claude".into(),
                account_id: None,
                model: None,
                effort: None,
                instructions: String::new(),
                autonomy: None,
                built_in: false,
            },
        )
        .unwrap()
        .agent
        .id;
    w.engine.resume_agent(&board(), &id).unwrap();
    assert!(w.engine.repo_agent_view(&id).unwrap().is_none());
    w.store
        .create_task(
            &board(),
            NewTask {
                org_id: w.org.clone(),
                title: "Look around".into(),
                project_id: Some(w.project.clone()),
                assignee_agent_id: Some(id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    w.engine.tick().await.unwrap();
    let (chat, workdir, prompt) = w.last_sent();
    assert!(!prompt.contains("## Your repository"), "{prompt}");
    // The umbrella project still gives it every repository.
    assert!(workdir.join("ledger-api").exists() && workdir.join("payments-svc").exists(), "{workdir:?}");
    let token = w.token_for(&chat);
    let err = w
        .engine
        .call_tool(&token, "repo_knowledge_write", serde_json::json!({ "body": "x" }))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("note_write"), "{err}");
}

#[tokio::test]
async fn memory_is_kept_as_markdown_files_in_the_agents_folder() {
    use org_core::agent_memory::MemoryKind;
    let w = world("memory");
    let pay = w.craft("Pay", "payments-svc", true);
    let folder = w.root.join("memory").join(&w.org).join(&pay);

    // The tab names the folder; a repo agent has repo knowledge, then notes.
    let mem = w.engine.agent_memory(&pay).unwrap();
    assert_eq!(mem.folder.as_deref(), Some(folder.to_string_lossy().as_ref()));
    assert!(mem.repo_agent);
    let kinds: Vec<_> = mem.files.iter().map(|f| f.kind).collect();
    assert_eq!(kinds, [MemoryKind::RepoKnowledge, MemoryKind::Notes]);

    // The agent's tool writes land in its files.
    w.engine.tick().await.unwrap();
    let (chat, _, _) = w.last_sent();
    let token = w.token_for(&chat);
    w.engine
        .call_tool(&token, "repo_knowledge_write", serde_json::json!({ "body": "## Purpose\nMoves money." }))
        .await
        .unwrap();
    w.engine.call_tool(&token, "note_write", serde_json::json!({ "body": "Run make test." })).await.unwrap();
    let read = |f: &str| std::fs::read_to_string(folder.join(f)).unwrap();
    assert_eq!(read("repo-knowledge.md"), "## Purpose\nMoves money.\n");
    assert_eq!(read("notes.md"), "Run make test.\n");

    // An edit made to the file later is taken in, as the Board's, and the agent reads it.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(folder.join("notes.md"), "Run make test-all.\n").unwrap();
    let read_back = w.engine.call_tool(&token, "note_read", serde_json::json!({})).await.unwrap();
    assert_eq!(read_back["notes"], "Run make test-all.");
    let mem = w.engine.agent_memory(&pay).unwrap();
    let notes = mem.files.iter().find(|f| f.kind == MemoryKind::Notes).unwrap();
    assert_eq!(notes.updated_by.as_deref(), Some("the Board"));
    assert!(notes.problem.is_none());

    // An edit over the cap isn't taken in, and the file keeps what was typed.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let long = "x".repeat(org_core::intake::MAX_NOTE_CHARS + 1);
    std::fs::write(folder.join("notes.md"), &long).unwrap();
    let mem = w.engine.agent_memory(&pay).unwrap();
    let notes = mem.files.iter().find(|f| f.kind == MemoryKind::Notes).unwrap();
    assert_eq!(notes.body, "Run make test-all.");
    assert!(notes.problem.as_deref().is_some_and(|p| p.contains("not taken in")), "{:?}", notes.problem);
    assert_eq!(read("notes.md"), long);

    // A Board save replaces it and rewrites the file; agents can't use this path.
    let mem = w.engine.save_agent_memory(&board(), &pay, MemoryKind::Notes, "Short.").unwrap();
    assert!(mem.files.iter().all(|f| f.problem.is_none()));
    assert_eq!(read("notes.md"), "Short.\n");
    assert!(w.engine.save_agent_memory(&Actor::Agent(pay.clone()), &pay, MemoryKind::Notes, "x").is_err());

    // A deleted file is written again from what's stored.
    std::fs::remove_file(folder.join("repo-knowledge.md")).unwrap();
    w.engine.agent_memory(&pay).unwrap();
    assert_eq!(read("repo-knowledge.md"), "## Purpose\nMoves money.\n");
}

#[test]
fn an_ordinary_agent_has_only_notes_and_no_repo_knowledge() {
    use org_core::agent_memory::MemoryKind;
    let w = world("memory-plain");
    let id = w
        .store
        .hire_agent(
            &board(),
            NewAgent {
                org_id: w.org.clone(),
                name: "Generalist".into(),
                role: AgentRole::Engineer,
                title: None,
                icon: None,
                reports_to: None,
                capabilities: None,
                provider: "claude".into(),
                account_id: None,
                model: None,
                effort: None,
                instructions: String::new(),
                autonomy: None,
                built_in: false,
            },
        )
        .unwrap()
        .agent
        .id;
    let mem = w.engine.agent_memory(&id).unwrap();
    assert!(!mem.repo_agent);
    assert_eq!(mem.files.iter().map(|f| f.kind).collect::<Vec<_>>(), [MemoryKind::Notes]);
    assert!(w.engine.save_agent_memory(&board(), &id, MemoryKind::RepoKnowledge, "x").is_err());
    w.engine.save_agent_memory(&board(), &id, MemoryKind::Notes, "Hello").unwrap();
    let file = w.root.join("memory").join(&w.org).join(&id).join("notes.md");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "Hello\n");
}
