//! One registry for the Tasks this process is actively handling.
//!
//! Each Task gets one [`TaskEntry`] holding the adapter that admitted (or was re-adopted
//! for) it, its incremental Activity tracker, its Harness start stamp, and its **own**
//! reconciliation lock. The entries map is only a directory: it is locked for the time it
//! takes to hand out or remove one `Arc`, never while a Task reports. Unrelated Tasks
//! therefore never serialize on one global mutex.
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

use execution::{CompressedArchive, ExecutorAdapter};
use protocol::TaskId;

use super::activity::ActivityTracker;

/// Everything this process holds for one Task.
pub(super) struct TaskEntry {
    /// The adapter that admitted (or was re-adopted for) this Task. Released once the Hub
    /// acknowledges Finish or a cancel answer, because cancellation can no longer be needed.
    adapter: Mutex<Option<Arc<dyn ExecutorAdapter>>>,
    /// Incremental Activity state, present only for a Harness Executor.
    activity: Mutex<Option<ActivityTracker>>,
    /// Harness spawn time used for the run record. Released on a normal Finish once the final
    /// Activity/run-record upload has converged.
    started_at: Mutex<Option<i64>>,
    /// Transient compressed stdout archive, computed once per delivery episode so a large
    /// archive is not recompressed on every poll while its upload is retried. Never persisted;
    /// released on Hub confirmation or when the Task entry is pruned.
    archive: Mutex<Option<Arc<CompressedArchive>>>,
    /// The one independent async lock serializing all reconciliation of this Task.
    pub(super) reconcile: tokio::sync::Mutex<()>,
    /// Held while the registered Task is being launched (`admission.rs`), so cancellation
    /// waits for the execution it must cancel.
    pub(super) admission: Arc<tokio::sync::Mutex<()>>,
    /// Serializes live append acceptance for this Task; never taken by cancellation or
    /// reconciliation.
    pub(super) control: tokio::sync::Mutex<()>,
    /// The native control channel is gone (the execution was re-adopted after a restart).
    control_lost: AtomicBool,
}

impl TaskEntry {
    fn new() -> Self {
        Self {
            adapter: Mutex::new(None),
            activity: Mutex::new(None),
            started_at: Mutex::new(None),
            archive: Mutex::new(None),
            reconcile: tokio::sync::Mutex::new(()),
            admission: Arc::default(),
            control: tokio::sync::Mutex::new(()),
            control_lost: AtomicBool::new(false),
        }
    }

    pub(super) fn mark_control_lost(&self) {
        self.control_lost.store(true, Ordering::SeqCst);
    }

    pub(super) fn control_lost(&self) -> bool {
        self.control_lost.load(Ordering::SeqCst)
    }

    pub(super) fn pin_adapter(&self, adapter: Arc<dyn ExecutorAdapter>) {
        *self.adapter.lock().unwrap_or_else(PoisonError::into_inner) = Some(adapter);
    }

    pub(super) fn adapter(&self) -> Option<Arc<dyn ExecutorAdapter>> {
        self.adapter
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn release_adapter(&self) {
        *self.adapter.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    pub(super) fn has_adapter(&self) -> bool {
        self.adapter
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    pub(super) fn seed_activity(&self, tracker: ActivityTracker) {
        *self.activity.lock().unwrap_or_else(PoisonError::into_inner) = Some(tracker);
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

    pub(super) fn set_started_at(&self, started_at_ms: i64) {
        *self
            .started_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(started_at_ms);
    }

    pub(super) fn started_at(&self) -> Option<i64> {
        *self
            .started_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn release_started_at(&self) {
        *self
            .started_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The transient compressed archive for this Task, if one was already built.
    pub(super) fn archive(&self) -> Option<Arc<CompressedArchive>> {
        self.archive
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Cache the compressed archive for retries within this process.
    pub(super) fn seed_archive(&self, archive: Arc<CompressedArchive>) {
        *self.archive.lock().unwrap_or_else(PoisonError::into_inner) = Some(archive);
    }

    /// Release the cached archive once it no longer needs delivery.
    pub(super) fn clear_archive(&self) {
        *self.archive.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Whether a Task has nothing left that a still-running report or a still-unresolved
    /// process identity needs: no pinned adapter, no start stamp, and no pending Activity.
    pub(super) fn has_no_pending_work(&self) -> bool {
        !self.has_adapter() && self.started_at().is_none() && self.activity_drained()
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
                .or_insert_with(|| Arc::new(TaskEntry::new())),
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

    /// The distinct adapter `Arc`s this process currently holds, one per Task entry, so an
    /// execution is sampled through the adapter actually pinned to it even after a
    /// `worker.yaml` reload replaced the configured adapter map. Entries are deduplicated by
    /// pointer identity, so two Tasks sharing one adapter are sampled once.
    pub(super) fn pinned_adapters(&self) -> Vec<Arc<dyn ExecutorAdapter>> {
        let entries: Vec<Arc<TaskEntry>> = {
            let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            entries.values().cloned().collect()
        };
        let mut adapters: Vec<Arc<dyn ExecutorAdapter>> = Vec::new();
        for entry in entries {
            let Some(adapter) = entry.adapter() else {
                continue;
            };
            if adapters
                .iter()
                .all(|existing| !Arc::ptr_eq(existing, &adapter))
            {
                adapters.push(adapter);
            }
        }
        adapters
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use execution::ProcessAdapter;
    use std::time::Duration;

    /// Two different Tasks hold two different locks: one Task's reconciliation never
    /// serializes against an unrelated Task.
    #[tokio::test]
    async fn unrelated_tasks_do_not_share_a_reconciliation_lock() {
        let registry = ActiveTaskRegistry::default();
        let first = registry.entry(&TaskId::new("VDEF9MW1430B91M0"));
        let second = registry.entry(&TaskId::new("B1HVFTVC1MGC2PSK"));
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
        let entry = registry.entry(&TaskId::new("VDEF9MW1430B91M0"));
        let _guard = entry.reconcile.lock().await;
        assert!(
            entry.reconcile.try_lock().is_err(),
            "a second reconciliation of the same Task waits"
        );
    }

    /// The heartbeat samples the adapters pinned to live Tasks, deduplicated by identity, so a
    /// `worker.yaml` reload that replaces the configured adapter map cannot hide an ongoing
    /// execution from the observation.
    #[tokio::test]
    async fn pinned_adapters_are_deduplicated_and_survive_a_config_reload() {
        let registry = ActiveTaskRegistry::default();
        let shared: Arc<dyn ExecutorAdapter> = Arc::new(ProcessAdapter::new(None, Vec::new()));
        let first = registry.entry(&TaskId::new("VDEF9MW1430B91M0"));
        let second = registry.entry(&TaskId::new("B1HVFTVC1MGC2PSK"));
        let unpinned = registry.entry(&TaskId::new("GRRCC7P34AM59F7W"));
        first.pin_adapter(Arc::clone(&shared));
        second.pin_adapter(Arc::clone(&shared));
        assert!(
            !unpinned.has_adapter(),
            "an entry without a pinned adapter adds nothing"
        );

        let adapters = registry.pinned_adapters();
        assert_eq!(adapters.len(), 1, "the shared adapter is sampled once");
        assert!(Arc::ptr_eq(&adapters[0], &shared));

        // Simulate a config reload replacing the configured adapter map: the pinned adapter is
        // untouched, so it is still sampled.
        let replacement: Arc<dyn ExecutorAdapter> = Arc::new(ProcessAdapter::new(None, Vec::new()));
        assert!(!Arc::ptr_eq(&replacement, &shared));
        let adapters = registry.pinned_adapters();
        assert_eq!(adapters.len(), 1);
        assert!(Arc::ptr_eq(&adapters[0], &shared));
    }

    /// Adapter, Activity, and start stamp are released independently and prune becomes
    /// reachable only once all three are gone.
    #[tokio::test]
    async fn a_task_is_ready_to_prune_only_after_every_held_fact_is_released() {
        let registry = ActiveTaskRegistry::default();
        let entry = registry.entry(&TaskId::new("VDEF9MW1430B91M0"));
        let adapter: Arc<dyn ExecutorAdapter> = Arc::new(ProcessAdapter::new(None, Vec::new()));
        entry.pin_adapter(Arc::clone(&adapter));
        entry.set_started_at(1);
        assert!(!entry.has_no_pending_work());

        entry.release_adapter();
        assert!(!entry.has_adapter());
        assert!(
            !entry.has_no_pending_work(),
            "the start stamp is still held"
        );

        entry.release_started_at();
        assert!(entry.started_at().is_none());
        assert!(entry.has_no_pending_work());
    }

    /// A Task whose Activity timeline is still un-drained (queued items, not finalized) is not
    /// prunable even after its adapter and start stamp are gone, so cleanup never removes a
    /// directory while final Activity reporting is still pending.
    #[tokio::test]
    async fn a_task_with_pending_activity_is_not_ready_to_prune() {
        let registry = ActiveTaskRegistry::default();
        let entry = registry.entry(&TaskId::new("VDEF9MW1430B91M0"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(
            &path,
            "{\"type\":\"assistant\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}\n",
        )
        .unwrap();
        let mut tracker = ActivityTracker::new(
            execution::ActivityTailer::new(
                execution::HarnessKind::Claude,
                execution::ActivityCheckpoint::fresh(),
            ),
            path,
        );
        tracker.refresh(false);
        entry.seed_activity(tracker);
        assert!(!entry.activity_drained());
        assert!(
            !entry.has_no_pending_work(),
            "pending Activity blocks pruning"
        );
    }

    /// The transient archive cache is per Task and can be released once delivery no longer
    /// needs it, so unrelated Tasks never share or retain each other's compressed stdout.
    #[tokio::test]
    async fn the_archive_cache_is_per_task_and_clearable() {
        let registry = ActiveTaskRegistry::default();
        let first = registry.entry(&TaskId::new("VDEF9MW1430B91M0"));
        let second = registry.entry(&TaskId::new("B1HVFTVC1MGC2PSK"));
        let archive = Arc::new(execution::CompressedArchive {
            raw_length: 1,
            raw_sha256: "00".repeat(32),
            compressed: vec![1, 2, 3],
        });

        first.seed_archive(Arc::clone(&archive));
        assert_eq!(first.archive().unwrap().compressed, vec![1, 2, 3]);
        assert!(second.archive().is_none());

        first.clear_archive();
        assert!(first.archive().is_none());
    }
}
