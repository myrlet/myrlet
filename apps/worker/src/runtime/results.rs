//! Result reconciliation: the Harness writes one optional Markdown file; the Worker keeps
//! the Hub copy equal to it by content hash, with a monotonic persisted `observedAtMs`.
//!
//! Equal content needs no write. A complete local recovery that finds no or empty content
//! clears the Hub copy; an unreadable file is never treated as absence. An ambiguous write
//! (transport failure or a 5xx) drops the cached hash so the next attempt rewrites it.

use std::sync::Arc;

use myrlet_protocol::{result_sha256, ResultReceipt, ResultReportRequest, TaskId};
use myrlet_worker::{read_result, LocalResultError, LocalTaskRecord};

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
        if !record.result_recovery_incomplete
            && wanted.as_deref().map(result_sha256) == record.result_acked_sha256
        {
            return;
        }
        let Some(observed_at_ms) = monotonic_result_stamp(record) else {
            tracing::warn!(task = %record.task_id, "result stamp cannot advance; nothing sent");
            return;
        };
        let request = ResultReportRequest {
            observed_at_ms,
            text: wanted,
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
    /// The stamp is persisted before the Hub write, so a restart never reuses it; a failed
    /// local write sends nothing.
    pub(super) async fn write_result(
        &self,
        task_id: &TaskId,
        connection_id: &str,
        request: &ResultReportRequest,
    ) -> Result<ResultReceipt, ReportError> {
        blocking::update_record(Arc::clone(&self.store), task_id.clone(), {
            let observed_at_ms = request.observed_at_ms;
            move |record| record.last_result_observed_ms = Some(observed_at_ms)
        })
        .await
        .map_err(result_store_error)?
        .ok_or_else(|| ReportError::Transport("no locally recorded Task".into()))?;
        match self
            .reporter
            .post_result(connection_id, task_id, request)
            .await
        {
            Ok(receipt) => {
                if let Err(error) =
                    blocking::update_record(Arc::clone(&self.store), task_id.clone(), {
                        let result_sha256 = receipt.result_sha256.clone();
                        move |record| {
                            record.result_acked_sha256 = result_sha256;
                            record.result_recovery_incomplete = false;
                        }
                    })
                    .await
                {
                    tracing::warn!(%task_id, %error, "confirmed Result hash was not saved");
                }
                Ok(receipt)
            }
            Err(error) => {
                if matches!(error, ReportError::Transport(_))
                    || matches!(error, ReportError::Response { status, .. } if status == 408 || status >= 500)
                {
                    // The write may have committed. The previously acknowledged hash no
                    // longer establishes what the Hub holds, even if the file reverts.
                    if let Err(save) = blocking::update_record(
                        Arc::clone(&self.store),
                        task_id.clone(),
                        |record| record.result_recovery_incomplete = true,
                    )
                    .await
                    {
                        tracing::warn!(%task_id, %save, "Result recovery debt was not saved");
                    }
                    tracing::warn!(%task_id, "result write outcome unknown; retrying with a new stamp");
                }
                if matches!(error, ReportError::StaleWrite(_)) || error.is_retryable() {
                    self.stale_write(connection_id);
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
            return Err(ReportError::Transport("no live Hub connection".into()));
        };
        let local = read_result(&record.result_path());
        let wanted = local
            .content()
            .map_err(|_| ReportError::Transport("incomplete local read".into()))?
            .map(str::to_owned);
        let observed_at_ms = monotonic_result_stamp(&record).ok_or_else(|| {
            ReportError::Transport("Result observation stamp is exhausted".into())
        })?;
        let request = ResultReportRequest {
            observed_at_ms,
            text: wanted,
        };
        let receipt = self.write_result(task_id, &connection_id, &request).await?;
        Ok(receipt.result_sha256)
    }
}

/// A local store failure before a Result write never reaches the Hub.
fn result_store_error(error: BlockingError) -> ReportError {
    ReportError::Local(error.to_string())
}

/// A fresh, strictly increasing Result stamp so the Hub never sees a regression; `None` only
/// at the `i64::MAX` ceiling, where no newer stamp exists.
fn monotonic_result_stamp(record: &LocalTaskRecord) -> Option<i64> {
    let next = record.last_result_observed_ms.unwrap_or(0).checked_add(1)?;
    Some(crate::now_ms().max(next))
}
