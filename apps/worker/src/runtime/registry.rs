//! One registry for the Tasks this process is actively handling.
//!
//! Each entry holds incremental Activity, a per-Task reconciliation lock for
//! Progress/Result/lifecycle/activity work, and a separate Deliverable-upload lock. The
//! entries map is only a directory: it is locked for the time it takes to hand out or remove
//! one `Arc`, never while a Task reports. Unrelated Tasks therefore never serialize on one
//! global mutex, and a slow Deliverable upload never holds the reconciliation lock.
//!
//! Insert/lookup order keeps cleanup from racing reporting: every reconciliation of a Task
//! first resolves this Task's entry (creating it on first use) and takes that Task's own lock,
//! and only then reads the store record; prune takes the same lock, re-checks the store and
//! the entry's held facts, and removes both. A reconciliation that already holds the lock
//! finishes its Result/Activity/Finish work before prune can proceed, and one that starts
//! after prune finds no store record and does nothing.
//!
//! Live control (`control.rs`) uses a **separate** per-Task lock, so a slow native control
//! confirmation never holds the lock cancellation and reconciliation need.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use execution::{ExecutorAdapter, RoundBoundaryStore};
use protocol::TaskId;

use super::activity::ActivityTracker;

/// Everything this process holds for one Task.
pub(super) struct TaskEntry {
    pub(super) task_id: TaskId,
    /// Incremental Activity state, present only for a Harness Executor.
    activity: Mutex<Option<ActivityTracker>>,
    /// One-way immutable Round boundaries published by the serialized driver.
    activity_boundaries: Arc<RoundBoundaryStore>,
    /// Oversized evidence is retained locally and never recompressed by this process.
    pub(super) archive_blocked: AtomicBool,
    /// The one independent async lock serializing all reconciliation of this Task.
    pub(super) reconcile: Arc<tokio::sync::Mutex<()>>,
    /// Serializes slow Artifact/Link uploads separately from Finish/Progress reconciliation.
    pub(super) deliverables: Arc<tokio::sync::Mutex<()>>,
    /// Held while the registered Task is being launched (`admission.rs`), so cancellation
    /// waits for the execution it must cancel.
    pub(super) admission: Arc<tokio::sync::Mutex<()>>,
    /// Serializes live append acceptance for this Task; never taken by cancellation or
    /// reconciliation.
    pub(super) control: tokio::sync::Mutex<()>,
    /// The adapter instance bound to this Task for control, cancel, and live-control
    /// reporting. Held even if a reload replaces the configured adapter for new claims.
    adapter: Mutex<Option<Arc<dyn ExecutorAdapter>>>,
    /// The native control channel is gone (the execution was re-adopted after a restart).
    control_lost: AtomicBool,
    /// A live driver still owns this execution's native observations and has not yet
    /// checkpointed its final lifecycle transition.
    driver_running: AtomicBool,
    /// This process's managed Runner owns the spawned execution's authoritative exit event.
    runner_managed: AtomicBool,
    /// Wakes finalization that must not overtake the driver's last checkpoint.
    driver_done: tokio::sync::Notify,
}

impl TaskEntry {
    fn new(task_id: TaskId) -> Self {
        Self {
            task_id,
            activity: Mutex::new(None),
            activity_boundaries: Arc::new(RoundBoundaryStore::new()),
            archive_blocked: AtomicBool::new(false),
            reconcile: Arc::default(),
            deliverables: Arc::default(),
            admission: Arc::default(),
            control: tokio::sync::Mutex::new(()),
            adapter: Mutex::new(None),
            control_lost: AtomicBool::new(false),
            driver_running: AtomicBool::new(false),
            runner_managed: AtomicBool::new(false),
            driver_done: tokio::sync::Notify::new(),
        }
    }

    /// The serialized driver now owns this execution's native observations.
    pub(super) fn driver_started(&self) {
        self.driver_running.store(true, Ordering::SeqCst);
    }

    /// This process's managed Runner owns the execution's authoritative exit callback.
    ///
    /// Set before a spawned execution reference becomes durable, so the Slot probe can never
    /// observe the identity while Runner ownership is still unrecorded.
    pub(super) fn set_runner_managed(&self) {
        self.runner_managed.store(true, Ordering::SeqCst);
    }

    /// Give up Runner ownership when submission failed without handing the execution's exit
    /// callback to the managed Runner, so the Slot probe can still reconcile the group.
    pub(super) fn clear_runner_managed(&self) {
        self.runner_managed.store(false, Ordering::SeqCst);
    }

    /// Whether the Slot probe must defer to the managed Runner exit callback.
    pub(super) fn runner_managed(&self) -> bool {
        self.runner_managed.load(Ordering::SeqCst)
    }

    /// The driver has emitted its last lifecycle transition and will emit none after it.
    pub(super) fn driver_finished(&self) {
        self.driver_running.store(false, Ordering::SeqCst);
        self.driver_done.notify_waiters();
    }

    /// Wait (bounded) until the live driver, if any, has finished checkpointing.
    ///
    /// Finalization must not read the durable record before the driver's last observed
    /// transition is there, or it could settle a Round the driver was about to settle itself.
    /// Recovery and non-interactive executions have no driver and return immediately.
    pub(super) async fn await_driver_finished(&self, bound: std::time::Duration) {
        if !self.driver_running.load(Ordering::SeqCst) {
            return;
        }
        let notified = self.driver_done.notified();
        // Re-check after registering: the driver may have finished between the first check
        // and `notified()`.
        if !self.driver_running.load(Ordering::SeqCst) {
            return;
        }
        let _ = tokio::time::timeout(bound, notified).await;
    }

    /// The adapter instance that owns this Task's execution. Keeping it on the entry
    /// preserves live sessions and cancellation after a configuration reload changes or
    /// removes the Executor definition for future claims.
    pub(super) fn adapter(&self) -> Option<Arc<dyn ExecutorAdapter>> {
        self.adapter
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Bind this Task to the adapter instance that admitted or recovered it.
    pub(super) fn set_adapter(&self, adapter: Arc<dyn ExecutorAdapter>) {
        *self.adapter.lock().unwrap_or_else(PoisonError::into_inner) = Some(adapter);
    }

    /// The Task this entry belongs to.
    pub(super) fn task_id(&self) -> TaskId {
        self.task_id.clone()
    }

    /// Record that the native control channel is gone and can never be re-established.
    pub(super) fn mark_control_lost(&self) {
        self.control_lost.store(true, Ordering::SeqCst);
    }

    pub(super) fn control_lost(&self) -> bool {
        self.control_lost.load(Ordering::SeqCst)
    }

    /// Attach the live Activity tracker for a Task this process is handling.
    pub(super) fn seed_activity(&self, tracker: ActivityTracker) {
        *self.activity.lock().unwrap_or_else(PoisonError::into_inner) = Some(tracker);
    }

    /// The one-way Round boundary store the serialized driver publishes into.
    pub(super) fn activity_boundaries(&self) -> Arc<RoundBoundaryStore> {
        Arc::clone(&self.activity_boundaries)
    }

    pub(super) fn drop_activity(&self) {
        *self.activity.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Run `f` against this Task's Activity tracker, if it has one.
    pub(super) fn with_activity<R>(&self, f: impl FnOnce(&mut ActivityTracker) -> R) -> Option<R> {
        self.activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .map(f)
    }

    pub(super) fn activity_drained(&self) -> bool {
        self.activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_none_or(ActivityTracker::is_drained)
    }
}

/// Directory of the Tasks this process holds.
#[derive(Default)]
pub(crate) struct ActiveTaskRegistry {
    entries: Mutex<HashMap<TaskId, Arc<TaskEntry>>>,
}

impl ActiveTaskRegistry {
    /// The entry for one Task, created on first use.
    pub(super) fn entry(&self, task_id: &TaskId) -> Arc<TaskEntry> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            entries
                .entry(task_id.clone())
                .or_insert_with(|| Arc::new(TaskEntry::new(task_id.clone()))),
        )
    }

    /// The entry for one Task, if this process already holds state for it.
    pub(super) fn get(&self, task_id: &TaskId) -> Option<Arc<TaskEntry>> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(task_id)
            .cloned()
    }

    /// Abort every live adapter driver task while leaving preserved shim/Harness groups alone.
    pub(super) fn abort_live_drivers(&self) {
        for adapter in self.adapters() {
            adapter.abort_drivers();
        }
    }

    /// Snapshot the adapter instances currently bound to active Task entries.
    pub(super) fn adapters(&self) -> Vec<Arc<dyn ExecutorAdapter>> {
        let entries: Vec<_> = self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        let mut unique: Vec<Arc<dyn ExecutorAdapter>> = Vec::new();
        for entry in entries {
            let Some(adapter) = entry.adapter() else {
                continue;
            };
            // Compare the underlying object pointers; a fat-pointer cast is unnecessary.
            if !unique
                .iter()
                .any(|existing| std::ptr::eq(Arc::as_ptr(existing), Arc::as_ptr(&adapter)))
            {
                unique.push(adapter);
            }
        }
        unique
    }

    /// Remove one entry, but only if it is still the same `Arc` the caller observed. This
    /// keeps a concurrent lookup from being handed a fresh entry after the Task is gone.
    pub(super) fn remove_if_same(&self, task_id: &TaskId, entry: &Arc<TaskEntry>) -> bool {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        match entries.get(task_id) {
            Some(current) if Arc::ptr_eq(current, entry) => {
                entries.remove(task_id);
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Two different Tasks hold two different locks: one Task's reconciliation never
    /// serializes against an unrelated Task.
    #[tokio::test]
    async fn unrelated_tasks_do_not_share_a_reconciliation_lock() {
        let registry = ActiveTaskRegistry::default();
        let first = registry.entry(&TaskId::new("VDEF9MW1430B91M0").unwrap());
        let second = registry.entry(&TaskId::new("B1HVFTVC1MGC2PSK").unwrap());
        let _first_guard = first.reconcile.lock().await;
        let _second_guard =
            tokio::time::timeout(Duration::from_millis(100), second.reconcile.lock())
                .await
                .expect("an unrelated Task acquires its own lock while another is held");
    }

    /// The same Task serializes against itself.
    #[tokio::test]
    async fn the_same_task_reconciles_exclusively() {
        let registry = ActiveTaskRegistry::default();
        let entry = registry.entry(&TaskId::new("VDEF9MW1430B91M0").unwrap());
        let _guard = entry.reconcile.lock().await;
        assert!(
            entry.reconcile.try_lock().is_err(),
            "a second reconciliation of the same Task waits"
        );
    }

    /// Finalization waits for the driver that still owns native observations, then proceeds;
    /// an execution with no driver never waits at all.
    #[tokio::test]
    async fn finalization_cannot_overtake_a_live_driver() {
        let entry = Arc::new(TaskEntry::new(TaskId::new("VDEF9MW1430B91M0").unwrap()));
        entry.driver_started();
        let (started_tx, started) = tokio::sync::oneshot::channel();
        let waiter = {
            let entry = Arc::clone(&entry);
            tokio::spawn(async move {
                let _ = started_tx.send(());
                entry.await_driver_finished(Duration::from_secs(5)).await;
            })
        };
        started.await.expect("the waiter is parked");
        assert!(
            !waiter.is_finished(),
            "finalization must not pass the driver's outstanding observations"
        );
        entry.driver_finished();
        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("the finish wakes the waiter")
            .expect("the waiter completed");

        let idle = TaskEntry::new(TaskId::new("B1HVFTVC1MGC2PSK").unwrap());
        tokio::time::timeout(
            Duration::from_secs(1),
            idle.await_driver_finished(Duration::from_secs(5)),
        )
        .await
        .expect("no driver means no wait");
    }

    /// A Task whose Activity timeline is still un-drained (queued items, not finalized) is not
    /// prunable  so cleanup never removes a
    /// directory while final Activity reporting is still pending.
    #[tokio::test]
    async fn a_task_with_pending_activity_is_not_ready_to_prune() {
        use std::os::unix::fs::PermissionsExt;

        let registry = ActiveTaskRegistry::default();
        let entry = registry.entry(&TaskId::new("VDEF9MW1430B91M0").unwrap());
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("events.jsonl");
        protocol::write_private_file_atomic(
            &path,
            b"{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}\n",
        )
        .unwrap();
        let mut tracker = ActivityTracker::new(
            execution::ActivityTailer::new(
                execution::HarnessKind::Claude,
                execution::ActivityCheckpoint::fresh(),
            ),
            path,
        );
        let _ = tracker.refresh(false);
        entry.seed_activity(tracker);
        assert!(!entry.activity_drained());
    }
}
