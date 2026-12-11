//! The Board's API for the `kite` CLI (`cli-auth`, `domain-commands`,
//! `outputs`, `run-controls`): one
//! dispatcher, `board_call`, from a method name (`org_core::cli::methods`)
//! and JSON params to the same store and engine calls the app's screens use,
//! so every rule, permission and Ledger entry applies unchanged. `org-api`
//! serves it on the private socket; the CLI's throwaway instance calls it
//! in-process.
//!
//! Sign-in (`cli.login` / `cli.poll`) is the only part that works without a
//! token. Everything else needs a live CLI token and acts as the local Board.

use std::collections::BTreeMap;
use std::path::Path;

use org_core::approval_rules::Decision;
use org_core::cli::{self, normalize_code, user_code, LoginStatus, Scope, TokenKind};
use org_core::feedback::FeedbackFilter;
use org_core::{Actor, Id, OrgError, Result, Sprint, Task, TaskPriority, TaskStatus};
use org_store::ledger::LedgerQuery;
use org_store::runs::RunQuery;
use org_store::sprints::{NewSprint, SprintPatch};
use org_store::tasks::{NewTask, TaskQuery};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{Engine, OrgEvent};

/// SHA-256 of a CLI token, as hex (what the store keeps).
pub fn hash_token(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What `cli.login` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginStart {
    /// What the CLI polls with.
    pub device_code: String,
    /// What the person compares with the app.
    pub user_code: String,
    pub expires_at: org_core::Timestamp,
}

fn args<T: DeserializeOwned>(params: Value) -> Result<T> {
    serde_json::from_value(params).map_err(|e| OrgError::invalid(format!("Bad parameters: {e}")))
}

fn out<T: Serialize>(v: T) -> Result<Value> {
    serde_json::to_value(v).map_err(|e| OrgError::storage(e.to_string()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrgArg {
    org_id: Id,
}

#[derive(Deserialize)]
struct TaskArg {
    /// An id or an identifier like `KIT-12`.
    task: String,
}

fn board() -> Actor {
    Actor::Board("board".into())
}

/// Whether a login is finished (for the CLI's poll loop).
pub fn login_done(status: LoginStatus) -> bool {
    status != LoginStatus::Pending
}

impl Engine {
    fn task_ref(&self, r: &str) -> Result<Task> {
        self.store
            .task(r)
            .or_else(|_| self.store.task_by_identifier(&r.to_uppercase()))
    }

    /// A sprint by id or name, inside one company (the CLI's shorthand).
    fn sprint_ref(&self, org_id: &Id, r: &str) -> Result<Sprint> {
        self.store
            .sprints(org_id)?
            .into_iter()
            .find(|s| s.id == r || s.name.eq_ignore_ascii_case(r))
            .ok_or_else(|| OrgError::not_found("Sprint"))
    }

    /// Comma-separated task ids or identifiers, all in this company.
    fn tasks_arg(&self, org_id: &Id, tasks: &str) -> Result<Vec<Id>> {
        tasks
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|r| {
                let t = self.task_ref(r)?;
                if &t.org_id != org_id {
                    return Err(OrgError::not_found("Task"));
                }
                Ok(t.id)
            })
            .collect()
    }

    /// Start a login: `token_hash` is the SHA-256 (hex) of a token the client made;
    /// `grant` says what it asks for (the CLI: everything; an assistant: one company and a scope).
    pub fn cli_login(
        &self,
        client_name: &str,
        token_hash: &str,
        grant: &org_store::cli::Grant,
    ) -> Result<LoginStart> {
        if token_hash.len() != 64 || !token_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(OrgError::invalid("Send the token's SHA-256, not the token"));
        }
        let device = uuid::Uuid::new_v4().simple().to_string();
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&uuid::Uuid::new_v4().as_bytes()[..8]);
        let login = self.store.begin_cli_login(
            &device,
            &user_code(&bytes),
            client_name,
            token_hash,
            grant,
        )?;
        self.sink.changed(&OrgEvent::Org(String::new()));
        Ok(LoginStart {
            device_code: device,
            user_code: login.user_code,
            expires_at: login.expires_at,
        })
    }

    /// Approve or deny a CLI login by the code it shows (Board, from the app).
    pub fn decide_cli_login(
        &self,
        actor: &Actor,
        code: &str,
        approve: bool,
    ) -> Result<org_store::cli::CliLogin> {
        self.store
            .decide_cli_login(actor, &normalize_code(code)?, approve)
    }

    /// Answer one CLI call. `cli.login`, `cli.poll` and `cli.methods` need no token;
    /// anything else needs a live CLI token and acts as the local Board.
    pub async fn board_call(&self, token: &str, method: &str, params: Value) -> Result<Value> {
        match method {
            "cli.login" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    client_name: String,
                    token_hash: String,
                    #[serde(default)]
                    kind: TokenKind,
                    #[serde(default)]
                    org_id: Option<Id>,
                    #[serde(default)]
                    scope: Option<Scope>,
                }
                let a: A = args(params)?;
                let scope = a.scope.unwrap_or(if a.kind == TokenKind::Assistant {
                    Scope::Read
                } else {
                    Scope::Write
                });
                return out(self.cli_login(
                    &a.client_name,
                    &a.token_hash,
                    &org_store::cli::Grant {
                        kind: a.kind,
                        org_id: a.org_id,
                        scope,
                    },
                )?);
            }
            "cli.poll" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    device_code: String,
                }
                let a: A = args(params)?;
                return out(self.store.cli_login_status(&a.device_code)?);
            }
            "cli.methods" => return out(cli::methods()),
            _ => {}
        }
        if !cli::is_token(token) {
            return Err(OrgError::forbidden("Sign in first: run kite login"));
        }
        let who = self.store.cli_token_by_hash(&hash_token(token))?;
        if method == "cli.whoami" {
            return out(
                json!({ "name": who.name, "kind": who.kind, "orgId": who.org_id, "orgName": who.org_name, "scope": who.scope, "gatewayId": who.gateway_id }),
            );
        }
        // A gateway client has its gateway's tools and nothing else.
        if who.kind == TokenKind::Gateway {
            return self.gateway_method(&who, method, params).await;
        }
        let m = cli::method(method)?;
        if !cli::scope_allows(who.scope, &m) {
            return Err(OrgError::forbidden(format!(
                "This connection can only read, and {method} changes things"
            )));
        }
        let Some(org) = who
            .org_id
            .clone()
            .filter(|_| who.kind == TokenKind::Assistant)
        else {
            return self.board_method(method, params).await;
        };
        // An assistant sees one company: its id is filled in, and anything it names must be in it.
        if cli::NOT_FOR_ASSISTANTS.contains(&method) {
            return Err(OrgError::forbidden(format!(
                "{method} isn't available to assistants"
            )));
        }
        if method == "org.list" {
            return out(vec![self.store.org(&org)?]);
        }
        let mut params = if params.is_object() {
            params
        } else {
            json!({})
        };
        params["orgId"] = json!(org);
        // Every id the call names must be in this company, not only the first one.
        if self.orgs_of_targets(&params)?.iter().any(|o| *o != org) {
            return Err(OrgError::not_found("That"));
        }
        self.board_method(method, params).await
    }

    /// The companies of everything a call names (task, agent, approval,
    /// routine, document, run, vote, project, goal, parent task), one entry
    /// per id-bearing key present. Fails closed: a key ending in `Id` that
    /// isn't known here is refused, so a new method argument can't slip an
    /// unchecked id past an assistant's company check.
    fn orgs_of_targets(&self, params: &Value) -> Result<Vec<Id>> {
        /// Ids that need no company check: the forced company itself, a person,
        /// and a Ledger filter that only narrows a query already scoped to it.
        const UNSCOPED: &[&str] = &["orgId", "assigneeUserId", "entityId"];
        let Some(map) = params.as_object() else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        for (key, value) in map {
            let Some(v) = value.as_str() else {
                if key.ends_with("Id") && !value.is_null() && !UNSCOPED.contains(&key.as_str()) {
                    return Err(OrgError::invalid(format!("{key} must be a string")));
                }
                continue;
            };
            let org = match key.as_str() {
                "task" => self.task_ref(v)?.org_id,
                "taskId" | "parentId" => self.store.task(v)?.org_id,
                "agentId" | "assigneeAgentId" => self.store.agent(v)?.org_id,
                "approvalId" => self.store.approval(v)?.org_id,
                "routineId" => self.store.routine(v)?.org_id,
                "documentId" => self.store.document(v)?.org_id,
                "runId" => self.store.run(v)?.org_id,
                "voteId" => self.store.feedback_vote(v)?.org_id,
                "projectId" => self.store.project(v)?.org_id,
                "goalId" => self.store.goal(v)?.org_id,
                k if UNSCOPED.contains(&k) => continue,
                k if k.ends_with("Id") => {
                    return Err(OrgError::invalid(format!("{k} isn't accepted here")))
                }
                _ => continue,
            };
            found.push(org);
        }
        Ok(found)
    }

    /// Connect an outside assistant from the app (the Board's consent): makes a
    /// token, keeps only its hash, and returns the token once for the caller to
    /// save where the assistant's MCP server will read it.
    pub fn connect_assistant(
        &self,
        actor: &Actor,
        name: &str,
        org_id: &Id,
        scope: Scope,
    ) -> Result<(String, org_store::cli::CliToken)> {
        let mut bytes = [0u8; 32];
        bytes[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        bytes[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        let token = cli::token_from(&bytes);
        let row =
            self.store
                .create_assistant_token(actor, name, &hash_token(&token), org_id, scope)?;
        Ok((token, row))
    }

    /// Run one registered Board method as the local Board (the caller checked access).
    pub async fn board_method(&self, method: &str, params: Value) -> Result<Value> {
        let actor = board();
        match method {
            "org.list" => out(self.store.orgs()?),
            "task.list" => {
                let q: TaskQuery = args(params)?;
                out(self.store.tasks(&q)?.tasks)
            }
            "task.get" => out(self.task_ref(&args::<TaskArg>(params)?.task)?),
            "task.create" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    title: String,
                    #[serde(default)]
                    description: Option<String>,
                    #[serde(default)]
                    assignee: Option<String>,
                    #[serde(default)]
                    project_id: Option<Id>,
                    #[serde(default)]
                    priority: Option<TaskPriority>,
                }
                let a: A = args(params)?;
                let assignee = match a.assignee.as_deref() {
                    Some(who) => Some(
                        self.store
                            .agents(&a.org_id)?
                            .into_iter()
                            .find(|x| x.id == who || x.name.eq_ignore_ascii_case(who))
                            .map(|x| x.id)
                            .ok_or_else(|| OrgError::not_found("Agent"))?,
                    ),
                    None => None,
                };
                let created = self.store.create_task(
                    &actor,
                    NewTask {
                        org_id: a.org_id,
                        title: a.title,
                        description: a.description,
                        project_id: a.project_id,
                        priority: a.priority,
                        assignee_agent_id: assignee,
                        ..Default::default()
                    },
                )?;
                self.emit(OrgEvent::Task(created.task.id.clone()));
                self.poke();
                out(created)
            }
            "task.comment" => {
                #[derive(Deserialize)]
                struct A {
                    task: String,
                    body: String,
                }
                let a: A = args(params)?;
                let t = self.task_ref(&a.task)?;
                let sent = self.send_message(&actor, &t.id, &a.body)?;
                self.emit(OrgEvent::Task(t.id.clone()));
                self.poke();
                out(sent)
            }
            "task.comments" => out(self
                .store
                .comments(&self.task_ref(&args::<TaskArg>(params)?.task)?.id)?),
            "task.status" => {
                #[derive(Deserialize)]
                struct A {
                    task: String,
                    status: TaskStatus,
                    #[serde(default)]
                    version: Option<i64>,
                }
                let a: A = args(params)?;
                let t = self.task_ref(&a.task)?;
                let moved = self
                    .store
                    .transition_task(&actor, &t.id, a.status, a.version)?;
                self.emit(OrgEvent::Task(t.id));
                self.poke();
                out(moved)
            }
            "agent.list" => out(self.store.agents(&args::<OrgArg>(params)?.org_id)?),
            "agent.pause" | "agent.resume" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    agent_id: Id,
                    #[serde(default)]
                    reason: Option<String>,
                }
                let a: A = args(params)?;
                out(if method == "agent.pause" {
                    self.pause_agent(&actor, &a.agent_id, a.reason.as_deref())
                        .await?
                } else {
                    self.resume_agent(&actor, &a.agent_id)?
                })
            }
            "project.list" => out(self.store.projects(&args::<OrgArg>(params)?.org_id)?),
            "goal.list" => out(self.store.goals(&args::<OrgArg>(params)?.org_id)?),
            "sprint.list" => {
                let org = args::<OrgArg>(params)?.org_id;
                let rows: Vec<Value> = self
                    .store
                    .sprint_progresses(&org)?
                    .into_iter()
                    .map(|p| {
                        json!({
                            "id": p.sprint.id,
                            "name": p.sprint.name,
                            "status": p.sprint.status,
                            "startsOn": p.sprint.starts_on,
                            "endsOn": p.sprint.ends_on,
                            "total": p.counts.total,
                            "done": p.counts.done,
                            "open": p.counts.total - p.counts.done - p.counts.cancelled,
                            "daysLeft": p.days_left,
                            "spend": p.spend.to_string(),
                        })
                    })
                    .collect();
                out(rows)
            }
            "sprint.get" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    sprint: String,
                }
                let a: A = args(params)?;
                let sprint = self.sprint_ref(&a.org_id, &a.sprint)?;
                let p = self.store.sprint_progress(&sprint.id)?;
                out(json!({
                    "id": sprint.id,
                    "name": sprint.name,
                    "status": sprint.status,
                    "goal": sprint.goal,
                    "startsOn": sprint.starts_on,
                    "endsOn": sprint.ends_on,
                    "total": p.counts.total,
                    "done": p.counts.done,
                    "open": p.counts.total - p.counts.done - p.counts.cancelled,
                    "daysLeft": p.days_left,
                    "spend": p.spend.to_string(),
                    "spendCap": p.sprint.spend_cap.map(|m| m.to_string()),
                }))
            }
            "sprint.create" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    #[serde(default)]
                    name: String,
                    #[serde(default)]
                    goal: Option<String>,
                    #[serde(default)]
                    goal_id: Option<Id>,
                    starts_on: chrono::NaiveDate,
                    ends_on: chrono::NaiveDate,
                    #[serde(default)]
                    spend_cap: Option<org_core::Money>,
                }
                let a: A = args(params)?;
                let created = self.store.create_sprint(
                    &actor,
                    NewSprint {
                        org_id: a.org_id.clone(),
                        name: a.name,
                        goal: a.goal,
                        goal_id: a.goal_id,
                        starts_on: a.starts_on,
                        ends_on: a.ends_on,
                        spend_cap: a.spend_cap,
                    },
                )?;
                self.emit(OrgEvent::Org(a.org_id));
                out(created)
            }
            "sprint.update" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    sprint: String,
                    #[serde(default)]
                    name: Option<String>,
                    #[serde(default)]
                    goal: Option<String>,
                    #[serde(default)]
                    starts_on: Option<chrono::NaiveDate>,
                    #[serde(default)]
                    ends_on: Option<chrono::NaiveDate>,
                    #[serde(default)]
                    spend_cap: Option<org_core::Money>,
                }
                let a: A = args(params)?;
                let sprint = self.sprint_ref(&a.org_id, &a.sprint)?;
                let patch = SprintPatch {
                    name: a.name,
                    goal: a.goal.map(Some),
                    goal_id: None,
                    starts_on: a.starts_on,
                    ends_on: a.ends_on,
                    spend_cap: a.spend_cap.map(Some),
                };
                let updated = self.store.update_sprint(&actor, &sprint.id, patch)?;
                self.emit(OrgEvent::Org(a.org_id));
                out(updated)
            }
            "sprint.start" | "sprint.cancel" | "sprint.plan" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    sprint: String,
                }
                let a: A = args(params)?;
                let sprint = self.sprint_ref(&a.org_id, &a.sprint)?;
                match method {
                    "sprint.start" => {
                        let started = self.store.start_sprint(&actor, &sprint.id)?;
                        self.emit(OrgEvent::Org(a.org_id));
                        out(started)
                    }
                    "sprint.cancel" => {
                        let cancelled = self.store.cancel_sprint(&actor, &sprint.id)?;
                        self.emit(OrgEvent::Org(a.org_id));
                        out(cancelled)
                    }
                    _ => {
                        let task = self.plan_sprint(&actor, &sprint.id)?;
                        self.emit(OrgEvent::Task(task.id.clone()));
                        out(task)
                    }
                }
            }
            "sprint.complete" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    sprint: String,
                    #[serde(default)]
                    carry_to: Option<String>,
                }
                let a: A = args(params)?;
                let sprint = self.sprint_ref(&a.org_id, &a.sprint)?;
                let carry = match a.carry_to.as_deref() {
                    Some(target) => Some(self.sprint_ref(&a.org_id, target)?.id),
                    None => None,
                };
                let completed =
                    self.store
                        .complete_sprint(&actor, &sprint.id, carry.as_ref())?;
                self.emit(OrgEvent::Org(a.org_id));
                out(completed)
            }
            "sprint.add" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    sprint: String,
                    tasks: String,
                }
                let a: A = args(params)?;
                let sprint = self.sprint_ref(&a.org_id, &a.sprint)?;
                let tasks = self.tasks_arg(&a.org_id, &a.tasks)?;
                let added = self
                    .store
                    .add_tasks_to_sprint(&actor, &sprint.id, &tasks)?;
                self.emit(OrgEvent::Org(a.org_id));
                out(json!({ "added": added, "sprint": sprint.name }))
            }
            "sprint.remove" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    tasks: String,
                }
                let a: A = args(params)?;
                let tasks = self.tasks_arg(&a.org_id, &a.tasks)?;
                let removed = self
                    .store
                    .remove_tasks_from_sprint(&actor, &a.org_id, &tasks)?;
                self.emit(OrgEvent::Org(a.org_id));
                out(json!({ "removed": removed }))
            }
            "approval.list" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    #[serde(default)]
                    all: bool,
                }
                let a: A = args(params)?;
                out(self.store.approvals(&a.org_id, !a.all)?)
            }
            "approval.decide" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    approval_id: Id,
                    decision: String,
                    #[serde(default)]
                    note: Option<String>,
                }
                let a: A = args(params)?;
                let d = match a.decision.as_str() {
                    "approve" => Decision::Approve,
                    "reject" => Decision::Reject,
                    other => {
                        return Err(OrgError::invalid(format!(
                            "Decision is approve or reject, not {other}"
                        )))
                    }
                };
                out(self.decide_approval(&actor, &a.approval_id, d, a.note.as_deref(), false)?)
            }
            "routine.list" => out(self
                .store
                .routines(&args::<OrgArg>(params)?.org_id, false)?),
            "routine.run" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    routine_id: Id,
                    #[serde(default)]
                    inputs: BTreeMap<String, Value>,
                }
                let a: A = args(params)?;
                out(self.run_routine(&actor, &a.routine_id, &a.inputs)?)
            }
            "cost.summary" => {
                let org = args::<OrgArg>(params)?.org_id;
                out(
                    json!({ "budgets": self.store.budget_overview(&org)?, "byAgent": self.store.spend_by(&org, "agent")?, "byBilling": self.store.spend_by(&org, "billing")?, "byCode": self.store.spend_by(&org, "code")?, "byProject": self.store.spend_by(&org, "project")? }),
                )
            }
            "activity.list" => out(self.store.ledger(&args::<LedgerQuery>(params)?)?),
            "document.list" => out(self
                .store
                .documents(&self.task_ref(&args::<TaskArg>(params)?.task)?.id)?),
            "document.get" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    document_id: Id,
                }
                out(self.store.document(&args::<A>(params)?.document_id)?)
            }
            "diagram.list" => {
                let task = self.task_ref(&args::<TaskArg>(params)?.task)?;
                let mut rows = Vec::new();
                for d in self.store.documents(&task.id)? {
                    if d.format != org_core::documents::DocFormat::Excalidraw {
                        continue;
                    }
                    let (nodes, edges, outline) = match org_core::diagram::read_body(&d.body) {
                        Ok(body) => {
                            let (n, e) = org_core::diagram::counts(&body);
                            (n, e, org_core::diagram::outline_for(&body))
                        }
                        Err(_) => (0, 0, String::new()),
                    };
                    rows.push(json!({
                        "id": d.id, "key": d.key, "title": d.title, "revision": d.revision,
                        "nodes": nodes, "edges": edges, "outline": outline, "updatedAt": d.updated_at,
                    }));
                }
                out(rows)
            }
            "diagram.get" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    document_id: Id,
                }
                let doc = self.store.document(&args::<A>(params)?.document_id)?;
                // Reuse the engine helper: it re-checks the company, refuses text
                // documents, and computes counts/outline.
                let s = self.diagram_scene(&doc.org_id, &doc.id)?;
                out(json!({
                    "documentId": s.document_id, "key": s.key, "title": s.title,
                    "revision": s.revision, "nodes": s.nodes, "edges": s.edges,
                    "outline": s.outline, "editedByBoard": s.edited_by_board,
                }))
            }
            "attachment.list" => out(self
                .store
                .attachments(&self.task_ref(&args::<TaskArg>(params)?.task)?.id)?),
            "skill.list" => out(self
                .skill_catalog(&args::<OrgArg>(params)?.org_id)?
                .installed),
            "run.list" => out(self.store.runs(&args::<RunQuery>(params)?)?),
            "run.get" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    run_id: Id,
                }
                out(self.store.run(&args::<A>(params)?.run_id)?)
            }
            "run.start" => out(json!({ "started": self.tick().await? })),
            "run.stop" => {
                let t = self.task_ref(&args::<TaskArg>(params)?.task)?;
                self.interrupt_task(&actor, &t.id).await?;
                out(json!({ "stopped": t.identifier }))
            }
            "feedback.report" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    #[serde(default)]
                    filter: FeedbackFilter,
                }
                let a: A = args(params)?;
                out(self.feedback_report(&a.org_id, &a.filter)?)
            }
            "feedback.trace" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    vote_id: Id,
                }
                out(self.feedback_trace(&args::<A>(params)?.vote_id)?)
            }
            "feedback.export" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct A {
                    org_id: Id,
                    #[serde(default)]
                    filter: FeedbackFilter,
                    out_dir: String,
                    stamp: String,
                }
                let a: A = args(params)?;
                out(self.export_feedback(
                    &actor,
                    &a.org_id,
                    &a.filter,
                    Path::new(&a.out_dir),
                    &a.stamp,
                )?)
            }
            other => Err(OrgError::invalid(format!(
                "{other} is registered but has no handler"
            ))),
        }
    }
}
