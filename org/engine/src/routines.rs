//! Routines in the engine (`routines/*`): due schedules fire at the start of
//! every orchestrator tick ([`Engine::tick`](crate::Engine::tick)), so a routine's task is picked
//! up in the same pass; Board actions go through here so the app hears about
//! them. The rules and storage are `org_core::routines` / `org_store::routines`.

use std::collections::BTreeMap;

use agent_core::Recurrence;
use org_core::routines::RoutineStatus;
use org_core::{Actor, Id, Result};
use org_store::routines::{Routine, RoutineDef, RoutineRun};
use serde_json::Value;

use crate::{Engine, OrgEvent};

impl Engine {
    /// Fire due schedules (called by the tick). Failures are logged, never fatal to the tick.
    pub(crate) fn fire_due_routines(&self) {
        match self.store.fire_due_routines() {
            Ok(fired) => {
                for run in &fired {
                    if let Some(t) = &run.task_id {
                        self.emit(OrgEvent::Task(t.clone()));
                    }
                }
                if let Some(first) = fired.first() {
                    if let Ok(r) = self.store.routine(&first.routine_id) {
                        self.emit(OrgEvent::Org(r.org_id));
                    }
                }
            }
            Err(e) => tracing::warn!(target: "kite::org", "routine schedules failed: {e}"),
        }
    }

    fn routine_changed(&self, r: &Routine) {
        self.emit(OrgEvent::Org(r.org_id.clone()));
    }

    /// Create a routine.
    pub fn create_routine(&self, actor: &Actor, org_id: &Id, def: RoutineDef) -> Result<Routine> {
        let r = self.store.create_routine(actor, org_id, def)?;
        self.routine_changed(&r);
        Ok(r)
    }

    /// Save a new revision of a routine.
    pub fn update_routine(
        &self,
        actor: &Actor,
        id: &Id,
        def: RoutineDef,
        expected_revision: Option<i64>,
    ) -> Result<Routine> {
        let r = self
            .store
            .update_routine(actor, id, def, expected_revision)?;
        self.routine_changed(&r);
        Ok(r)
    }

    /// Restore an older revision (as a new one).
    pub fn restore_routine_revision(
        &self,
        actor: &Actor,
        id: &Id,
        revision: i64,
    ) -> Result<Routine> {
        let r = self.store.restore_routine_revision(actor, id, revision)?;
        self.routine_changed(&r);
        Ok(r)
    }

    /// Activate, pause or archive a routine.
    pub fn set_routine_status(
        &self,
        actor: &Actor,
        id: &Id,
        status: RoutineStatus,
    ) -> Result<Routine> {
        let r = self.store.set_routine_status(actor, id, status)?;
        self.routine_changed(&r);
        Ok(r)
    }

    /// Add a schedule.
    pub fn add_routine_trigger(
        &self,
        actor: &Actor,
        routine_id: &Id,
        recurrence: Recurrence,
        label: Option<&str>,
    ) -> Result<Routine> {
        let r = self
            .store
            .add_routine_trigger(actor, routine_id, recurrence, label)?;
        self.routine_changed(&r);
        Ok(r)
    }

    /// Enable, disable or change a schedule.
    pub fn update_routine_trigger(
        &self,
        actor: &Actor,
        trigger_id: &Id,
        enabled: Option<bool>,
        recurrence: Option<Recurrence>,
    ) -> Result<Routine> {
        let r = self
            .store
            .update_routine_trigger(actor, trigger_id, enabled, recurrence)?;
        self.routine_changed(&r);
        Ok(r)
    }

    /// Delete a schedule.
    pub fn delete_routine_trigger(&self, actor: &Actor, trigger_id: &Id) -> Result<Routine> {
        let r = self.store.delete_routine_trigger(actor, trigger_id)?;
        self.routine_changed(&r);
        Ok(r)
    }

    /// Run now with `inputs`; the task starts on the next tick (poked now).
    pub fn run_routine(
        &self,
        actor: &Actor,
        routine_id: &Id,
        inputs: &BTreeMap<String, Value>,
    ) -> Result<RoutineRun> {
        let run = self.store.fire_routine(actor, routine_id, inputs)?;
        if let Some(t) = &run.task_id {
            self.emit(OrgEvent::Task(t.clone()));
        }
        if let Ok(r) = self.store.routine(routine_id) {
            self.routine_changed(&r);
        }
        self.poke();
        Ok(run)
    }
}
