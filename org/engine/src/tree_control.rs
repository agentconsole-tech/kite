//! Pause and resume a task tree from the Board
//! (`task-coordination/tree-control`). The store keeps the hold
//! (`org_store::holds`) and the orchestrator skips held tasks; this module
//! adds what needs the executor: a pause stops runs in flight inside the
//! tree, and a resume pokes the orchestrator so eligible work starts. The
//! preview rules are `org_core::tree_control`. It also holds the Board's
//! session reset for a task (start the next run in a fresh CLI session) and
//! the agent setup check.

use org_core::tree_control::{self, TreeMode, TreePreview, TreeTaskInput};
use org_core::{Actor, Id, OrgError, Result};

use crate::{Engine, OrgEvent};

fn board_only(actor: &Actor) -> Result<()> {
    if actor.is_human() {
        Ok(())
    } else {
        Err(OrgError::forbidden(
            "Only the Board pauses or resumes a task tree",
        ))
    }
}

impl Engine {
    /// What pausing or resuming `root_id`'s tree would do: every task with its
    /// depth and skip reason, runs a pause would stop, and warnings.
    pub fn tree_preview(&self, root_id: &Id, mode: TreeMode) -> Result<TreePreview> {
        let root = self.store.task(root_id)?;
        let held = self.store.held_task_ids(&root.org_id)?;
        let snapshot = self.store.tree_cancel_snapshot(root_id)?;
        let mut inputs = Vec::new();
        for (t, depth) in self.store.subtree(root_id)? {
            let running = self.store.task_queue(&t.id)?.live_run_id.is_some();
            inputs.push(TreeTaskInput {
                identifier: t.identifier.clone(),
                title: t.title.clone(),
                status: t.status,
                depth,
                has_agent: t.assignee_agent_id.is_some(),
                running,
                held: held.contains(&t.id),
                cancel_snapshot: snapshot.get(&t.id).map(|(s, _)| *s),
                changed_after_cancel: snapshot.get(&t.id).is_some_and(|(_, changed)| *changed),
            });
        }
        Ok(tree_control::preview(mode, &inputs))
    }

    /// Pause `root_id` and everything below it: records the hold, then stops
    /// each run in flight in the tree (the work so far stays in its worktree).
    /// Returns how many runs were stopped.
    pub async fn pause_tree(&self, actor: &Actor, root_id: &Id) -> Result<usize> {
        board_only(actor)?;
        self.store.create_hold(actor, root_id)?;
        let mut stopped = 0;
        for (t, _) in self.store.subtree(root_id)? {
            if self.store.task_queue(&t.id)?.live_run_id.is_some()
                && self.interrupt_task(actor, &t.id).await.is_ok()
            {
                stopped += 1;
            }
            self.emit(OrgEvent::Task(t.id.clone()));
        }
        Ok(stopped)
    }

    /// Resume `root_id`'s tree: releases the holds rooted in it and wakes the
    /// orchestrator. Returns how many holds were released.
    pub fn resume_tree(&self, actor: &Actor, root_id: &Id) -> Result<usize> {
        board_only(actor)?;
        let released = self.store.release_holds(actor, root_id)?;
        for (t, _) in self.store.subtree(root_id)? {
            self.emit(OrgEvent::Task(t.id));
        }
        self.poke();
        Ok(released)
    }

    /// Cancel every unfinished task in `root_id`'s tree, keeping a snapshot to
    /// restore from. Runs in flight are stopped first. Returns tasks cancelled.
    pub async fn cancel_tree(&self, actor: &Actor, root_id: &Id) -> Result<usize> {
        board_only(actor)?;
        for (t, _) in self.store.subtree(root_id)? {
            if self.store.task_queue(&t.id)?.live_run_id.is_some() {
                let _ = self.interrupt_task(actor, &t.id).await;
            }
        }
        let n = self.store.cancel_tree(actor, root_id)?;
        for (t, _) in self.store.subtree(root_id)? {
            self.emit(OrgEvent::Task(t.id));
        }
        Ok(n)
    }

    /// Put back the latest tree cancel of `root_id` (tasks changed since are
    /// left alone) and wake the orchestrator. Returns tasks restored.
    pub fn restore_tree(&self, actor: &Actor, root_id: &Id) -> Result<usize> {
        board_only(actor)?;
        let n = self.store.restore_tree(actor, root_id)?;
        for (t, _) in self.store.subtree(root_id)? {
            self.emit(OrgEvent::Task(t.id));
        }
        self.poke();
        Ok(n)
    }

    /// Board: start the task's next run in a fresh CLI session (no resume of
    /// earlier chats). Refused while a run is live. See `OrgStore::reset_task_session`.
    pub fn reset_task_session(&self, actor: &Actor, task_id: &Id) -> Result<()> {
        board_only(actor)?;
        if self.store.task(task_id)?.conversation_agent_id.is_some() {
            return Err(OrgError::invalid("In a chat, type /new to start fresh"));
        }
        self.store.reset_task_session(actor, task_id)?;
        self.emit(OrgEvent::Task(task_id.clone()));
        Ok(())
    }

    /// Check that an agent can run: its CLI, its account's sign-in and its
    /// model (`runs-adapters/validation`). Read-only.
    pub async fn check_agent(&self, agent_id: &Id) -> Result<crate::ports::AgentCheck> {
        let agent = self.store.agent(agent_id)?;
        Ok(self.executor.check_agent(&agent).await)
    }

    /// Fill in costs that ended unpriced (`budgets-costs/accounting-recovery`):
    /// each run's chat is asked for the cost it reported later; a found cost
    /// is recorded as a new event (so budgets see it) and the old one marked
    /// recovered. Returns (checked, recovered). No run is repeated.
    pub fn recover_costs(&self, actor: &Actor, org_id: &Id) -> Result<(usize, usize)> {
        board_only(actor)?;
        let missing = self.store.unpriced_costs(org_id)?;
        let mut recovered = 0;
        for m in &missing {
            let Some(usd) = self.executor.recover_cost(&m.chat_id) else {
                continue;
            };
            let cost = crate::money_from_usd(usd);
            self.store.record_cost(
                &Actor::System,
                org_store::budgets::NewCost {
                    agent_id: m.agent_id.clone(),
                    run_id: Some(m.run_id.clone()),
                    task_id: m.task_id.clone(),
                    provider: m.provider.clone(),
                    model: m.model.clone(),
                    priced: true,
                    input_tokens: 0,
                    output_tokens: 0,
                    cost,
                    billing: Some(m.billing),
                },
            )?;
            self.store.mark_cost_recovered(actor, &m.cost_id, cost)?;
            recovered += 1;
        }
        if recovered > 0 {
            self.emit(OrgEvent::Org(org_id.clone()));
        }
        Ok((missing.len(), recovered))
    }
}
