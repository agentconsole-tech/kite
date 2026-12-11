//! Floem `ext_event`.

use floem_reactive::{ReadSignal, Scope, SignalUpdate};
use std::sync::mpsc::Receiver;

pub use crate::bridge::create_ext_action;
use crate::bridge::create_repeating_ext_action;

/// Floem `create_signal_from_channel`: every value received on `rx` (from any thread) is set on
/// the returned signal, in order, on the main thread. The scope is disposed when the channel
/// closes, like Floem.
pub fn create_signal_from_channel<T: Send + 'static>(
    rx: Receiver<T>,
) -> ReadSignal<Option<T>> {
    let cx = Scope::new();
    let (read, write) = cx.create_signal(None);
    let send =
        create_repeating_ext_action(cx, move |value: T| write.set(Some(value)));
    let closed = create_ext_action(cx, move |_: ()| cx.dispose());
    std::thread::spawn(move || {
        while let Ok(event) = rx.recv() {
            send(event);
        }
        closed(());
    });
    read
}
