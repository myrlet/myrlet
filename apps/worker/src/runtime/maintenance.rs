//! Local Task-directory cleanup driven by the Hub's archive stamp.
//!
//! A directory is removed only when the Hub marked its Task Archived at least the fixed
//! cleanup period ago and every existing safety condition still holds: the Finish (or cancel
//! answer) is acknowledged, no Progress intent or Result revision is outstanding, the
//! final Activity pass has ended, any required Harness stdout archive is confirmed, and the Task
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

use futures::StreamExt;
use protocol::TaskId;

use super::blocking;
use super::RuntimeCore;

/// Maintenance tick: a scan never competes with reporting for the same Task.
pub(super) const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(60);
/// Bound how many archive-stamp probes can wait on the Hub at once.
const ARCHIVE_PROBE_CONCURRENCY: usize = 4;
/// Bound one archive-stamp probe sweep so slow Hub reads cannot hold maintenance open.
const ARCHIVE_PROBE_SWEEP_DEADLINE: Duration = Duration::from_secs(30);

impl RuntimeCore {
    /// Periodically learn archive stamps and clean up expired Task directories.
    pub(super) async fn run_maintenance(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(MAINTENANCE_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if self.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                continue;
            }
            // Already-stamped Tasks never wait on Hub probes. Repeat after probing so a stamp
            // learned in this sweep can make its expired Task eligible immediately.
            self.prune_settled().await;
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
        let probes = self
            .store
            .maintenance_views(now_ms)
            .into_iter()
            .filter(|view| view.settled && view.archive_settled && view.archive_probe_due)
            .map(|view| view.task_id)
            .collect::<Vec<_>>();
        if probes.is_empty() {
            return;
        }
        let sweep = futures::stream::iter(probes)
            .for_each_concurrent(ARCHIVE_PROBE_CONCURRENCY, |task_id| {
                self.sync_archived_task(task_id)
            });
        if tokio::time::timeout(ARCHIVE_PROBE_SWEEP_DEADLINE, sweep)
            .await
            .is_err()
        {
            tracing::warn!(
                deadline_s = ARCHIVE_PROBE_SWEEP_DEADLINE.as_secs(),
                "archive probe sweep reached its deadline; remaining probes retry next sweep"
            );
        }
    }

    async fn sync_archived_task(&self, task_id: TaskId) {
        match self.reporter.get_task(&task_id).await {
            Ok(Some(task)) => {
                let Some(archived_at_ms) = task.archived_at_ms else {
                    return;
                };
                if let Err(error) = blocking::update_record(
                    Arc::clone(&self.store),
                    task_id.clone(),
                    move |record| record.archived_at_ms = Some(archived_at_ms),
                )
                .await
                {
                    tracing::warn!(
                        task = %task_id,
                        %error,
                        "Hub archive stamp was not saved"
                    );
                }
            }
            Ok(None) => {}
            Err(error) => {
                tracing::debug!(
                    task = %task_id,
                    %error,
                    "Hub archive stamp is not available yet; cleanup stays deferred"
                );
            }
        }
    }

    /// Drop every Task the Hub archived long enough ago whose handling is fully settled.
    async fn prune_settled(&self) {
        let now_ms = crate::now_ms();
        for view in self.store.maintenance_views(now_ms) {
            if !view.cleanup_due || !view.settled || !view.archive_settled {
                continue;
            }
            if !self.activity_drained(&view.task_id) {
                continue;
            }
            let pruned = self.prune_task(&view.task_id, now_ms).await;
            if pruned {
                tracing::info!(task = %view.task_id, "pruned an archived Task directory");
            }
        }
    }

    /// Prune one Task under its own reconciliation lock, so cleanup cannot race reporting.
    ///
    /// The entry is created on demand even when none existed, because a reconciliation can
    /// create it concurrently; taking its lock before the final re-check is what makes the
    /// no-entry path safe too. A reconciliation that starts first either finishes its reporting
    /// before the lock is released or finds the record gone after the removal.
    async fn prune_task(&self, task_id: &TaskId, now_ms: i64) -> bool {
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
        let _deliverable_guard = entry.deliverables.lock().await;
        // Re-check every condition under the locks: a reconciliation or Deliverable command
        // that finished in the meantime may have left a new owed fact, and a running
        // execution must never have its directory pulled out from under it.
        let Some(record) = self.store.get(task_id) else {
            return false;
        };
        if !record.cleanup_due(now_ms)
            || !record.settled()
            || !record.archive_settled()
            || !entry.activity_drained()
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

    /// Whether the Task has no Activity upload left in this process, so its directory is idle.
    /// A Task this process holds no entry for has no Activity upload of its own; its durable
    /// record alone decides.
    fn activity_drained(&self, task_id: &TaskId) -> bool {
        match self.registry.get(task_id) {
            Some(entry) => entry.activity_drained(),
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use execution::{LocalTaskRecord, TaskStore};
    use protocol::{
        ensure_private_dir, write_private_file_atomic, ExecutorKind, MyrletHome, SlotId, WorkerId,
    };
    use worker_sdk::credentials::WorkerCredentials;

    fn home() -> (tempfile::TempDir, MyrletHome) {
        let directory = tempfile::tempdir().expect("temp dir");
        let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
        ensure_private_dir(&home.worker_dir()).expect("worker dir");
        (directory, home)
    }

    fn seed(
        home: &MyrletHome,
        task_id: &str,
        configure: impl FnOnce(&mut LocalTaskRecord),
    ) -> std::path::PathBuf {
        let tasks = home.worker_tasks_dir();
        ensure_private_dir(&tasks).expect("tasks dir");
        let dir = tasks.join(task_id);
        ensure_private_dir(&dir).expect("task dir");
        let mut record = LocalTaskRecord::new(
            protocol::TaskId::new(task_id).unwrap(),
            SlotId::new("slot-1"),
            ExecutorKind::Process,
            dir.clone(),
        );
        configure(&mut record);
        let store = TaskStore::open(tasks).expect("store");
        store.register_if_absent(record).expect("register");
        dir
    }

    fn settled_record(record: &mut LocalTaskRecord) {
        record.mark_finish_acked();
        record.group_observed_gone = true;
        record.terminal_at_ms = Some(1);
        record.archived_at_ms = Some(1);
        record.claim_context_snapshot = Some(protocol::ClaimContextSnapshot {
            space_id: protocol::SpaceId::new("general"),
            worker_id: WorkerId::new("0000000000000001").unwrap(),
            hub_prompt: Some("p".repeat(64 * 1024)),
            space_prompt: Some("p".repeat(64 * 1024)),
            worker_prompt: Some("p".repeat(64 * 1024)),
        });
    }

    /// The periodic sweep prunes an archived, fully settled Task using only the lightweight
    /// maintenance projection, while a Task that is not due keeps its directory and record.
    #[tokio::test]
    async fn maintenance_sweep_prunes_due_task_and_keeps_unsettled_tasks() {
        let (_directory, home) = home();
        let config_yaml = "hub: http://127.0.0.1:1\nshutdownTimeoutMs: 2000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", 'sleep 5']\n";
        write_private_file_atomic(&home.worker_config(), config_yaml.as_bytes()).expect("config");
        let config = execution::WorkerConfig::load(&home.worker_config()).expect("load config");

        let due_dir = seed(&home, "JJM07HFFQXT9FXG4", settled_record);
        let pending_dir = seed(&home, "YMVVVGBHJ71Q88J3", |record| {
            settled_record(record);
            record.round_progress_mut(1).pending = Some(execution::PendingProgress {
                round_number: 1,
                observed_at_ms: 1,
                sha256: "00".repeat(32),
                report: Default::default(),
            });
        });
        let retained_dir = seed(&home, "0GJHBDB3FAJA8BQP", |record| {
            settled_record(record);
            record.archived_at_ms = Some(crate::now_ms());
        });

        let credentials = WorkerCredentials {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            credential: "test-worker-credential".to_owned(),
        };
        let runtime =
            crate::WorkerRuntime::new(home.clone(), config, credentials).expect("runtime");
        runtime.core.prune_settled().await;

        assert!(!due_dir.exists(), "a due, fully settled Task is pruned");
        assert!(pending_dir.exists(), "a Task still owing a report is kept");
        assert!(
            retained_dir.exists(),
            "a Task inside the retention window is kept"
        );
        let store = runtime
            .core
            .store
            .get(&protocol::TaskId::new("JJM07HFFQXT9FXG4").unwrap());
        assert!(store.is_none(), "the pruned Task is removed from the index");
    }
}
