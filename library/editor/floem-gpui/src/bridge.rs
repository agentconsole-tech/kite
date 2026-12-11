//! Reactive model layer for the editor stack (decision D21, spike S11).
//!
//! Lapce's editor engine (Floem `views/editor`) and its `Doc`/`EditorData` are ~10k lines of
//! signal-driven code: `RwSignal`s, `create_effect`/`create_memo` chains, and async LSP results
//! delivered by `create_ext_action`. Rewriting all of that into plain entity fields means finding
//! every implicit effect by hand. Instead the port keeps Floem's UI-free runtime
//! (`floem_reactive`, depends only on `smallvec`) for that model code and bridges it to GPUI:
//!
//! - **Rendering:** a GPUI view reads signals inside [`ViewTracker::track`]. The tracker records
//!   exactly the signals read; when any of them changes, that view (and only that view) is
//!   notified. No manual `cx.notify()`, so no stale view from a forgotten notify (G30).
//! - **Async:** [`create_ext_action`] is Floem's API: the returned closure is `Send`, may be
//!   called from any thread, and runs the action on the main thread inside a child scope.
//! - **Timers:** [`exec_after`] / [`TimerToken`] are Floem's API on GPUI's executor.
//!
//! Notifications are queued (a signal can change while another entity is being updated, when no
//! `&mut App` is available) and flushed by one foreground task, before the next frame.

use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

pub use floem_reactive::*;
use futures::{StreamExt, channel::mpsc};
use gpui::{App, BackgroundExecutor, Context, EntityId, ForegroundExecutor};

/// (action id, payload). One-shot actions are removed when they run; repeating ones stay until
/// their scope is disposed.
type ExtJob = (u64, Box<dyn Any + Send>);
type Deferred = Box<dyn FnOnce(&mut App)>;
/// Returns whether the action is still alive (its scope not disposed).
type RepeatingAction = Box<dyn FnMut(Box<dyn Any + Send>) -> bool>;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Per app (main thread): the queue ext actions post into and the waker of the flush task.
#[derive(Clone)]
struct Channel {
    queue: Arc<Mutex<Vec<ExtJob>>>,
    waker: mpsc::UnboundedSender<()>,
}

impl Channel {
    fn wake(&self) {
        let _ = self.waker.unbounded_send(());
    }
}

type ExtAction = Box<dyn FnOnce(Box<dyn Any + Send>)>;

struct MainThread {
    channel: RefCell<Option<Channel>>,
    deferred: RefCell<Vec<Deferred>>,
    repeating: RefCell<HashMap<u64, RepeatingAction>>,
    dirty: RefCell<HashSet<EntityId>>,
    ext_actions: RefCell<HashMap<u64, ExtAction>>,
    executors: RefCell<Option<(ForegroundExecutor, BackgroundExecutor)>>,
    cancelled_timers: RefCell<HashSet<u64>>,
}

thread_local! {
    static MAIN: MainThread = MainThread {
        channel: RefCell::default(),
        deferred: RefCell::default(),
        repeating: RefCell::default(),
        dirty: RefCell::default(),
        ext_actions: RefCell::default(),
        executors: RefCell::default(),
        cancelled_timers: RefCell::default(),
    };
}

fn channel() -> Option<Channel> {
    MAIN.with(|m| m.channel.borrow().clone())
}

fn wake() {
    if let Some(c) = channel() {
        c.wake();
    }
}

/// Install the bridge (once per app, on the main thread).
pub fn init(cx: &mut App) {
    let (tx, mut rx) = mpsc::unbounded::<()>();
    MAIN.with(|m| {
        *m.channel.borrow_mut() = Some(Channel {
            queue: Arc::default(),
            waker: tx,
        });
        *m.executors.borrow_mut() = Some((
            cx.foreground_executor().clone(),
            cx.background_executor().clone(),
        ));
    });
    cx.spawn(async move |cx| {
        while rx.next().await.is_some() {
            // coalesce wakes
            while rx.try_recv().is_ok() {}
            cx.update(flush);
        }
    })
    .detach();
}

/// Run pending ext actions, then notify every view whose tracked signals changed.
pub fn flush(cx: &mut App) {
    let Some(channel) = channel() else { return };
    loop {
        let jobs: Vec<ExtJob> = std::mem::take(&mut *channel.queue.lock().unwrap());
        if jobs.is_empty() {
            break;
        }
        for (id, data) in jobs {
            let action = MAIN.with(|m| m.ext_actions.borrow_mut().remove(&id));
            if let Some(action) = action {
                action(data);
                continue;
            }
            let repeating = MAIN.with(|m| m.repeating.borrow_mut().remove(&id));
            if let Some(mut action) = repeating
                && action(data)
            {
                MAIN.with(|m| {
                    m.repeating.borrow_mut().insert(id, action);
                });
            }
        }
    }
    // requests from code without an `App` (ViewId focus, menus, dialogs, ...)
    loop {
        let deferred: Vec<Deferred> =
            MAIN.with(|m| std::mem::take(&mut *m.deferred.borrow_mut()));
        if deferred.is_empty() {
            break;
        }
        for f in deferred {
            f(cx);
        }
    }
    let dirty: Vec<EntityId> = MAIN.with(|m| m.dirty.borrow_mut().drain().collect());
    for id in dirty {
        cx.notify(id);
    }
}

/// Re-render `entity_id` when any signal read inside [`ViewTracker::track`] changes.
pub struct ViewTracker {
    tracker: SignalTracker,
}

impl ViewTracker {
    pub fn new<V: 'static>(cx: &Context<V>) -> Self {
        Self::for_entity(cx.entity_id())
    }

    pub fn for_entity(id: EntityId) -> Self {
        Self {
            tracker: create_tracker(move || {
                MAIN.with(|m| m.dirty.borrow_mut().insert(id));
                wake();
            }),
        }
    }

    /// Read signals for this render. Previous dependencies are replaced.
    pub fn track<T: 'static>(&self, f: impl FnOnce() -> T) -> T {
        self.tracker.track(f)
    }
}

/// Floem `create_ext_action`: call the returned closure from any thread; `action` runs on the
/// main thread inside a child of `cx`, which is disposed afterwards.
pub fn create_ext_action<T: Send + 'static>(
    cx: Scope,
    action: impl FnOnce(T) + 'static,
) -> impl FnOnce(T) + Send + 'static {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let channel =
        channel().expect("reactive::init must run before create_ext_action");
    let child = cx.create_child();
    // Floem semantics: the action lives in a child of `cx`, so disposing `cx` (e.g. closing an
    // editor) cancels it. This signal is the liveness probe for that scope.
    let alive = child.create_rw_signal(());
    MAIN.with(|m| {
        m.ext_actions.borrow_mut().insert(
            id,
            Box::new(move |data: Box<dyn Any + Send>| {
                if alive.try_get_untracked().is_none() {
                    return; // scope disposed before the result arrived
                }
                if let Ok(data) = data.downcast::<T>() {
                    with_scope(child, || untrack(|| action(*data)));
                }
                child.dispose();
            }),
        )
    });
    move |data: T| {
        channel.queue.lock().unwrap().push((id, Box::new(data)));
        channel.wake();
    }
}

/// Run `f` with the `App` at the next flush (before the next frame). For Floem APIs that are
/// called without an app handle: `ViewId::request_focus`, `show_context_menu`, file dialogs.
pub(crate) fn defer(f: impl FnOnce(&mut App) + 'static) {
    MAIN.with(|m| m.deferred.borrow_mut().push(Box::new(f)));
    wake();
}

/// Like [`create_ext_action`] but the returned sender can be called any number of times; the
/// action runs on the main thread for each value until `cx` is disposed.
pub(crate) fn create_repeating_ext_action<T: Send + 'static>(
    cx: Scope,
    mut action: impl FnMut(T) + 'static,
) -> impl Fn(T) + Send + Clone + 'static {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let channel = channel().expect("floem::reactive::init must run first");
    let alive = cx.create_rw_signal(());
    MAIN.with(|m| {
        m.repeating.borrow_mut().insert(
            id,
            Box::new(move |data: Box<dyn Any + Send>| {
                if alive.try_get_untracked().is_none() {
                    return false;
                }
                if let Ok(data) = data.downcast::<T>() {
                    untrack(|| action(*data));
                }
                // the action itself may have disposed the scope
                alive.try_get_untracked().is_some()
            }),
        )
    });
    move |data: T| {
        channel.queue.lock().unwrap().push((id, Box::new(data)));
        channel.wake();
    }
}

/// Floem `TimerToken`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct TimerToken(u64);

impl TimerToken {
    pub const INVALID: TimerToken = TimerToken(0);

    pub fn cancel(self) {
        MAIN.with(|m| m.cancelled_timers.borrow_mut().insert(self.0));
    }
}

/// Floem `exec_after`: run `action` on the main thread after `duration` unless cancelled.
pub fn exec_after(
    duration: Duration,
    action: impl FnOnce(TimerToken) + 'static,
) -> TimerToken {
    let token = TimerToken(NEXT_ID.fetch_add(1, Ordering::Relaxed));
    let Some((fg, bg)) = MAIN.with(|m| m.executors.borrow().clone()) else {
        tracing::error!("exec_after before reactive::init");
        return TimerToken::INVALID;
    };
    let action = Cell::new(Some(action));
    fg.spawn(async move {
        bg.timer(duration).await;
        let cancelled =
            MAIN.with(|m| m.cancelled_timers.borrow_mut().remove(&token.0));
        if !cancelled && let Some(action) = action.take() {
            action(token);
        }
        // signals the action set are flushed by the bridge task
        wake();
    })
    .detach();
    token
}

/// Shared helper for tests and views: an `Rc` handle that keeps a scope alive.
pub struct OwnedScope(pub Scope, Rc<()>);

impl OwnedScope {
    pub fn new() -> Self {
        Self(Scope::new(), Rc::new(()))
    }
}

impl Default for OwnedScope {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for OwnedScope {
    fn drop(&mut self) {
        if Rc::strong_count(&self.1) == 1 {
            self.0.dispose();
        }
    }
}
