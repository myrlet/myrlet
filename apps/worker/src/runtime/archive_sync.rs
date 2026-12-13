//! Each attempt owns one bounded gzip object. No cache across Tasks or retries.
use super::{blocking, registry::TaskEntry, RuntimeCore};
use crate::reporting::ReportError;
use execution::{compress_events, LocalTaskRecord};
use protocol::TaskId;
use std::sync::{atomic::Ordering, Arc};

impl RuntimeCore {
    pub(super) async fn sync_archive(
        &self,
        entry: &TaskEntry,
        record: &LocalTaskRecord,
        connection_id: &str,
    ) {
        if self.shutting_down.load(Ordering::SeqCst)
            || entry.archive_blocked.load(Ordering::Relaxed)
            || record.archive_settled()
            || !record.finish_acked()
        {
            return;
        }
        let path = record.events_path();
        let archive = match tokio::task::spawn_blocking(move || compress_events(&path)).await {
            Ok(Ok(archive)) if archive.raw_length >= record.activity.offset => archive,
            Ok(Err(error)) => {
                if error.kind() == std::io::ErrorKind::InvalidData {
                    entry.archive_blocked.store(true, Ordering::Relaxed);
                }
                tracing::warn!(task=%record.task_id,%error,"retaining unarchived stdout");
                return;
            }
            _ => return,
        };
        match self
            .reporter
            .put_archive(connection_id, &record.task_id, archive)
            .await
        {
            Ok(receipt) if receipt.confirmed && receipt.task_id == record.task_id => {
                self.mark_archive_confirmed(&record.task_id).await
            }
            Ok(_) => {}
            Err(error) => self.archive_write_error(&record.task_id, connection_id, &error),
        }
    }

    /// Record Hub confirmation, which is what eventually permits local pruning.
    async fn mark_archive_confirmed(&self, task_id: &TaskId) {
        if let Err(error) =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), |record| {
                record.archive_confirmed = true
            })
            .await
        {
            tracing::warn!(task = %task_id, %error, "archive confirmation was not saved");
        }
    }

    /// A superseded connection token drops the live session; every other failure keeps the
    /// local stdout and retries on a later poll. A non-retryable rejection stays observable at
    /// warn level without any durable suppression that could strand a recoverable archive.
    fn archive_write_error(&self, task_id: &TaskId, connection_id: &str, error: &ReportError) {
        if matches!(error, ReportError::StaleWrite(_)) {
            self.stale_write(connection_id);
            return;
        }
        if matches!(
            error,
            ReportError::Response { status, .. }
                if (400..500).contains(status) && *status != 408 && *status != 429
        ) {
            tracing::warn!(
                task = %task_id,
                %error,
                "the Hub rejected the archive; local stdout is retained and delivery is retried"
            );
        } else {
            tracing::debug!(
                task = %task_id,
                %error,
                "archive delivery deferred until the next poll"
            );
        }
    }
}
