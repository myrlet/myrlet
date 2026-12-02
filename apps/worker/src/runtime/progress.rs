//! Progress reconciliation: the Harness writes one complete `progress.json`; the Worker
//! validates and normalizes it, persists the observation stamp and digest **before** any
//! send, and advances the confirmed digest only on acknowledgement.
//!
//! The rules are owned by [Worker protocol — Progress sync] and
//! [Harness integration — Progress steps]:
//!
//! - a local `progress sync`, the fallback poll, a reconnect flush, and restart recovery all
//!   enter this same per-Task serialized path;
//! - an already confirmed snapshot with no outstanding write sends nothing and rewrites
//!   nothing;
//! - a newer valid snapshot always sends with a newer stamp, even when it matches an older
//!   confirmed digest;
//! - a missing or invalid file defers, preserving pending intent and the last accepted value;
//! - an outstanding intent replays byte-identically under the same stamp, so a lost
//!   acknowledgement can never move Progress backwards;
//! - an estimate-only report and an explicit empty plan follow the same rules as any other
//!   snapshot.
//!
//! The local store is disk-first: a stamp exists only once it is durable, so a failed write
//! sends nothing and reports the failure honestly.

use std::sync::Arc;

use myrlet_protocol::TaskId;
use myrlet_worker::{
    read_local_progress, LocalProgress, LocalTaskRecord, PendingProgress, ProgressSnapshot,
};

use super::blocking;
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
    /// The local Task record could not be written; nothing was sent.
    Storage(String),
    /// The Hub accepted the report, but the local acknowledgement could not be written. The
    /// durable intent stays and replays as an idempotent duplicate.
    ConfirmedUnsaved(String),
    /// The persisted stamp is already the `i64` maximum, so no newer stamp exists.
    StampExhausted,
}

impl ProgressOutcome {
    /// Record one reconciliation outcome on the Worker's local diagnostic log.
    ///
    /// Every variant is named explicitly, so a new outcome cannot be dropped silently. Only
    /// outcomes that leave the Harness's write unsent or unacknowledged emit a line; the
    /// recorded reason is the validation or storage failure, never the Progress content.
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
    /// One serialized reconciliation pass for a Task's Progress.
    ///
    /// The registry entry is created on demand: Progress sync can be requested for a Task the
    /// local store still records but this process has not otherwise built an entry for, and
    /// the per-Task lock must be the same one every other reconciliation of that Task uses.
    pub(super) async fn reconcile_progress(&self, task_id: &TaskId) -> ProgressOutcome {
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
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

        let pending = match pending_intent(&record, &snapshot) {
            // Replay the outstanding intent byte-identically to recover a lost ack.
            PendingIntent::Replay(pending) => pending,
            // Nothing to send: the Hub already holds this snapshot and no write is pending.
            PendingIntent::Confirmed => return ProgressOutcome::Unchanged,
            // A newer valid snapshot supersedes any older pending intent with a newer stamp.
            PendingIntent::New => {
                // A stamp that cannot strictly advance would be treated as an idempotent
                // duplicate by the Hub, silently dropping new content; refuse instead.
                let Some(stamp) = next_progress_stamp(&record) else {
                    return ProgressOutcome::StampExhausted;
                };
                // Persist the intent before sending. A failed write leaves the record (and its
                // previous stamp) untouched, so nothing is sent on unpersisted state.
                let pending = PendingProgress::new(stamp, &snapshot);
                match blocking::update_record(Arc::clone(&self.store), task_id.clone(), {
                    let pending = pending.clone();
                    move |record| {
                        record.progress_pending = Some(pending);
                        record.last_progress_observed_ms = Some(stamp);
                    }
                })
                .await
                {
                    Ok(Some(_)) => pending,
                    Ok(None) => return ProgressOutcome::Missing,
                    Err(error) => return ProgressOutcome::Storage(error.to_string()),
                }
            }
        };
        self.send_progress_intent(task_id, &pending).await
    }

    /// Send one persisted intent and settle its ack.
    async fn send_progress_intent(
        &self,
        task_id: &TaskId,
        pending: &PendingProgress,
    ) -> ProgressOutcome {
        let Some(connection_id) = self.connection_id() else {
            return ProgressOutcome::Disconnected;
        };
        let Some(request) = pending.report() else {
            return ProgressOutcome::Storage("stored Progress intent is invalid".into());
        };
        let stamp = pending.observed_at_ms;
        let digest = pending.sha256.clone();
        match self
            .reporter
            .post_progress(&connection_id, task_id, &request)
            .await
        {
            Ok(_) => {
                // Advance the confirmed digest and clear the pending intent only after the
                // durable update succeeds. A failed write keeps the intent for a replay.
                match blocking::update_record(Arc::clone(&self.store), task_id.clone(), {
                    let digest = digest.clone();
                    move |record| {
                        record.progress_acked_sha256 = Some(digest);
                        if record
                            .progress_pending
                            .as_ref()
                            .is_some_and(|pending| pending.observed_at_ms == stamp)
                        {
                            record.progress_pending = None;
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

/// What the current snapshot requires with respect to Progress reporting.
enum PendingIntent {
    /// A durable intent matches this snapshot: replay it under its persisted stamp.
    Replay(PendingProgress),
    /// The Hub already holds exactly this snapshot and nothing is pending.
    Confirmed,
    /// A newer snapshot (or a first one) needs a fresh intent and stamp.
    New,
}

/// Classify the current snapshot against the record's durable Progress state.
///
/// A pending intent for different content means the Harness wrote a newer snapshot before
/// the older one was acknowledged; it is superseded with a newer stamp.
fn pending_intent(record: &LocalTaskRecord, snapshot: &ProgressSnapshot) -> PendingIntent {
    match &record.progress_pending {
        Some(pending) if pending.sha256 == snapshot.sha256 => {
            PendingIntent::Replay(pending.clone())
        }
        None if record.progress_acked_sha256.as_deref() == Some(snapshot.sha256.as_str()) => {
            PendingIntent::Confirmed
        }
        _ => PendingIntent::New,
    }
}

/// A stamp strictly after everything already persisted for this Task.
///
/// `None` only when the persisted stamp is already `i64::MAX`: a clock regression still
/// advances, but no representable value can move past the ceiling.
fn next_progress_stamp(record: &LocalTaskRecord) -> Option<i64> {
    let previous = record.last_progress_observed_ms.unwrap_or(0).max(
        record
            .progress_pending
            .as_ref()
            .map_or(0, |p| p.observed_at_ms),
    );
    Some(crate::now_ms().max(previous.checked_add(1)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use myrlet_protocol::id::SlotId;
    use myrlet_protocol::inventory::ExecutorKind;
    use std::path::PathBuf;

    /// Run `body` under a private capturing subscriber and return everything it logged.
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
        let task = TaskId::new("task_1");
        for outcome in [
            ProgressOutcome::Invalid("progress file is not a valid Progress document".into()),
            ProgressOutcome::Storage("disk full".into()),
            ProgressOutcome::ConfirmedUnsaved("disk full".into()),
            ProgressOutcome::StampExhausted,
        ] {
            let text = logged(|| outcome.log(&task));
            assert!(text.contains("WARN"), "{outcome:?} must be visible: {text}");
            assert!(
                text.contains("task_1"),
                "{outcome:?} must name the Task: {text}"
            );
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

    #[test]
    #[cfg(unix)]
    fn an_invalid_file_is_logged_without_its_content() {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("progress.json");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .expect("open progress");
        // A torn write: the payload is rejected and its secret title must never reach the log.
        file.write_all(br#"{"progress":[{"index":1,"title":"SECRET-SENTINEL"#)
            .expect("write progress");
        file.sync_all().expect("sync progress");

        let outcome = match read_local_progress(&path) {
            LocalProgress::Invalid(error) => ProgressOutcome::Invalid(error.to_string()),
            other => panic!("expected an invalid reading, got {other:?}"),
        };
        let text = logged(|| outcome.log(&TaskId::new("task_1")));
        assert!(
            text.contains("WARN"),
            "the rejection must be visible: {text}"
        );
        assert!(text.contains("progress file was rejected"), "{text}");
        assert!(text.contains("not a valid Progress document"), "{text}");
        assert!(text.contains("task_1"), "{text}");
        assert!(
            !text.contains("SECRET-SENTINEL"),
            "the Progress content must never be logged: {text}"
        );
    }

    fn record() -> LocalTaskRecord {
        LocalTaskRecord::new(
            TaskId::new("task_1"),
            SlotId::new("slot-1"),
            ExecutorKind::Process,
            PathBuf::from("/tmp/task_1"),
        )
    }

    #[test]
    fn a_backwards_clock_still_advances_the_stamp() {
        let mut record = record();
        let future = crate::now_ms() + 60_000;
        record.last_progress_observed_ms = Some(future);
        assert_eq!(next_progress_stamp(&record), Some(future + 1));

        // A pending intent is part of the high-water mark too.
        record.last_progress_observed_ms = None;
        record.progress_pending = Some(PendingProgress {
            observed_at_ms: future,
            sha256: "00".repeat(32),
            canonical: Vec::new(),
        });
        assert_eq!(next_progress_stamp(&record), Some(future + 1));
    }

    #[test]
    fn the_stamp_ceiling_is_reported_instead_of_repeating_a_duplicate() {
        let mut record = record();
        record.last_progress_observed_ms = Some(i64::MAX);
        assert_eq!(next_progress_stamp(&record), None);
    }
}
