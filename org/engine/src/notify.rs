//! Delivers Board notifications (`doc/TOASTS.md`,
//! `ui/src/context/LiveUpdatesProvider.tsx`; feature `inbox-search/toasts`):
//! reads new Ledger entries, applies `org_core::notify` and hands the survivors
//! to the sink. The app turns them into `org:notification` events.
//!
//! Runs after every engine event and on every tick. The cursor lock makes one
//! pass at a time, so each entry is considered exactly once. The cursor is
//! saved (`notify_cursor`, v50), so a restart continues where it stopped and
//! actions taken while Kite was closed still notify, at most
//! `org_store::notify::NOTIFY_CATCH_UP` entries back.

use std::sync::Mutex;

use org_core::notify::{coalesce, Throttle};

use crate::Engine;

/// Where the Ledger has been read up to, and what was said recently.
#[derive(Debug, Default)]
pub(crate) struct Notifier {
    state: Mutex<(i64, Throttle)>,
}

impl Notifier {
    pub(crate) fn starting_at(seq: i64) -> Self {
        Notifier {
            state: Mutex::new((seq, Throttle::default())),
        }
    }
}

impl Engine {
    /// Send notifications for Ledger entries not yet considered. A failed read
    /// keeps the cursor, so the entries are looked at again on the next pass.
    pub fn flush_notifications(&self) {
        let mut state = self
            .notifier
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let (cursor, throttle) = &mut *state;
        loop {
            let (batch, next) = match self.store.notifications_after(*cursor) {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(target: "kite::org", "couldn't read notifications: {e}");
                    return;
                }
            };
            if next == *cursor {
                return;
            }
            *cursor = next;
            if let Err(e) = self.store.save_notify_cursor(next) {
                tracing::warn!(target: "kite::org", "couldn't save the notification cursor: {e}");
            }
            let now = chrono::Utc::now();
            for n in coalesce(batch) {
                if throttle.allow(&n, now) {
                    self.sink.notify(&n);
                }
            }
        }
    }
}
