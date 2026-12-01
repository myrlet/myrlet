//! Local retention: prune per-Task directories whose handling has fully settled.
//!
//! A directory is removed only after every report converged and the Task has stayed
//! settled for the retention period: the Finish (or cancel answer) is acknowledged, no
//! Progress intent or Result revision is outstanding, the Activity queue is drained, and
//! the Task is still recorded locally. A running, recovering, unacknowledged, or
//! still-reporting Task is therefore never pruned.

use std::sync::Arc;
use std::time::Duration;

use myrlet_protocol::TaskId;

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
            self.prune_settled();
        }
    }

    /// Drop every Task whose handling settled more than the retention period ago.
    pub(super) fn prune_settled(&self) {
        let cutoff =
            crate::now_ms() - i64::try_from(LOCAL_RETENTION.as_millis()).unwrap_or(i64::MAX);
        for record in self.store.load_all() {
            let Some(terminal_at_ms) = record.terminal_at_ms else {
                continue;
            };
            if terminal_at_ms > cutoff || !self.fully_settled(&record.task_id) {
                continue;
            }
            match self.store.prune(&record.task_id) {
                Ok(true) => {
                    self.forget_runtime_state(&record.task_id);
                    tracing::info!(task = %record.task_id, "pruned a settled Task directory");
                }
                Ok(false) => {}
                Err(error) => tracing::warn!(
                    task = %record.task_id,
                    %error,
                    "settled Task directory could not be pruned"
                ),
            }
        }
    }

    /// Whether a Task has nothing left to report or reconcile, so its directory is idle.
    fn fully_settled(&self, task_id: &TaskId) -> bool {
        if !self.store.settled(task_id) {
            return false;
        }
        !self
            .started_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(task_id)
            && self.activity_drained(task_id)
    }

    /// Whether this process holds no pending Activity upload for the Task.
    ///
    /// A Task with no in-memory tracker has nothing uploaded by this process; a restarted
    /// Worker rebuilds one only for Tasks that are not yet `finish_acked`.
    fn activity_drained(&self, task_id: &TaskId) -> bool {
        self.activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(task_id)
            .is_none_or(super::activity::ActivityTracker::is_drained)
    }

    /// Release in-memory state for a pruned Task so it cannot be reconciled again.
    fn forget_runtime_state(&self, task_id: &TaskId) {
        self.activity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(task_id);
        self.started_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(task_id);
        self.release_adapter(task_id);
        self.reconciliation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(task_id);
    }
}
