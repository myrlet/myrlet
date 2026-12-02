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

use myrlet_protocol::{result_sha256, ResultReceipt, ResultReportRequest, TaskId};
use myrlet_worker::{read_result, LocalResultError, LocalTaskRecord, PendingResult};

use super::blocking::{self, BlockingError};
use super::RuntimeCore;
use crate::reporting::ReportError;

impl RuntimeCore {
    /// Reconcile the Hub Result with the current local content.
    pub(super) async fn sync_result(&self, record: &LocalTaskRecord, connection_id: &str) {
        let local = read_result(&record.result_path());
        let wanted = match local.content() {
            Ok(text) => text.map(str::to_owned),
            Err(LocalResultError::Incomplete) => return,
        };
        let wanted_sha = wanted.as_deref().map(result_sha256);
        let request = match pending_intent(record, wanted_sha.as_deref()) {
            // An outstanding intent replays under its persisted stamp and body.
            PendingIntent::Replay(pending) => ResultReportRequest {
                observed_at_ms: pending.observed_at_ms,
                text: pending.text,
            },
            // Nothing to send: the Hub already holds this content and no write is pending.
            PendingIntent::Confirmed => return,
            PendingIntent::New => {
                let Some(observed_at_ms) = monotonic_result_stamp(record) else {
                    tracing::warn!(task = %record.task_id, "result stamp cannot advance; nothing sent");
                    return;
                };
                ResultReportRequest {
                    observed_at_ms,
                    text: wanted,
                }
            }
        };
        if let Err(error) = self
            .write_result(&record.task_id, connection_id, &request)
            .await
        {
            tracing::debug!(task = %record.task_id, %error, "result report not yet accepted; will retry");
        }
    }

    /// Both Result writers use the Task lock before reaching this write boundary.
    ///
    /// The intent (exact body, digest, and stamp) is persisted before the Hub write, so a
    /// restart never loses it and nothing is sent on unpersisted state. A confirmed receipt
    /// records the digest and clears the intent in one durable update.
    pub(super) async fn write_result(
        &self,
        task_id: &TaskId,
        connection_id: &str,
        request: &ResultReportRequest,
    ) -> Result<ResultReceipt, ReportError> {
        let pending = PendingResult::new(request.observed_at_ms, request.text.clone());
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
        .map_err(result_store_error)?
        .ok_or_else(|| ReportError::Local("no locally recorded Task".into()))?;
        match self
            .reporter
            .post_result(connection_id, task_id, request)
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
                // it did commit, and commits when it did not.
                if matches!(error, ReportError::StaleWrite(_)) || error.is_retryable() {
                    self.stale_write(connection_id);
                }
                if matches!(error, ReportError::Transport(_))
                    || matches!(error, ReportError::Decode(_))
                    || matches!(error, ReportError::Response { status, .. } if status == 408 || status >= 500)
                {
                    tracing::warn!(%task_id, "result write outcome unknown; the same intent will replay");
                }
                Err(error)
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
    ) -> Result<Option<String>, ReportError> {
        if self.store.get(task_id).is_none() {
            return Ok(None);
        }
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
        let Some(record) = self.store.get(task_id) else {
            return Ok(None);
        };
        let Some(connection_id) = self.connection_id() else {
            return Err(ReportError::Local("no live Hub connection".into()));
        };
        let local = read_result(&record.result_path());
        let wanted = local
            .content()
            .map_err(|error| ReportError::Local(format!("incomplete local read: {error}")))?
            .map(str::to_owned);
        let wanted_sha = wanted.as_deref().map(result_sha256);
        let request = match pending_intent(&record, wanted_sha.as_deref()) {
            PendingIntent::Replay(pending) => ResultReportRequest {
                observed_at_ms: pending.observed_at_ms,
                text: pending.text,
            },
            // A manual `done` / `result sync` forces one reconciliation even when the Hub
            // already holds the same content: a fresh intent still replays safely.
            PendingIntent::Confirmed | PendingIntent::New => {
                let observed_at_ms = monotonic_result_stamp(&record).ok_or_else(|| {
                    ReportError::Local("Result observation stamp is exhausted".into())
                })?;
                ResultReportRequest {
                    observed_at_ms,
                    text: wanted,
                }
            }
        };
        let receipt = self.write_result(task_id, &connection_id, &request).await?;
        Ok(receipt.result_sha256)
    }
}

/// What the current local content requires with respect to Result reporting.
enum PendingIntent {
    /// A durable intent matches the current content: replay it under its persisted stamp.
    Replay(PendingResult),
    /// The Hub already holds exactly this content and nothing is pending.
    Confirmed,
    /// No matching intent (new content, or none yet): a fresh intent and stamp are needed.
    New,
}

/// Classify the current content against the record's durable Result state.
///
/// A pending intent for different content means the Harness wrote a newer Result before the
/// older one was acknowledged; it is superseded with a newer stamp by the caller, so stale
/// content can never overwrite newer content.
fn pending_intent(record: &LocalTaskRecord, wanted_sha: Option<&str>) -> PendingIntent {
    match &record.result_pending {
        Some(pending) if pending.matches(wanted_sha) => PendingIntent::Replay(pending.clone()),
        None if record.result_acked_sha256.as_deref() == wanted_sha => PendingIntent::Confirmed,
        _ => PendingIntent::New,
    }
}

/// A local store failure before a Result write never reaches the Hub.
fn result_store_error(error: BlockingError) -> ReportError {
    ReportError::Local(error.to_string())
}

/// A fresh, strictly increasing Result stamp so the Hub never sees a regression; `None` only
/// at the `i64::MAX` ceiling, where no newer stamp exists.
fn monotonic_result_stamp(record: &LocalTaskRecord) -> Option<i64> {
    let previous = record.last_result_observed_ms.unwrap_or(0).max(
        record
            .result_pending
            .as_ref()
            .map_or(0, |pending| pending.observed_at_ms),
    );
    let next = previous.checked_add(1)?;
    Some(crate::now_ms().max(next))
}
