//! Floem `ViewId` for data code (decision D22).
//!
//! In Floem a `ViewId` names a view in the view tree; Lapce's data layer keeps them in signals and
//! asks for focus, repaint or layout. Here a `ViewId` is an id that a GPUI view *binds* to its
//! entity (and focus handle). Requests are deferred to the bridge flush, which has the `App`.

use std::{
    cell::RefCell,
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

use gpui::{AnyWindowHandle, App, EntityId, FocusHandle};

use crate::bridge::defer;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViewId(u64);

#[derive(Clone)]
struct Binding {
    entity: EntityId,
    focus: Option<(AnyWindowHandle, FocusHandle)>,
}

thread_local! {
    static BINDINGS: RefCell<HashMap<ViewId, Binding>> = RefCell::default();
}

impl Default for ViewId {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewId {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub fn to_raw(self) -> u64 {
        self.0
    }

    /// GPUI side: the view rendering this id (and, if focusable, its focus handle and window).
    pub fn bind(
        self,
        entity: EntityId,
        focus: Option<(AnyWindowHandle, FocusHandle)>,
    ) {
        BINDINGS.with(|b| b.borrow_mut().insert(self, Binding { entity, focus }));
    }

    pub fn unbind(self) {
        BINDINGS.with(|b| b.borrow_mut().remove(&self));
    }

    fn binding(self) -> Option<Binding> {
        BINDINGS.with(|b| b.borrow().get(&self).cloned())
    }

    pub fn request_paint(&self) {
        let id = *self;
        defer(move |cx| {
            if let Some(b) = id.binding() {
                cx.notify(b.entity);
            }
        });
    }

    /// GPUI lays out every frame; a layout request is a repaint request.
    pub fn request_layout(&self) {
        self.request_paint();
    }

    pub fn request_focus(&self) {
        let id = *self;
        defer(move |cx: &mut App| {
            if let Some(Binding {
                focus: Some((window, handle)),
                ..
            }) = id.binding()
            {
                let _ = window.update(cx, |_, window, cx| window.focus(&handle, cx));
            }
        });
    }

    /// Floem "active" = receives pointer events while dragging; GPUI views capture the pointer
    /// themselves, so this is a focus request like Floem's common use.
    pub fn request_active(&self) {
        self.request_focus();
    }

    /// Floem's inspector. GPUI has its own (`gpui` inspector feature); no-op until polish (10.5).
    pub fn inspect(&self) {}
}
