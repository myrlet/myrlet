//! Result reconciliation: the Harness writes one optional Markdown file; the Worker keeps
//! the Hub copy equal to it by content hash, with a monotonic persisted `observedAtMs`.
//!
//! Disk-first convergence: the exact body and stamp are persisted as `result_pending`
//! **before** sending. A confirmed receipt clears it in the same durable write that records
//! `result_acked_sha256`, so a crash between the Hub commit and that write replays the same
//! intent instead of letting a stale local hash skip a needed write. Equal content with no
//! outstanding intent needs no write. A complete local recovery that finds no or empty
//! content clears the Hub copy; an unreadable file is never treated as absence. A local
//! failure, an undecodable success reply, a transport failure, or a 5xx leaves any
//! outstanding intent in place for an identical replay.

use std::sync::Arc;

use execution::{read_result, LocalResult, LocalResultError, LocalTaskRecord, PendingResult};
use protocol::{result_sha256, ResultReceipt, ResultReportRequest, TaskId};

use super::blocking;
use super::intent::{
    classify, next_stamp, observe_with_retry, PendingIntent, FINAL_READ_ATTEMPTS, FINAL_READ_RETRY,
};
use super::RuntimeCore;
use worker_sdk::reporting::ReportError;

#[derive(Debug, thiserror::Error)]
pub(super) enum ResultSyncError {
    #[error(transparent)]
    Hub(#[from] ReportError),
    /// No live Hub session; nothing was sent and the local intent stays pending.
    #[error("no live Hub connection")]
    NoConnection,
    /// The local store no longer records the Task, so there is no path or state to write.
    #[error("task {0} has no local Task record")]
    NoLocalTask(String),
    /// The persisted Result observation stamp is already `i64::MAX`; no newer stamp exists.
    #[error("task {0} Result observation stamp is exhausted")]
    ResultStampExhausted(String),
    /// The local Result file could not be read completely; nothing was sent.
    #[error("local Result for task {0} could not be read: {1}")]
    LocalRead(String, String),
    /// The local Task record could not be saved, so nothing was sent. Not a Hub failure.
    #[error("local Task record could not be saved: {0}")]
    Local(String),
}

impl RuntimeCore {
    /// Reconcile the Hub Result with the current local content.
    ///
    /// Returns `false` only when final handling is waiting on a Result intent that could not
    /// be durably saved. The caller must retry before allowing the local Finish
    /// acknowledgment; a Hub upload failure never affects the return value.
    pub(super) async fn sync_result(&self, record: &LocalTaskRecord, connection_id: &str) -> bool {
        let path = record.result_path();
        let finalizing = record.finish_pending();
        // Handling has ended, so this is the final observation. A Harness-owned file can
        // still be settling; retry a torn read briefly so a later complete snapshot is not
        // dropped. Reaching the cutoff preserves the Hub value instead of inventing one.
        let reading = if finalizing {
            observe_with_retry(
                FINAL_READ_ATTEMPTS,
                FINAL_READ_RETRY,
                || read_result(&path),
                |reading| !matches!(reading, LocalResult::Unreadable),
            )
            .await
        } else {
            read_result(&path)
        };
        let wanted = match reading.content() {
            Ok(text) => text.map(str::to_owned),
            Err(LocalResultError::Incomplete) => {
                if finalizing {
                    tracing::warn!(
                        task = %record.task_id,
                        "final Result read stayed incomplete within the cutoff; the Hub value is preserved"
                    );
                }
                return true;
            }
        };
        let request = match classify_result(record, wanted, false) {
            Ok(Some(request)) => request,
            Ok(None) => return true,
            Err(()) => {
                tracing::warn!(task = %record.task_id, "result stamp cannot advance; nothing sent");
                return true;
            }
        };
        if finalizing {
            // Persist the final observation before the local Finish acknowledgment, but leave
            // the Hub upload to the ordinary report loop. Finish therefore never waits on a
            // Result post, while a late complete read inside the cutoff is still synced.
            return match self.persist_result_intent(&record.task_id, &request).await {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(
                        task = %record.task_id,
                        %error,
                        "final Result intent was not saved; Finish waits for the local save"
                    );
                    false
                }
            };
        }
        if let Err(error) = self
            .write_result(&record.task_id, connection_id, &request)
            .await
        {
            tracing::debug!(task = %record.task_id, %error, "result report not yet accepted; will retry");
        }
        true
    }

    /// Persist the exact Result intent (body and monotonic stamp) before any Hub write.
    async fn persist_result_intent(
        &self,
        task_id: &TaskId,
        request: &ResultReportRequest,
    ) -> Result<(), ResultSyncError> {
        let pending = PendingResult::new(request.observed_at_ms, request.text.clone().flatten());
        let observed_at_ms = request.observed_at_ms;
        blocking::update_record(Arc::clone(&self.store), task_id.clone(), {
            let pending = pending.clone();
            move |record| {
                // Never let an older observation replace a newer persisted stamp.
                record.last_result_observed_ms = Some(
                    record
                        .last_result_observed_ms
                        .map_or(observed_at_ms, |previous| previous.max(observed_at_ms)),
                );
                record.result_pending = Some(pending);
            }
        })
        .await
        .map_err(|error| ResultSyncError::Local(error.to_string()))?
        .ok_or_else(|| ResultSyncError::NoLocalTask(task_id.to_string()))?;
        Ok(())
    }

    /// Both Result writers use the Task lock before reaching this write boundary.
    ///
    /// The intent (exact body, digest, and stamp) is persisted before the Hub write, so a
    /// restart never loses it and nothing is sent on unpersisted state. A confirmed receipt
    /// records the digest and clears the intent in one durable update.
    async fn write_result(
        &self,
        task_id: &TaskId,
        connection_id: &str,
        request: &ResultReportRequest,
    ) -> Result<ResultReceipt, ResultSyncError> {
        self.persist_result_intent(task_id, request).await?;
        match self
            .reporter
            .post_result(Some(connection_id), task_id, request)
            .await
        {
            Ok(receipt) => {
                if let Err(error) =
                    blocking::update_record(Arc::clone(&self.store), task_id.clone(), {
                        let result_sha256 = receipt.result_sha256.clone();
                        let stamp = request.observed_at_ms;
                        move |record| {
                            record.result_acked_sha256 = result_sha256;
                            // Clear only this exact intent; a newer one persisted by another
                            // observation stays owed.
                            if record
                                .result_pending
                                .as_ref()
                                .is_some_and(|pending| pending.observed_at_ms == stamp)
                            {
                                record.result_pending = None;
                            }
                        }
                    })
                    .await
                {
                    tracing::warn!(%task_id, %error, "confirmed Result hash was not saved");
                }
                Ok(receipt)
            }
            Err(error) => {
                // The intent stays durable: transport, decode, or 5xx ambiguity replays the
                // same stamp and body, which the Hub treats as an idempotent duplicate when
                // it did commit, and commits when it did not. Only a superseded token tears
                // the live session down; a retryable failure is retried on a later poll.
                if matches!(error, ReportError::StaleWrite(_)) {
                    self.stale_write(connection_id);
                }
                if matches!(error, ReportError::Transport(_))
                    || matches!(error, ReportError::Decode(_))
                    || matches!(error, ReportError::Response { status, .. } if status == 408 || status >= 500)
                {
                    tracing::warn!(%task_id, "result write outcome unknown; the same intent will replay");
                }
                Err(error.into())
            }
        }
    }

    /// The Hub's current Result digest for one owned Task; `Ok(None)` means no Result.
    pub(super) async fn hub_result_sha(
        &self,
        task_id: &TaskId,
    ) -> Result<Option<String>, ReportError> {
        let view = self.reporter.get_result(task_id).await?;
        Ok(view.result_sha256)
    }

    /// Force one reconciliation and return the digest the Hub now holds.
    pub(super) async fn sync_result_now(
        &self,
        task_id: &TaskId,
    ) -> Result<Option<String>, ResultSyncError> {
        if self.store.get(task_id).is_none() {
            return Ok(None);
        }
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
        let Some(record) = self.store.get(task_id) else {
            return Ok(None);
        };
        let Some(connection_id) = self.session.connection_id() else {
            return Err(ResultSyncError::NoConnection);
        };
        let wanted = read_result(&record.result_path())
            .content()
            .map_err(|error| ResultSyncError::LocalRead(task_id.to_string(), error.to_string()))?
            .map(str::to_owned);
        let request = classify_result(&record, wanted, true)
            .map_err(|()| ResultSyncError::ResultStampExhausted(task_id.to_string()))?
            .ok_or_else(|| ResultSyncError::ResultStampExhausted(task_id.to_string()))?;
        let receipt = self.write_result(task_id, &connection_id, &request).await?;
        Ok(receipt.result_sha256)
    }
}

/// Classify the current local content into the Result write to send.
///
/// `Ok(None)` means the Hub already holds this content and no fresh write is needed. A
/// manual `done` / `result sync` passes `force_fresh` so that case still replays a fresh
/// intent safely. `Err(())` means the monotonic stamp cannot advance.
fn classify_result(
    record: &LocalTaskRecord,
    wanted: Option<String>,
    force_fresh: bool,
) -> Result<Option<ResultReportRequest>, ()> {
    let wanted_sha = wanted.as_deref().map(result_sha256);
    match classify(
        record.result_pending.clone(),
        |pending| pending.matches(wanted_sha.as_deref()),
        record.result_acked_sha256.as_deref() == wanted_sha.as_deref(),
    ) {
        // An outstanding intent replays under its persisted stamp and body.
        PendingIntent::Replay(pending) => Ok(Some(ResultReportRequest {
            observed_at_ms: pending.observed_at_ms,
            text: Some(pending.text),
        })),
        PendingIntent::Confirmed if !force_fresh => Ok(None),
        PendingIntent::Confirmed | PendingIntent::New => {
            let observed_at_ms = next_stamp(
                record.last_result_observed_ms,
                record
                    .result_pending
                    .as_ref()
                    .map(|pending| pending.observed_at_ms),
            )
            .ok_or(())?;
            Ok(Some(ResultReportRequest {
                observed_at_ms,
                text: Some(wanted),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ResultSyncError;

    #[test]
    fn local_preconditions_are_named_without_claiming_a_save_failure() {
        let cases = [
            (ResultSyncError::NoConnection, "no live Hub connection"),
            (
                ResultSyncError::NoLocalTask("BXEGG8W34WTZTRM8".into()),
                "task BXEGG8W34WTZTRM8 has no local Task record",
            ),
            (
                ResultSyncError::ResultStampExhausted("BXEGG8W34WTZTRM8".into()),
                "task BXEGG8W34WTZTRM8 Result observation stamp is exhausted",
            ),
            (
                ResultSyncError::LocalRead("BXEGG8W34WTZTRM8".into(), "file is incomplete".into()),
                "local Result for task BXEGG8W34WTZTRM8 could not be read: file is incomplete",
            ),
            (
                ResultSyncError::Local("disk full".into()),
                "local Task record could not be saved: disk full",
            ),
        ];
        for (error, expected) in cases {
            let message = error.to_string();
            assert!(
                message.contains(expected),
                "{message:?} did not contain {expected:?}"
            );
            if !matches!(&error, ResultSyncError::Local(_)) {
                assert!(
                    !message.contains("local Task record could not be saved"),
                    "only an actual save failure may claim one: {message}"
                );
            }
        }
    }
}
