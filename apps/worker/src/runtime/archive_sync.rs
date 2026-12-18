//! Each attempt owns one bounded gzip object. No cache across Tasks or retries.
use super::{blocking, registry::TaskEntry, RuntimeCore};
use execution::{compress_events, LocalTaskRecord};
use protocol::{ArchiveMetadata, TaskId};
use std::sync::{atomic::Ordering, Arc};
use worker_sdk::reporting::ReportError;

impl RuntimeCore {
    // Separate from the control, file reporting and Slot-probe loops.
    pub(super) async fn run_archives(self: Arc<Self>) {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(3));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let Some(connection) = self.session.connection_id() else {
                continue;
            };
            for id in self.store.archive_ids() {
                let entry = self.registry.entry(&id);
                if entry.archive_blocked.load(Ordering::Relaxed) {
                    continue;
                }
                if let Some(record) = self.store.get(&id) {
                    self.sync_archive(&entry, &record, &connection).await;
                }
            }
        }
    }

    async fn sync_archive(&self, entry: &TaskEntry, record: &LocalTaskRecord, connection_id: &str) {
        if self.shutting_down.load(Ordering::SeqCst)
            || entry.archive_blocked.load(Ordering::Relaxed)
            || record.archive_settled()
            || !record.finish_acked()
        {
            return;
        }
        let path = record.events_path();
        let parsed = match execution::load_activity_checkpoint(
            &record.task_dir.join("activity.json"),
        ) {
            Ok(checkpoint) => checkpoint.offset,
            Err(error) => {
                tracing::warn!(
                    task = %record.task_id,
                    %error,
                    "Activity checkpoint is unreadable; uploading the archive without a parsed offset"
                );
                0
            }
        };
        let archive = match tokio::task::spawn_blocking(move || compress_events(&path)).await {
            Ok(Ok(archive)) if archive.raw_length >= parsed => archive,
            Ok(Err(error)) => {
                if error.kind() == std::io::ErrorKind::InvalidData {
                    entry.archive_blocked.store(true, Ordering::Relaxed);
                }
                tracing::warn!(task=%record.task_id,%error,"retaining unarchived stdout");
                return;
            }
            _ => return,
        };
        let metadata = ArchiveMetadata {
            raw_length: archive.raw_length,
            raw_sha256: archive.raw_sha256,
        };
        match self
            .reporter
            .put_archive(
                connection_id,
                &record.task_id,
                &metadata,
                archive.compressed,
            )
            .await
        {
            Ok(receipt) if receipt.confirmed && receipt.task_id == record.task_id => {
                self.mark_archive_confirmed(&record.task_id).await
            }
            Ok(_) => {}
            Err(ReportError::StaleWrite(_)) => self.stale_write(connection_id),
            Err(error) => {
                if !error.is_retryable() {
                    entry.archive_blocked.store(true, Ordering::Relaxed);
                }
                tracing::warn!(task=%record.task_id,%error,"archive not confirmed, preserving source");
            }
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
}
