//! Spike S11: Floem's reactive runtime as the model layer under GPUI views (decision D21).
//!
//! Questions answered here, on GPUI's real scheduler:
//! 1. A view re-renders when (and only when) a signal it read changes, cached or not.
//! 2. Signals set while *another* entity is being updated still reach the right view.
//! 3. Untracked reads (`get_untracked`) never cause renders.
//! 4. `create_ext_action` delivers from a background thread on the main thread, in a child scope
//!    that is disposed afterwards.
//! 5. `exec_after` fires after its delay; `cancel` stops it.
//! 6. Dependencies are re-tracked every render (a branch that stops reading a signal stops
//!    reacting to it).
//! 7. Overhead of tracking many signals per render.

use std::{cell::Cell, rc::Rc, time::Duration};

use floem_gpui::{
    action::exec_after,
    ext_event::create_ext_action,
    reactive::{self, RwSignal, Scope, SignalGet, SignalUpdate, ViewTracker},
};
use gpui::{
    AppContext, Context, Entity, IntoElement, Render, StyleRefinement,
    TestAppContext, Window, div, prelude::*,
};

struct Reader {
    signal: RwSignal<u32>,
    other: Option<RwSignal<u32>>,
    read_other: RwSignal<bool>,
    tracker: ViewTracker,
    renders: Rc<Cell<u32>>,
    seen: u32,
}

impl Render for Reader {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        let (signal, other, read_other) = (self.signal, self.other, self.read_other);
        self.seen = self.tracker.track(move || {
            let mut v = signal.get();
            if read_other.get() {
                v += other.map_or(0, |o| o.get());
            }
            v
        });
        div().child(format!("{}", self.seen))
    }
}

struct Root {
    a: Entity<Reader>,
    b: Entity<Reader>,
    cached: bool,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (a, b) = (self.a.clone(), self.b.clone());
        if self.cached {
            div()
                .child(a.cached(StyleRefinement::default()))
                .child(b.cached(StyleRefinement::default()))
        } else {
            div().child(a).child(b)
        }
    }
}

struct Setup {
    scope: Scope,
    sa: RwSignal<u32>,
    sb: RwSignal<u32>,
    read_other: RwSignal<bool>,
    a: Entity<Reader>,
    renders_a: Rc<Cell<u32>>,
    renders_b: Rc<Cell<u32>>,
}

fn setup(
    cx: &mut TestAppContext,
    cached: bool,
) -> (Setup, &mut gpui::VisualTestContext) {
    cx.update(reactive::init);
    let scope = Scope::new();
    let sa = scope.create_rw_signal(0u32);
    let sb = scope.create_rw_signal(0u32);
    let read_other = scope.create_rw_signal(false);
    let (renders_a, renders_b) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (ra, rb) = (renders_a.clone(), renders_b.clone());
    let slot = Rc::new(Cell::new(None));
    let slot2 = slot.clone();
    let (_root, vcx) = cx.add_window_view(move |_, cx| {
        let a = cx.new(|cx| Reader {
            signal: sa,
            other: Some(sb),
            read_other,
            tracker: ViewTracker::new(cx),
            renders: ra,
            seen: 0,
        });
        let b = cx.new(|cx| Reader {
            signal: sb,
            other: None,
            read_other: scope.create_rw_signal(false),
            tracker: ViewTracker::new(cx),
            renders: rb,
            seen: 0,
        });
        slot2.set(Some(a.clone()));
        Root { a, b, cached }
    });
    vcx.run_until_parked();
    let a = slot.take().unwrap();
    (
        Setup {
            scope,
            sa,
            sb,
            read_other,
            a,
            renders_a,
            renders_b,
        },
        vcx,
    )
}

#[gpui::test]
fn only_views_that_read_a_signal_rerender_cached(cx: &mut TestAppContext) {
    rerender(cx, true);
}

#[gpui::test]
fn only_views_that_read_a_signal_rerender_uncached(cx: &mut TestAppContext) {
    rerender(cx, false);
}

fn rerender(cx: &mut TestAppContext, cached: bool) {
    {
        let (s, vcx) = setup(cx, cached);
        let (a0, b0) = (s.renders_a.get(), s.renders_b.get());
        s.sa.set(1);
        vcx.run_until_parked();
        assert_eq!(vcx.update(|_, cx| s.a.read(cx).seen), 1, "cached={cached}");
        if cached {
            assert_eq!(s.renders_a.get(), a0 + 1, "A re-rendered once");
            assert_eq!(s.renders_b.get(), b0, "B (reads sb only) did not re-render");
        }
        // batch of changes → one render
        let a1 = s.renders_a.get();
        reactive::batch(|| {
            s.sa.set(2);
            s.sa.set(3);
        });
        s.sa.update(|v| *v += 1);
        vcx.run_until_parked();
        assert_eq!(vcx.update(|_, cx| s.a.read(cx).seen), 4);
        if cached {
            assert_eq!(s.renders_a.get(), a1 + 1, "coalesced into one render");
        }
        // untracked read/write that doesn't change what A read: no render
        let a2 = s.renders_a.get();
        let _ = s.sa.get_untracked();
        vcx.run_until_parked();
        assert_eq!(s.renders_a.get(), a2);
        s.scope.dispose();
    }
}

#[gpui::test]
fn dependencies_are_retracked_each_render(cx: &mut TestAppContext) {
    let (s, vcx) = setup(cx, true);
    // A doesn't read sb yet
    let a0 = s.renders_a.get();
    s.sb.set(10);
    vcx.run_until_parked();
    assert_eq!(s.renders_a.get(), a0, "sb not read by A");
    // start reading sb
    s.read_other.set(true);
    vcx.run_until_parked();
    assert_eq!(vcx.update(|_, cx| s.a.read(cx).seen), 10);
    s.sb.set(20);
    vcx.run_until_parked();
    assert_eq!(
        vcx.update(|_, cx| s.a.read(cx).seen),
        20,
        "now reacts to sb"
    );
    // stop reading sb again
    s.read_other.set(false);
    vcx.run_until_parked();
    let a1 = s.renders_a.get();
    s.sb.set(30);
    vcx.run_until_parked();
    assert_eq!(s.renders_a.get(), a1, "dropped dependency");
}

#[gpui::test]
fn signals_set_inside_another_entity_update_reach_the_view(cx: &mut TestAppContext) {
    let (s, vcx) = setup(cx, true);
    let other = vcx.new(|_| 0u32);
    let sa = s.sa;
    vcx.update(|_, cx| {
        other.update(cx, |n, cx| {
            *n += 1;
            sa.set(7); // the tracker fires here, with `other` mid-update
            cx.notify();
        })
    });
    vcx.run_until_parked();
    assert_eq!(vcx.update(|_, cx| s.a.read(cx).seen), 7);
}

#[gpui::test]
fn ext_action_runs_on_main_thread_in_a_disposed_child_scope(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (s, vcx) = setup(cx, true);
    let main = std::thread::current().id();
    let ran_on = Rc::new(Cell::new(None));
    let r = ran_on.clone();
    let sa = s.sa;
    let send = create_ext_action(s.scope, move |v: u32| {
        r.set(Some(std::thread::current().id()));
        sa.set(v);
    });
    std::thread::spawn(move || send(42)).join().unwrap();
    let start = std::time::Instant::now();
    while vcx.update(|_, cx| s.a.read(cx).seen) != 42
        && start.elapsed() < Duration::from_secs(5)
    {
        vcx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(vcx.update(|_, cx| s.a.read(cx).seen), 42);
    assert_eq!(ran_on.get(), Some(main), "action ran on the main thread");
}

#[gpui::test]
fn ext_action_after_scope_dispose_is_dropped(cx: &mut TestAppContext) {
    let (s, vcx) = setup(cx, true);
    let child = s.scope.create_child();
    let ran = Rc::new(Cell::new(false));
    let r = ran.clone();
    let send = create_ext_action(child, move |_: ()| r.set(true));
    child.dispose();
    send(());
    vcx.run_until_parked();
    // Floem: the action's effect lives in a child of the scope; disposing the scope first (an
    // editor closed while its LSP request is in flight) means the action never runs.
    assert!(!ran.get(), "action ran after its scope was disposed");
}

#[gpui::test]
fn exec_after_fires_and_cancel_stops_it(cx: &mut TestAppContext) {
    let (s, vcx) = setup(cx, true);
    let sa = s.sa;
    let _t = exec_after(Duration::from_millis(500), move |_| sa.set(5));
    let cancelled = exec_after(Duration::from_millis(500), move |_| sa.set(99));
    cancelled.cancel();
    vcx.run_until_parked();
    assert_eq!(vcx.update(|_, cx| s.a.read(cx).seen), 0, "not yet");
    vcx.executor().advance_clock(Duration::from_millis(600));
    vcx.run_until_parked();
    assert_eq!(vcx.update(|_, cx| s.a.read(cx).seen), 5);
}

#[gpui::test]
fn tracking_overhead(cx: &mut TestAppContext) {
    cx.update(reactive::init);
    let scope = Scope::new();
    let signals: Vec<RwSignal<u32>> =
        (0..2000).map(|i| scope.create_rw_signal(i)).collect();
    let tracker = cx.update(|_| ViewTracker::for_entity(gpui::EntityId::from(1u64)));
    let start = std::time::Instant::now();
    let n = 200;
    for _ in 0..n {
        let sigs = signals.clone();
        tracker.track(move || sigs.iter().map(|s| s.get() as u64).sum::<u64>());
    }
    let per = start.elapsed() / n;
    println!("track 2000 signal reads per render: {per:?}");
    assert!(per < Duration::from_millis(4), "{per:?}");
}

#[gpui::test]
fn signal_from_channel_delivers_every_value_in_order(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(reactive::init);
    let (tx, rx) = std::sync::mpsc::channel::<u32>();
    let sig = cx.update(|_| floem_gpui::ext_event::create_signal_from_channel(rx));
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let s2 = seen.clone();
    let scope = Scope::new();
    scope.create_effect(move |_| {
        if let Some(v) = sig.get() {
            s2.borrow_mut().push(v);
        }
    });
    std::thread::spawn(move || {
        for i in 1..=5 {
            tx.send(i).unwrap();
        }
    });
    let start = std::time::Instant::now();
    while seen.borrow().len() < 5 && start.elapsed() < Duration::from_secs(5) {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(*seen.borrow(), vec![1, 2, 3, 4, 5]);
}

#[gpui::test]
fn view_id_requests_reach_the_bound_view(cx: &mut TestAppContext) {
    let (s, vcx) = setup(cx, true);
    let id = floem_gpui::ViewId::new();
    let a = s.a.clone();
    vcx.update(|_, cx| id.bind(a.entity_id(), None));
    let before = s.renders_a.get();
    id.request_paint();
    vcx.run_until_parked();
    assert_eq!(
        s.renders_a.get(),
        before + 1,
        "request_paint re-rendered the bound view"
    );
}
