//! Local retention: prune per-Task directories whose handling has fully settled.
//!
//! A directory is removed only after every report converged and the Task has stayed
//! settled for the retention period: the Finish (or cancel answer) is acknowledged, no
//! Progress intent or Result revision is outstanding, the Activity queue is drained, and
//! the Task is still recorded locally. A running, recovering, unacknowledged, or
//! still-reporting Task is therefore never pruned.
//!
//! Cleanup cannot race reporting: prune removes a Task only while holding that Task's own
//! reconciliation lock, and it re-checks the store under that lock. A reconciliation that
//! already holds the lock finishes its Result/Activity/Finish work first; one that has not
//! started resolves the store record after the lock and finds it gone.

use std::sync::Arc;
use std::time::Duration;

use myrlet_protocol::TaskId;
use myrlet_worker::LocalTaskRecord;

use super::blocking;
use super::RuntimeCore;

/// How long a settled Task directory is retained before pruning.
pub(super) const LOCAL_RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
/// Maintenance tick: a scan never competes with reporting for the same Task.
pub(super) const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60);

impl RuntimeCore {
    /// Periodically prune settled Task directories until the runtime ends.
    pub(super) async fn run_maintenance(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(MAINTENANCE_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if self.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            self.prune_settled().await;
        }
    }

    /// Drop every Task whose handling settled more than the retention period ago.
    pub(super) async fn prune_settled(&self) {
        let cutoff =
            crate::now_ms() - i64::try_from(LOCAL_RETENTION.as_millis()).unwrap_or(i64::MAX);
        for record in self.store.load_all() {
            let Some(terminal_at_ms) = record.terminal_at_ms else {
                continue;
            };
            if terminal_at_ms > cutoff {
                continue;
            }
            if !self.fully_settled(&record).await {
                continue;
            }
            let pruned = self.prune_task(&record.task_id).await;
            if pruned {
                tracing::info!(task = %record.task_id, "pruned a settled Task directory");
            }
        }
    }

    /// Prune one Task under its own reconciliation lock, so cleanup cannot race reporting.
    async fn prune_task(&self, task_id: &TaskId) -> bool {
        let Some(entry) = self.registry.get(task_id) else {
            // No in-memory entry: nothing this process is reporting, but the store record
            // must still be terminal before it can go.
            return self.prune_store_record(task_id).await;
        };
        let _guard = entry.reconcile.lock().await;
        // Re-check under the lock: a reconciliation that finished in the meantime may have
        // left a new owed fact, and a running execution must never have its directory pulled
        // out from under it.
        let Some(record) = self.store.get(task_id) else {
            return false;
        };
        if !settled(&record) || !entry.has_no_pending_work() {
            return false;
        }
        let removed = self.prune_store_record(task_id).await;
        if removed {
            self.registry.remove_if_same(task_id, &entry);
        }
        removed
    }

    async fn prune_store_record(&self, task_id: &TaskId) -> bool {
        match blocking::prune_record(Arc::clone(&self.store), task_id.clone()).await {
            Ok(true) => true,
            Ok(false) => false,
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "settled Task directory could not be pruned");
                false
            }
        }
    }

    /// Whether a Task has nothing left to report or reconcile, so its directory is idle.
    async fn fully_settled(&self, record: &LocalTaskRecord) -> bool {
        if !settled(record) {
            return false;
        }
        match self.registry.get(&record.task_id) {
            Some(entry) => entry.has_no_pending_work(),
            // A Task this process holds no entry for has no start stamp or Activity upload
            // of its own; its durable record alone decides.
            None => true,
        }
    }
}

/// The durable half of settlement: Finish acknowledged and no Progress intent, reconciliation
/// debt, Result revision, or unacked cancel outstanding.
fn settled(record: &LocalTaskRecord) -> bool {
    record.settled()
}
