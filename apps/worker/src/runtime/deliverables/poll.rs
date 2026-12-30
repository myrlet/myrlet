use std::sync::Arc;

use protocol::TaskId;
use tokio::sync::Semaphore;

use super::{Flow, RuntimeCore};
use crate::runtime::REPORT_POLL;

/// Bound concurrent Deliverable uploads across all Tasks after a Hub outage.
const DELIVERABLE_UPLOAD_CONCURRENCY: usize = 4;

impl RuntimeCore {
    /// Retry pending Deliverable writes independently of Finish/Progress reconciliation.
    ///
    /// A slow Artifact upload can take the full upload timeout; it runs under its own
    /// per-Task Deliverable lock and task set so it never occupies the report loop's
    /// bounded Task reconciliations or delays an unrelated Task's Finish/Progress.
    pub(in crate::runtime) async fn run_deliverables(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(REPORT_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut uploads = tokio::task::JoinSet::new();
        let upload_permits = Arc::new(Semaphore::new(DELIVERABLE_UPLOAD_CONCURRENCY));
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    while let Some(result) = uploads.try_join_next() {
                        check_upload(result);
                    }
                    if self.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                        continue;
                    }
                    let Some(connection_id) = self.session.connection_id() else {
                        continue;
                    };
                    for task_id in self.store.work_ids() {
                        let Some(record) = self.store.get(&task_id) else {
                            continue;
                        };
                        if record.deliverable_settled() {
                            continue;
                        }
                        let entry = self.registry.entry(&task_id);
                        let Ok(guard) = entry.deliverables.clone().try_lock_owned() else {
                            continue;
                        };
                        let Ok(permit) = Arc::clone(&upload_permits).try_acquire_owned() else {
                            break;
                        };
                        let core = Arc::clone(&self);
                        let connection_id = connection_id.clone();
                        uploads.spawn(async move {
                            let _permit = permit;
                            let _guard = guard;
                            core.sync_deliverables(&task_id, &connection_id).await;
                        });
                    }
                }
                Some(result) = uploads.join_next(), if !uploads.is_empty() => {
                    check_upload(result);
                }
            }
        }
    }

    /// Reconcile every pending Deliverable write for one Task under its Deliverable lock.
    async fn sync_deliverables(&self, task_id: &TaskId, connection_id: &str) {
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        for artifact in &record.deliverable_artifacts {
            if matches!(
                self.sync_artifact(task_id, artifact, connection_id).await,
                Flow::Stale
            ) {
                return;
            }
        }
        for link in &record.deliverable_links {
            if matches!(
                self.sync_link(task_id, link, connection_id).await,
                Flow::Stale
            ) {
                return;
            }
        }
    }
}

fn check_upload(result: Result<(), tokio::task::JoinError>) {
    if let Err(error) = result {
        if let Ok(panic) = error.try_into_panic() {
            std::panic::resume_unwind(panic);
        }
    }
}
