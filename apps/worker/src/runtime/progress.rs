//! Progress reconciliation: validate and normalize the Harness's complete Round-local
//! `rounds/<number>/progress.json`, persist the observation stamp and digest before sending,
//! then advance only on acknowledgement.
//!
//! Progress is Round-local: the Worker resolves the Round safely from its own record (the
//! open Round, else the anticipated next Round), never from an earlier Round's file, and
//! keeps one reconciliation state per Round. A stale Round therefore can never overwrite a
//! newer Round's snapshot.

use std::sync::Arc;

use execution::{read_local_progress, LocalProgress, LocalTaskRecord, PendingProgress};
use futures::{stream, StreamExt};
use protocol::TaskId;

use super::blocking;
use super::intent::{
    classify, next_stamp, observe_with_retry, PendingIntent, FINAL_READ_ATTEMPTS, FINAL_READ_RETRY,
};
use super::{RuntimeCore, PROGRESS_FALLBACK_POLL};
use worker_sdk::reporting::ReportError;

/// Bound concurrent fallback reconciliations across Tasks.
const PROGRESS_FALLBACK_CONCURRENCY: usize = 4;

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
    /// The local Task record could not be written; nothing was sent.
    Storage(String),
    /// The Hub accepted the report, but the local acknowledgement could not be written.
    ConfirmedUnsaved(String),
    /// The persisted stamp is already the `i64` maximum, so no newer stamp exists.
    StampExhausted,
}

impl ProgressOutcome {
    /// Record one reconciliation outcome on the Worker's local diagnostic log.
    pub(super) fn log(&self, task_id: &TaskId) {
        match self {
            Self::Missing
            | Self::Unchanged
            | Self::Confirmed
            | Self::Disconnected
            | Self::Pending => {}
            Self::Invalid(reason) => tracing::warn!(
                task = %task_id,
                reason = %reason,
                "progress file was rejected; nothing was sent and pending intent is kept"
            ),
            Self::Storage(error) => tracing::warn!(
                task = %task_id,
                %error,
                "progress was not sent because its intent could not be saved"
            ),
            Self::ConfirmedUnsaved(error) => tracing::warn!(
                task = %task_id,
                %error,
                "confirmed progress ack was not saved; it will replay"
            ),
            Self::StampExhausted => tracing::warn!(
                task = %task_id,
                "progress was not sent because its stamp cannot advance"
            ),
        }
    }
}

impl RuntimeCore {
    /// Reconcile fallback Progress on its own cadence so a held write never delays
    /// Result, Activity, lifecycle, or Finish flushes for other Tasks.
    pub(in crate::runtime) async fn run_progress_loop(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(PROGRESS_FALLBACK_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first interval tick is immediate; keep the fallback on its slower cadence.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if self.session.connection_id().is_none() {
                continue;
            }
            let core = &self;
            stream::iter(self.store.work_ids())
                .for_each_concurrent(PROGRESS_FALLBACK_CONCURRENCY, |task_id| async move {
                    if core.store.get(&task_id).is_none_or(|record| {
                        record.finish_acknowledged_or_owed() || record.open_round().is_none()
                    }) {
                        return;
                    }
                    core.reconcile_progress(&task_id).await.log(&task_id);
                })
                .await;
        }
    }

    /// One serialized reconciliation pass for a Task's Progress.
    pub(super) async fn reconcile_progress(&self, task_id: &TaskId) -> ProgressOutcome {
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
        self.reconcile_progress_locked(task_id).await
    }

    /// The same pass with the per-Task lock already held by the caller.
    ///
    /// Only the Round the Worker still considers open is read. A live command must not
    /// attribute a file to a Round that has already settled.
    pub(super) async fn reconcile_progress_locked(&self, task_id: &TaskId) -> ProgressOutcome {
        let Some(record) = self.store.get(task_id) else {
            return ProgressOutcome::Missing;
        };
        let Some(round) = record.open_round().map(|active| active.number) else {
            return ProgressOutcome::Missing;
        };
        self.reconcile_round_progress(task_id, round, true).await
    }

    /// Read and post Progress for one known Round.
    ///
    /// `require_open` keeps the live command and the fallback poll on the open Round. The
    /// report loop passes `false` for the Round it is about to settle: the Hub accepts
    /// Progress only while that Round is still open there, and the Worker may already have
    /// recorded the end locally. A missing or rejected file does not invent a snapshot.
    pub(super) async fn reconcile_round_progress(
        &self,
        task_id: &TaskId,
        round: u32,
        require_open: bool,
    ) -> ProgressOutcome {
        let Some(record) = self.store.get(task_id) else {
            return ProgressOutcome::Missing;
        };
        if !progress_round_is_current(&record, round, require_open) {
            return ProgressOutcome::Missing;
        }
        let state = record.round_progress(round);
        let next_stamp = next_stamp(
            state.and_then(|state| state.last_observed_ms),
            state
                .and_then(|state| state.pending.as_ref())
                .map(|pending| pending.observed_at_ms),
        );
        let path = record.round_progress_path(round);
        // With `require_open == false` this is the final Progress observation for the Round
        // the Hub is about to close. A file still being written is retried briefly so a
        // later complete snapshot is not dropped; the cutoff preserves the last accepted
        // Hub value instead of inventing a snapshot.
        let reading = if require_open {
            read_local_progress(&path)
        } else {
            observe_with_retry(
                FINAL_READ_ATTEMPTS,
                FINAL_READ_RETRY,
                || read_local_progress(&path),
                |reading| !matches!(reading, LocalProgress::Invalid(_)),
            )
            .await
        };
        let snapshot = match reading {
            LocalProgress::Report(snapshot) => snapshot,
            LocalProgress::Absent => return ProgressOutcome::Missing,
            LocalProgress::Invalid(error) => return ProgressOutcome::Invalid(error.to_string()),
        };

        let pending = match classify(
            state.and_then(|state| state.pending.clone()),
            |pending| pending.sha256 == snapshot.sha256,
            state.and_then(|state| state.acked_sha256.as_deref()) == Some(snapshot.sha256.as_str()),
        ) {
            // Replay the outstanding intent byte-identically to recover a lost ack.
            PendingIntent::Replay(pending) => pending,
            // Nothing to send: the Hub already holds this snapshot and no write is pending.
            PendingIntent::Confirmed => return ProgressOutcome::Unchanged,
            // A newer valid snapshot supersedes any older pending intent with a newer stamp.
            PendingIntent::New => {
                let Some(stamp) = next_stamp else {
                    return ProgressOutcome::StampExhausted;
                };
                // Persist the intent before sending. A failed write leaves the record (and its
                // previous stamp) untouched, so nothing is sent on unpersisted state.
                let pending = PendingProgress::new(round, stamp, &snapshot);
                match blocking::update_record(Arc::clone(&self.store), task_id.clone(), {
                    let pending = pending.clone();
                    move |record| {
                        if !progress_round_is_current(record, round, require_open) {
                            return;
                        }
                        let state = record.round_progress_mut(round);
                        state.pending = Some(pending);
                        state.last_observed_ms = Some(stamp);
                    }
                })
                .await
                {
                    Ok(Some(saved)) if progress_round_is_current(&saved, round, require_open) => {
                        pending
                    }
                    Ok(Some(_)) => return ProgressOutcome::Missing,
                    Ok(None) => return ProgressOutcome::Missing,
                    Err(error) => return ProgressOutcome::Storage(error.to_string()),
                }
            }
        };
        self.send_progress_intent(task_id, &pending, require_open)
            .await
    }

    /// Send one persisted intent and settle its ack.
    async fn send_progress_intent(
        &self,
        task_id: &TaskId,
        pending: &PendingProgress,
        require_open: bool,
    ) -> ProgressOutcome {
        let Some(connection_id) = self.session.connection_id() else {
            return ProgressOutcome::Disconnected;
        };
        let request = pending.report();
        let round = pending.round_number;
        let stamp = pending.observed_at_ms;
        let digest = pending.sha256.clone();
        match self
            .reporter
            .post_progress(Some(&connection_id), task_id, &request)
            .await
        {
            Ok(_) => {
                // Advance the confirmed digest and clear the pending intent only after the
                // durable update succeeds. A failed write keeps the intent for a replay.
                match blocking::update_record(Arc::clone(&self.store), task_id.clone(), {
                    let digest = digest.clone();
                    move |record| {
                        if !progress_round_is_current(record, round, require_open) {
                            return;
                        }
                        let state = record.round_progress_mut(round);
                        state.acked_sha256 = Some(digest);
                        if state
                            .pending
                            .as_ref()
                            .is_some_and(|pending| pending.observed_at_ms == stamp)
                        {
                            state.pending = None;
                        }
                    }
                })
                .await
                {
                    Ok(_) => ProgressOutcome::Confirmed,
                    Err(error) => ProgressOutcome::ConfirmedUnsaved(error.to_string()),
                }
            }
            Err(error) => {
                // Keep the intent and stamp for an identical replay on a later poll. Only a
                // superseded token tears the session down.
                if matches!(error, ReportError::StaleWrite(_)) {
                    self.stale_write(&connection_id);
                    ProgressOutcome::Disconnected
                } else {
                    tracing::debug!(task = %task_id, %error, "progress deferred; pending intent kept");
                    ProgressOutcome::Pending
                }
            }
        }
    }
}

/// Whether `round` is still the Round this reconciliation is allowed to touch.
///
/// A live read must be the open Round. The pre-Settle read may target a Round the Worker
/// has already marked ended, because that is the Round whose Progress the Hub can still
/// accept.
fn progress_round_is_current(record: &LocalTaskRecord, round: u32, require_open: bool) -> bool {
    if require_open {
        record
            .open_round()
            .is_some_and(|active| active.number == round)
    } else {
        record.rounds.iter().any(|item| item.number == round)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use execution::LocalTaskRecord;
    use protocol::ExecutorKind;
    use protocol::SlotId;
    use std::path::PathBuf;

    fn logged(body: impl FnOnce()) -> String {
        use std::sync::{Arc, Mutex};

        use tracing_subscriber::fmt::MakeWriter;

        #[derive(Clone, Default)]
        struct Buffer(Arc<Mutex<Vec<u8>>>);

        impl std::io::Write for Buffer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl<'a> MakeWriter<'a> for Buffer {
            type Writer = Buffer;

            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        let buffer = Buffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(buffer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, body);
        let bytes = buffer
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[test]
    fn every_failure_outcome_is_logged_and_benign_outcomes_stay_silent() {
        let task = TaskId::new("BXEGG8W34WTZTRM8").unwrap();
        for outcome in [
            ProgressOutcome::Invalid("progress file is not a valid Progress document".into()),
            ProgressOutcome::Storage("disk full".into()),
            ProgressOutcome::ConfirmedUnsaved("disk full".into()),
            ProgressOutcome::StampExhausted,
        ] {
            let text = logged(|| outcome.log(&task));
            assert!(text.contains("WARN"), "{outcome:?} must be visible: {text}");
        }
        for outcome in [
            ProgressOutcome::Missing,
            ProgressOutcome::Unchanged,
            ProgressOutcome::Confirmed,
            ProgressOutcome::Disconnected,
            ProgressOutcome::Pending,
        ] {
            let text = logged(|| outcome.log(&task));
            assert!(text.is_empty(), "{outcome:?} must not log: {text}");
        }
    }

    fn record() -> LocalTaskRecord {
        LocalTaskRecord::new(
            TaskId::new("BXEGG8W34WTZTRM8").unwrap(),
            SlotId::new("slot-1"),
            ExecutorKind::Process,
            PathBuf::from("/tmp/BXEGG8W34WTZTRM8"),
        )
    }

    #[test]
    fn the_progress_stamp_is_round_local() {
        let mut record = record();
        let future = crate::now_ms() + 60_000;
        let state = record.round_progress_mut(2);
        state.last_observed_ms = Some(future);
        assert_eq!(
            next_stamp(
                record
                    .round_progress(2)
                    .and_then(|state| state.last_observed_ms),
                record
                    .round_progress(2)
                    .and_then(|state| state.pending.as_ref())
                    .map(|pending| pending.observed_at_ms),
            ),
            Some(future + 1)
        );

        // A new Round never inherits an earlier Round's stamp or pending intent.
        assert!(record.round_progress(3).is_none());
        record.round_progress_mut(3).last_observed_ms = Some(i64::MAX);
        assert_eq!(
            next_stamp(
                record
                    .round_progress(3)
                    .and_then(|state| state.last_observed_ms),
                None
            ),
            None
        );
    }

    #[test]
    fn progress_paths_only_resolve_for_actual_execution() {
        let mut record = record();
        assert!(record.open_round().is_none());
        record.rounds.push(execution::LocalRound::new(1, 1));
        let round = record.open_round().unwrap().number;
        assert!(record
            .round_progress_path(round)
            .ends_with("rounds/1/progress.json"));
        record.rounds[0].ended_at_ms = Some(2);
        assert!(record.open_round().is_none());
    }
}
