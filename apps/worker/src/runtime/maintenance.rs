//! Local Task-directory cleanup driven by the Hub's archive stamp.
//!
//! A directory is removed only when the Hub marked its Task Archived at least the fixed
//! cleanup period ago and every existing safety condition still holds: the Finish (or cancel
//! answer) is acknowledged, no Progress intent or Result revision is outstanding, the
//! Activity queue is drained, any required Harness stdout archive is confirmed, and the Task
//! is still recorded locally. The Worker never starts its own archive clock and never falls
//! back to its local terminal time, so a missing Hub stamp always defers cleanup.
//!
//! The archive stamp is learned through the existing Worker-scoped Task read. When the Worker
//! was offline while the Hub archived the Task, the next maintenance sweep after reconnecting
//! reads the authoritative timestamp and persists it, so cleanup also survives a restart.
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

/// Maintenance tick: a scan never competes with reporting for the same Task.
pub(super) const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60);

impl RuntimeCore {
    /// Periodically learn archive stamps and clean up expired Task directories.
    pub(super) async fn run_maintenance(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(MAINTENANCE_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if self.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            self.sync_archived_state().await;
            self.prune_settled().await;
        }
    }

    /// Read the Hub's archive stamp for settled Tasks that have not learned it yet.
    ///
    /// A Task is probed only once its local terminal stamp is old enough that the Hub can
    /// have archived it, which bounds the read to the relevant retention window. The probe
    /// gate never decides cleanup; `prune_settled` uses only the persisted Hub stamp.
    async fn sync_archived_state(&self) {
        let now_ms = crate::now_ms();
        for record in self.store.load_all() {
            if !record.settled() || !record.archive_settled() || !record.archive_probe_due(now_ms) {
                continue;
            }
            match self.reporter.get_task(&record.task_id).await {
                Ok(Some(task)) => {
                    let Some(archived_at_ms) = task.archived_at_ms else {
                        continue;
                    };
                    if let Err(error) = blocking::update_record(
                        Arc::clone(&self.store),
                        record.task_id.clone(),
                        move |record| record.archived_at_ms = Some(archived_at_ms),
                    )
                    .await
                    {
                        tracing::warn!(
                            task = %record.task_id,
                            %error,
                            "Hub archive stamp was not saved"
                        );
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::debug!(
                        task = %record.task_id,
                        %error,
                        "Hub archive stamp is not available yet; cleanup stays deferred"
                    );
                }
            }
        }
    }

    /// Drop every Task the Hub archived long enough ago whose handling is fully settled.
    async fn prune_settled(&self) {
        let now_ms = crate::now_ms();
        for record in self.store.load_all() {
            if !record.cleanup_due(now_ms) {
                continue;
            }
            if !self.fully_settled(&record).await {
                continue;
            }
            let pruned = self.prune_task(&record.task_id, now_ms).await;
            if pruned {
                tracing::info!(task = %record.task_id, "pruned an archived Task directory");
            }
        }
    }

    /// Prune one Task under its own reconciliation lock, so cleanup cannot race reporting.
    async fn prune_task(&self, task_id: &TaskId, now_ms: i64) -> bool {
        let Some(entry) = self.registry.get(task_id) else {
            // No in-memory entry: nothing this process is reporting, but the durable record
            // must still satisfy every cleanup condition before it can go.
            let settled = self.store.get(task_id).is_some_and(|record| {
                record.cleanup_due(now_ms) && record.settled() && record.archive_settled()
            });
            return settled && self.prune_store_record(task_id).await;
        };
        let _guard = entry.reconcile.lock().await;
        // Re-check every condition under the lock: a reconciliation that finished in the
        // meantime may have left a new owed fact, and a running execution must never have its
        // directory pulled out from under it.
        let Some(record) = self.store.get(task_id) else {
            return false;
        };
        if !record.cleanup_due(now_ms)
            || !record.settled()
            || !record.archive_settled()
            || !entry.has_no_pending_work()
        {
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
        if !record.settled() || !record.archive_settled() {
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
