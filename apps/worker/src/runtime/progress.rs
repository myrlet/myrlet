//! Progress reconciliation: the Harness writes one complete `progress.json`; the Worker
//! validates and normalizes it, persists a pending write intent with its observation stamp
//! and digest **before** sending, and advances the confirmed digest only on acknowledgement.
//!
//! The rules are owned by [Worker protocol — Progress sync] and
//! [Harness integration — Progress steps]:
//!
//! - a local `progress sync`, the fallback poll, a reconnect flush, and restart recovery all
//!   enter this same per-Task serialized path;
//! - an already confirmed snapshot with no outstanding write sends nothing;
//! - a newer valid snapshot always sends with a newer stamp, even when it matches an older
//!   confirmed digest;
//! - a missing or invalid file defers, preserving pending intent and the last accepted value;
//! - an outstanding intent replays byte-identically under the same stamp, so a lost
//!   acknowledgement can never move Progress backwards;
//! - an estimate-only report and an explicit empty plan follow the same rules as any other
//!   snapshot.

use myrlet_protocol::TaskId;
use myrlet_worker::{read_local_progress, LocalProgress, LocalTaskRecord, PendingProgress};

use super::RuntimeCore;
use crate::reporting::ReportError;

/// The local outcome of one reconciliation, so the control socket can answer honestly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ProgressOutcome {
    /// No Progress file exists; nothing was sent and pending intent is preserved.
    Missing,
    /// The file is unsafe or invalid; nothing was sent and pending intent is preserved.
    Invalid(String),
    /// The Hub already holds this normalized snapshot.
    Unchanged,
    /// The Hub acknowledged the normalized snapshot.
    Confirmed,
    /// No live Hub connection; a valid snapshot waits for the next flush.
    Disconnected,
    /// The Hub did not acknowledge yet; the intent stays durable for retry.
    Pending,
}

impl RuntimeCore {
    /// One serialized reconciliation pass for a Task's Progress.
    pub(super) async fn reconcile_progress(&self, task_id: &TaskId) -> ProgressOutcome {
        let lock = self.reconciliation_lock(task_id);
        let _guard = lock.lock().await;
        self.reconcile_progress_locked(task_id).await
    }

    /// The same pass with the per-Task lock already held by the caller.
    pub(super) async fn reconcile_progress_locked(&self, task_id: &TaskId) -> ProgressOutcome {
        let Some(record) = self.store.get(task_id) else {
            return ProgressOutcome::Missing;
        };
        // Missing or invalid input defers: any outstanding intent and the last accepted Hub
        // value are preserved, and no Hub write happens.
        let snapshot = match read_local_progress(&record.progress_path()) {
            LocalProgress::Report(snapshot) => snapshot,
            LocalProgress::Absent => return ProgressOutcome::Missing,
            LocalProgress::Invalid(error) => return ProgressOutcome::Invalid(error.to_string()),
        };

        let intent = match &record.progress_pending {
            // Replay the outstanding intent byte-identically to recover a lost ack.
            Some(pending) if pending.sha256 == snapshot.sha256 => {
                let pending = pending.clone();
                self.store
                    .update(task_id, |record| record.progress_sync_requested = false);
                pending
            }
            // A newer valid snapshot supersedes any older pending intent with a newer stamp.
            _ if record.progress_pending.is_none()
                && record.progress_acked_sha256.as_deref() == Some(snapshot.sha256.as_str()) =>
            {
                self.store
                    .update(task_id, |record| record.progress_sync_requested = false);
                return ProgressOutcome::Unchanged;
            }
            _ => {
                let stamp = next_progress_stamp(&record);
                let pending = PendingProgress::new(stamp, &snapshot);
                self.store.update(task_id, |record| {
                    record.progress_pending = Some(pending.clone());
                    record.last_progress_observed_ms = Some(stamp);
                    record.progress_sync_requested = false;
                });
                pending
            }
        };
        self.send_progress_intent(task_id, &intent).await
    }

    /// Send one persisted intent and settle its acknowledgement.
    async fn send_progress_intent(
        &self,
        task_id: &TaskId,
        intent: &PendingProgress,
    ) -> ProgressOutcome {
        let Some(connection_id) = self.connection_id() else {
            return ProgressOutcome::Disconnected;
        };
        let Some(request) = intent.report() else {
            // A stored intent that no longer decodes is discarded; the next read rebuilds it.
            self.store.update(task_id, |record| {
                if record
                    .progress_pending
                    .as_ref()
                    .is_some_and(|pending| pending.observed_at_ms == intent.observed_at_ms)
                {
                    record.progress_pending = None;
                }
            });
            return ProgressOutcome::Invalid("stored Progress intent is undecodable".into());
        };
        match self
            .reporter
            .post_progress(&connection_id, task_id, &request)
            .await
        {
            Ok(_) => {
                self.store.update(task_id, |record| {
                    record.progress_acked_sha256 = Some(intent.sha256.clone());
                    if record
                        .progress_pending
                        .as_ref()
                        .is_some_and(|pending| pending.observed_at_ms == intent.observed_at_ms)
                    {
                        record.progress_pending = None;
                    }
                });
                ProgressOutcome::Confirmed
            }
            Err(error) => {
                // Keep the intent and stamp for an identical replay. A stale token or an
                // ambiguous failure also drops the live connection so the next flush retries.
                if matches!(error, ReportError::StaleWrite(_)) || error.is_retryable() {
                    self.stale_write(&connection_id);
                }
                tracing::debug!(task = %task_id, %error, "progress deferred; pending intent kept");
                if matches!(error, ReportError::StaleWrite(_)) {
                    ProgressOutcome::Disconnected
                } else {
                    ProgressOutcome::Pending
                }
            }
        }
    }
}

/// A stamp strictly after everything already persisted for this Task.
fn next_progress_stamp(record: &LocalTaskRecord) -> i64 {
    let previous = record.last_progress_observed_ms.unwrap_or(0).max(
        record
            .progress_pending
            .as_ref()
            .map_or(0, |p| p.observed_at_ms),
    );
    crate::now_ms().max(previous.saturating_add(1))
}
