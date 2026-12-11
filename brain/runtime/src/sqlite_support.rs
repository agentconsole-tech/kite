//! `run_blocking` was duplicated verbatim in `store.rs` and
//! `scheduled_task_store.rs`, each with a comment saying it's "worth
//! factoring out if a third one ever shows up" — `scheduled_task_run_store`
//! (Phase 15 Scheduler run-history log) is that third one, so this module
//! is that factoring, not new behavior.

/// Flattens the two layers of "this could fail" a `rusqlite` call wrapped
/// in `spawn_blocking` has — the blocking task panicking/being dropped, vs.
/// the actual query failing — into one `anyhow::Result`. Every SQLite store
/// in this crate is synchronous (`rusqlite`) wrapped to look async, so every
/// method on every store hops onto a blocking thread via this.
pub(crate) async fn run_blocking<T, F>(f: F) -> anyhow::Result<T>
where
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f).await?
}
