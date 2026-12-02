//! Offload to Tokio's blocking pool for the TaskStore's latency-significant filesystem work.
//!
//! `TaskStore` is a synchronous, write-through store: every `update`/`register_if_absent`
//! rewrites and fsyncs `task.json`, and `prune` removes a directory recursively. The runtime
//! calls these from async paths, so running them inline would occupy a Tokio worker thread
//! for the duration of disk I/O. These helpers hand the work to `spawn_blocking` while
//! keeping the exact same ownership and error behavior: the store is behind an `Arc`, the
//! closure result is returned unchanged, and a cancelled blocking task is reported as a local
//! failure rather than silently succeeding.
//!
//! `TaskStore::open` (the one-time recovery scan) is also disk-heavy, but in the production
//! `run` command it executes in [`WorkerRuntime::new`](super::WorkerRuntime::new) **before**
//! the Tokio runtime is built (`main::run` constructs the runtime, then `block_on`), so it
//! never occupies a Tokio worker thread and needs no offload here.
//!
//! Small synchronous metadata reads (`get`, `load_all`, `occupied_slots`, `settled`) stay
//! inline: they touch only the in-memory index under an `RwLock` and never perform disk I/O,
//! so moving them off-thread would add scheduling latency for nothing.

use std::sync::Arc;

use myrlet_protocol::TaskId;
use myrlet_worker::{LocalTaskRecord, StoreError, TaskStore};

/// A blocking operation that could not be completed.
#[derive(Debug, thiserror::Error)]
pub(super) enum BlockingError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("blocking Task store task failed: {0}")]
    Join(String),
}

/// Run one store mutation on the blocking pool.
pub(super) async fn run_store<T, F>(store: Arc<TaskStore>, work: F) -> Result<T, BlockingError>
where
    F: FnOnce(&TaskStore) -> Result<T, StoreError> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(move || work(&store))
        .await
        .map_err(|error| BlockingError::Join(error.to_string()))?
        .map_err(BlockingError::Store)
}

/// Read-modify-write one record **disk-first**, off the async worker threads.
pub(super) async fn update_record<F>(
    store: Arc<TaskStore>,
    task_id: TaskId,
    mutate: F,
) -> Result<Option<LocalTaskRecord>, BlockingError>
where
    F: FnOnce(&mut LocalTaskRecord) + Send + 'static,
{
    run_store(store, move |store| store.update(&task_id, mutate)).await
}

/// Durably register one record off the async worker threads.
pub(super) async fn register_record(
    store: Arc<TaskStore>,
    record: LocalTaskRecord,
) -> Result<bool, BlockingError> {
    run_store(store, move |store| store.register_if_absent(record)).await
}

/// Verify and, when absent, create one canonical Task directory off the async worker threads.
pub(super) async fn prepare_task_dir(
    store: Arc<TaskStore>,
    task_id: TaskId,
) -> Result<std::path::PathBuf, BlockingError> {
    run_store(store, move |store| store.task_dir(&task_id)).await
}

/// Remove one settled Task directory (recursively) off the async worker threads.
pub(super) async fn prune_record(
    store: Arc<TaskStore>,
    task_id: TaskId,
) -> Result<bool, BlockingError> {
    run_store(store, move |store| store.prune(&task_id)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use myrlet_protocol::inventory::ExecutorKind;
    use myrlet_protocol::{SlotId, TaskId};
    use tokio::sync::oneshot;

    /// On a current-thread runtime, a store closure that waits for the async side can only be
    /// reached if it runs **off** the runtime thread. If it ran inline the runtime could not
    /// drive the async future that releases it, so this proves the store work is offloaded
    /// without any timing-dependent sleep.
    #[tokio::test(flavor = "current_thread")]
    async fn store_work_runs_off_the_async_runtime_thread() {
        let directory = tempfile::tempdir().expect("temp dir");
        let worker = directory.path().join("worker");
        myrlet_protocol::paths::ensure_private_dir(&worker).expect("worker dir");
        let tasks = worker.join("tasks");
        myrlet_protocol::paths::ensure_private_dir(&tasks).expect("tasks dir");
        let store = Arc::new(TaskStore::open(tasks.clone()).expect("store"));
        let task_id = TaskId::new("task_offload");
        // The record's `taskDir` must be the canonical `worker/tasks/<taskId>` directory; the store
        // rejects a path outside that root.
        let dir = tasks.join(task_id.as_str());
        myrlet_protocol::paths::ensure_private_dir(&dir).expect("task dir");
        store
            .register_if_absent(myrlet_worker::LocalTaskRecord::new(
                task_id.clone(),
                SlotId::new("slot-1"),
                ExecutorKind::Process,
                dir,
            ))
            .expect("register");

        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let mut work = std::pin::pin!(update_record(
            Arc::clone(&store),
            task_id.clone(),
            move |record| {
                let _ = started_tx.send(());
                // Blocks until the async side, which can only run on the runtime thread,
                // releases it.
                let _ = release_rx.blocking_recv();
                record.mark_finish_pending();
            },
        ));
        tokio::select! {
            result = started_rx => assert!(result.is_ok(), "the closure started on the blocking pool"),
            _ = &mut work => panic!("store work finished before the async side ran"),
        }
        release_tx.send(()).expect("release the store closure");
        work.await.expect("store update");

        assert!(
            store
                .get(&task_id)
                .is_some_and(|record| record.finish_pending()),
            "the offloaded mutation was persisted"
        );
    }
}
