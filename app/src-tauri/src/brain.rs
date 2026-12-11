//! Tauri bindings for Brain (`../../brain/runtime`) — chat, memory and
//! reminders, running inside the Kite process the
//! same way the `agent` crates do. Speech-to-text runs as a bundled sidecar
//! process (see `voice.rs`).
//!
//! Same rule as `agent.rs`: every command is a one-line delegate. The one
//! extra job is lifecycle: [`init`] starts opening Brain in the background
//! (agent CLI detection runs the user's login shell, ~1s, so it must not
//! block startup), and every command waits for that same open via
//! `OnceCell`, so an early call just takes a moment longer.
//!
//! Streaming: [`rust_brain_send`] emits `brain:token` (a raw text fragment)
//! while the reply generates, then resolves with the `Reply`.
//!
//! Push: once Brain is open, every message it posts on its own (a fired
//! reminder, a goal nudge) is emitted as `brain:message` (a
//! `brain_runtime::Proactive`), so the UI refreshes and toasts instead of
//! polling.

use std::path::PathBuf;
use std::sync::Arc;

use brain_runtime::{Brain, Episode, GoalStatusView, GoalView, ModelSettings, Reply, Stats};
use org_core::Id;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::OnceCell;

pub struct BrainState {
    brain: OnceCell<Arc<Brain>>,
    /// Emits `brain:message` for whatever the loops post.
    app: AppHandle,
    /// `<app data>/brain` — holds `brain.sqlite3`.
    dir: PathBuf,
}

/// Registers the state and starts opening Brain (and its background
/// loops) without blocking app startup.
pub fn init(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let dir = app.path().app_data_dir()?.join("brain");
    app.manage(BrainState { brain: OnceCell::new(), app: app.clone(), dir });
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = brain(&handle.state::<BrainState>()).await {
            eprintln!("brain: failed to open: {e}");
        }
    });
    Ok(())
}

/// The opened Brain, opening it on first use. Detection is blocking, so
/// it runs on a blocking thread; the loops start once, right after.
async fn brain(state: &BrainState) -> Result<Arc<Brain>, String> {
    state
        .brain
        .get_or_try_init(|| async {
            let dir = state.dir.clone();
            let brain = tokio::task::spawn_blocking(move || {
                let model = std::env::var("BRAIN_AGENT_MODEL").ok();
                let llm = llm::AgentClient::detect(None).map(|c| c.with_model(model));
                Brain::open(&dir, llm)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
            brain.start_loops();
            forward_proactive(state.app.clone(), &brain);
            Ok(brain)
        })
        .await
        .cloned()
}

/// Re-emits every message Brain posts on its own as `brain:message`.
fn forward_proactive(app: AppHandle, brain: &Brain) {
    let mut rx = brain.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(message) => {
                    let _ = app.emit("brain:message", message);
                }
                // Missed some: the thread in SQLite still has them; the next one refreshes it.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

#[tauri::command]
pub async fn rust_brain_messages(state: State<'_, BrainState>) -> Result<Vec<Episode>, String> {
    brain(&state).await?.messages().await.map_err(err)
}

/// Handles one message; `brain:token` events carry the reply as it streams. With `org_id`, a fresh
/// organization snapshot is added to the system prompt so Brain can answer about the org and Ledger.
#[tauri::command]
pub async fn rust_brain_send(
    app: AppHandle,
    state: State<'_, BrainState>,
    org: State<'_, crate::org::OrgState>,
    content: String,
    org_id: Option<Id>,
) -> Result<Reply, String> {
    let context = org_id.as_ref().and_then(|id| match crate::org::assistant_context(org.inner(), id) {
        Ok(context) => Some(context.markdown),
        Err(e) => {
            // A snapshot is an enhancement: chat still works without one.
            eprintln!("brain: organization context unavailable: {e}");
            None
        }
    });
    let brain = brain(&state).await?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let forward = tauri::async_runtime::spawn(async move {
        while let Some(piece) = rx.recv().await {
            let _ = app.emit("brain:token", piece);
        }
    });
    let reply = brain.send_with_context(&content, context.as_deref(), Some(tx)).await.map_err(err);
    let _ = forward.await;
    reply
}

/// Writes today's brief from the org's live snapshot. Only the assistant's reply is saved, so the
/// thread has no fake user message. `brain:token` streams it like any other reply.
#[tauri::command]
pub async fn rust_brain_daily_brief(
    app: AppHandle,
    state: State<'_, BrainState>,
    org: State<'_, crate::org::OrgState>,
    org_id: Id,
) -> Result<Reply, String> {
    let context = crate::org::assistant_context(org.inner(), &org_id).map_err(|e| e.to_string())?.markdown;
    let brain = brain(&state).await?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let forward = tauri::async_runtime::spawn(async move {
        while let Some(piece) = rx.recv().await {
            let _ = app.emit("brain:token", piece);
        }
    });
    let reply = brain.daily_brief(&context, Some(tx)).await.map_err(err);
    let _ = forward.await;
    reply
}

#[tauri::command]
pub async fn rust_brain_reset(state: State<'_, BrainState>) -> Result<(), String> {
    brain(&state).await?.reset().await.map_err(err)
}

#[tauri::command]
pub async fn rust_brain_stats(state: State<'_, BrainState>) -> Result<Stats, String> {
    Ok(brain(&state).await?.stats())
}

/// The Goals panel's list: active goals (soonest deadline first), then recently closed ones.
#[tauri::command]
pub async fn rust_brain_goals(state: State<'_, BrainState>) -> Result<Vec<GoalView>, String> {
    brain(&state).await?.goals().await.map_err(err)
}

/// Adds a goal by hand (`deadline` = `YYYY-MM-DD` or null); returns the updated list.
#[tauri::command]
pub async fn rust_brain_goal_add(state: State<'_, BrainState>, title: String, deadline: Option<String>) -> Result<Vec<GoalView>, String> {
    brain(&state).await?.add_goal(&title, deadline.as_deref()).await.map_err(err)
}

/// Marks a goal completed, abandoned or active again; returns the updated list.
#[tauri::command]
pub async fn rust_brain_goal_set_status(
    state: State<'_, BrainState>,
    id: uuid::Uuid,
    status: GoalStatusView,
) -> Result<Vec<GoalView>, String> {
    brain(&state).await?.set_goal_status(id, status).await.map_err(err)
}

/// Brain → Settings: the reply and background models in use and the choices the CLI offers.
#[tauri::command]
pub async fn rust_brain_model_settings(state: State<'_, BrainState>) -> Result<ModelSettings, String> {
    brain(&state).await?.model_settings().map_err(err)
}

/// Saves the reply and background models (`""` = the CLI default); used from the next call.
#[tauri::command]
pub async fn rust_brain_set_models(state: State<'_, BrainState>, reply: String, background: String) -> Result<ModelSettings, String> {
    brain(&state).await?.set_models(&reply, &background).map_err(err)
}
