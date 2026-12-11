//! Cases and status cards, the parts with effects (features `cases/handoffs`,
//! `status-cards/generation`). Rules are `org_core::cases`; storage is
//! `org_store::cases` and `org_store::status_cards`.
//!
//! A refresh costs an agent run, so it starts only when the Board asks, or each morning
//! on a card they set to daily. Its result is the run's final text, and the run changes
//! nothing: its folder isn't kept, and status and question tools are refused.

use chrono::{DateTime, Local, TimeZone, Timelike};
use org_core::cases::{card_due, card_request, MAX_WATCHED};
use org_core::{Actor, Id, Result, Task};
use org_store::cases::Case;
use org_store::search::SearchQuery;
use serde_json::{json, Value};

use crate::tools::RunContext;
use crate::{Engine, OrgEvent};

impl Engine {
    /// A transient case journey: the case, its handoff chain and its linked
    /// tasks. Used by the case page's "Journey" preview; nothing is stored.
    pub fn case_spec(
        &self,
        org_id: &Id,
        case_id: &Id,
    ) -> Result<org_core::diagram::DiagramSpec> {
        use org_core::diagram::{DiagramSpec, EdgeSpec, Layout, NodeKind, NodeRef, NodeSpec, Verb};
        let detail = self.store.case_detail(case_id)?;
        if detail.case.org_id != *org_id {
            return Err(org_core::OrgError::not_found("Case"));
        }
        let mut nodes = vec![NodeSpec {
            id: "case".into(),
            label: format!("{} · {}", detail.case.identifier, detail.case.title)
                .chars()
                .take(80)
                .collect(),
            kind: NodeKind::Note,
            tech: Some(detail.case.status.as_str().replace('_', " ")),
            target: Some(NodeRef {
                kind: "case".into(),
                id: detail.case.id.clone(),
                label: Some(detail.case.identifier.clone()),
            }),
            group: None,
        }];
        let mut edges = Vec::new();
        if !detail.handoffs.is_empty() {
            edges.push(EdgeSpec {
                from: "case".into(),
                to: "h0".into(),
                verb: Verb::Watches,
                label: Some("starts".into()),
            });
        }
        for (i, handoff) in detail.handoffs.iter().take(29).enumerate() {
            nodes.push(NodeSpec {
                id: format!("h{i}"),
                label: format!(
                    "{}. {} → {}",
                    i + 1,
                    handoff.from_name.clone().unwrap_or_else(|| "Board".into()),
                    handoff.to_name
                )
                .chars()
                .take(80)
                .collect(),
                kind: NodeKind::Task,
                tech: handoff.phase.clone(),
                target: None,
                group: None,
            });
            if i > 0 {
                edges.push(EdgeSpec {
                    from: format!("h{}", i - 1),
                    to: format!("h{i}"),
                    verb: Verb::Watches,
                    label: Some("hands to".into()),
                });
            }
        }
        for (i, task) in detail.tasks.iter().take(29).enumerate() {
            nodes.push(NodeSpec {
                id: format!("t{i}"),
                label: format!("{} · {}", task.identifier, task.title)
                    .chars()
                    .take(80)
                    .collect(),
                kind: NodeKind::Task,
                tech: Some(task.status.as_str().replace('_', " ")),
                target: Some(NodeRef {
                    kind: "task".into(),
                    id: task.id.clone(),
                    label: Some(task.identifier.clone()),
                }),
                group: None,
            });
            edges.push(EdgeSpec {
                from: "case".into(),
                to: format!("t{i}"),
                verb: Verb::Watches,
                label: Some("work".into()),
            });
        }
        Ok(DiagramSpec {
            title: format!("Case — {}", detail.case.identifier).chars().take(80).collect(),
            layout: Layout::Lr,
            nodes,
            edges,
        })
    }

    /// Hand a case's primary task to another agent. Their next run picks it up.
    pub fn hand_off_case(
        &self,
        actor: &Actor,
        case_id: &Id,
        to_agent: &Id,
        phase: Option<&str>,
        note: Option<&str>,
        version: i64,
    ) -> Result<Case> {
        let c = self
            .store
            .hand_off_case(actor, case_id, to_agent, phase, note, version)?;
        if let Some(t) = &c.work_task_id {
            self.emit(OrgEvent::Task(t.clone()));
        }
        self.emit(OrgEvent::Org(c.org_id.clone()));
        self.poke();
        Ok(c)
    }

    /// Lines for a run's prompt about the cases its task belongs to.
    pub(crate) fn case_context(&self, task_id: &str) -> Result<Option<String>> {
        let cases = self.store.task_cases(task_id)?;
        if cases.is_empty() {
            return Ok(None);
        }
        let lines: Vec<String> = cases
            .iter()
            .map(|c| {
                let phase = c
                    .phase
                    .as_ref()
                    .map_or(String::new(), |p| format!(", phase {p}"));
                let fields: Vec<String> = org_core::cases::flatten_fields(&c.fields)
                    .into_iter()
                    .map(|r| format!("{} = {}", r.key, r.value))
                    .collect();
                format!(
                    "- Case {} ({}{phase}): {}{}",
                    c.identifier,
                    c.case_type,
                    c.title,
                    if fields.is_empty() {
                        String::new()
                    } else {
                        format!(". {}", fields.join("; "))
                    }
                )
            })
            .collect();
        Ok(Some(lines.join("\n")))
    }

    /// `case_handoff`: an agent passes the case its current task belongs to. Only the
    /// run holding that task can, and it takes effect once that run ends.
    pub(crate) fn tool_case_handoff(&self, ctx: &RunContext, params: &Value) -> Result<Value> {
        let task_id = ctx
            .task_id
            .clone()
            .ok_or_else(|| org_core::OrgError::invalid("This run has no task"))?;
        let case = self
            .store
            .task_cases(&task_id)?
            .into_iter()
            .find(|c| c.work_task_id.as_deref() == Some(task_id.as_str()))
            .ok_or_else(|| org_core::OrgError::invalid("This task isn't a case's primary work"))?;
        let who = params.get("to").and_then(Value::as_str).unwrap_or("");
        let to = self
            .store
            .agents(&ctx.org_id)?
            .into_iter()
            .find(|a| a.name.eq_ignore_ascii_case(who))
            .ok_or_else(|| org_core::OrgError::invalid(format!("Nobody is called `{who}`")))?;
        self.store.queue_case_handoff(
            &Actor::Agent(ctx.agent_id.clone()),
            &ctx.run_id,
            &case.id,
            &to.id,
            params.get("phase").and_then(Value::as_str),
            params.get("note").and_then(Value::as_str),
            case.handoff_version,
        )?;
        Ok(
            json!({ "ok": true, "next": format!("{} takes over when you end your turn. End it now with a one-line summary.", to.name) }),
        )
    }

    /// Apply a handoff an agent asked for during its run, now that the run has ended.
    pub(crate) fn apply_queued_handoff(&self, run_id: &str) -> Result<bool> {
        let Some(q) = self.store.take_case_handoff(run_id)? else {
            return Ok(false);
        };
        match self.hand_off_case(
            &q.actor,
            &q.case_id,
            &q.to_agent,
            q.phase.as_deref(),
            q.note.as_deref(),
            q.version,
        ) {
            Ok(_) => Ok(true),
            // A handoff refused now shouldn't lose the turn's work: the task stays as it was.
            Err(e) => {
                tracing::warn!(target: "kite::org", "a queued case handoff was refused: {e}");
                Ok(false)
            }
        }
    }

    /// Refresh a card: what its query finds right now, sent to its agent as a hidden task.
    pub fn refresh_status_card(&self, actor: &Actor, card_id: &Id) -> Result<Task> {
        let card = self.store.status_card(card_id)?;
        let mut watched: Vec<String> = Vec::new();
        if let Some(q) = &card.query {
            let hits = self.store.search(&SearchQuery {
                org_id: card.org_id.clone(),
                text: q.clone(),
                kinds: vec!["task".into()],
                limit: Some(MAX_WATCHED as u32),
            })?;
            watched = hits
                .hits
                .iter()
                .map(|h| {
                    format!(
                        "- {} {} ({})",
                        h.identifier.as_deref().unwrap_or(""),
                        h.title,
                        h.task_status.map_or("unknown", |s| s.as_str())
                    )
                })
                .collect();
        }
        let task = self.store.start_card_refresh(
            actor,
            card_id,
            card_request(&card.prompt, &watched),
            &watched,
        )?;
        self.emit(OrgEvent::Org(card.org_id.clone()));
        self.poke();
        Ok(task)
    }

    /// Give up on a refresh that hasn't started, say because its agent is paused or out
    /// of budget, so a card can't be stuck on "refreshing". One already running ends by
    /// itself, or from Stop on its agent.
    pub fn cancel_card_refresh(&self, card_id: &Id) -> Result<()> {
        let card = self.store.status_card(card_id)?;
        let Some(task) = &card.refreshing_task_id else {
            return Ok(());
        };
        let t = self.store.task(task)?;
        if t.checkout_run_id.is_some() || t.execution_run_id.is_some() {
            return Err(org_core::OrgError::conflict(
                "This refresh is already running. It will finish by itself.",
                None,
            ));
        }
        self.store
            .finish_card_refresh(card_id, Err("You cancelled the refresh before it started"))?;
        self.emit(OrgEvent::Org(card.org_id));
        Ok(())
    }

    /// Refresh daily cards due at this local time. One that can't start records nothing
    /// and is tried again next tick, so a paused agent catches up once resumed.
    pub fn refresh_due_cards_at<Tz: TimeZone>(&self, now: DateTime<Tz>) -> Result<usize> {
        let mut started = 0;
        for (card, last) in self.store.daily_status_cards()? {
            let last_day = last.map(|l| l.with_timezone(&now.timezone()).date_naive());
            if card_due(card.refresh, last_day, now.date_naive(), now.hour())
                && self.refresh_status_card(&Actor::System, &card.id).is_ok()
            {
                started += 1;
            }
        }
        Ok(started)
    }

    pub(crate) fn refresh_due_cards(&self) {
        if let Err(e) = self.refresh_due_cards_at(Local::now()) {
            tracing::warn!(target: "kite::org", "couldn't refresh status cards: {e}");
        }
    }
}
