//! Deliver the one compressed Harness stdout archive after local handling ends.
//!
//! Compression is deterministic, so a restarted Worker recompresses the same stream and
//! resends from offset zero; the Hub's receipt reports the compressed prefix it already
//! owns, and the upload resumes there. The Worker persists only the Hub's confirmation.
//! Each reconciliation uploads a bounded number of chunks, so one large archive cannot
//! monopolize the report loop; the regular report poll continues the transfer. Bounded work
//! still shares that loop, so other Task reports may be delayed but are not starved.

use std::sync::Arc;

use execution::{chunk_at, compress_events, CompressedArchive, LocalTaskRecord};
use protocol::{ArchiveFinalizeRequest, TaskId};

use super::registry::TaskEntry;
use super::{blocking, RuntimeCore};
use crate::reporting::ReportError;

/// Maximum archive chunks uploaded by one reconciliation pass (8 MiB compressed at the fixed
/// chunk size). The regular report poll resumes the transfer, so a large archive cannot
/// monopolize the report loop. The bounded upload still shares that loop, so other Task
/// reports may be delayed by the bounded work but are not starved by an unbounded transfer.
const MAX_ARCHIVE_CHUNKS_PER_SYNC: usize = 16;

impl RuntimeCore {
    /// Upload and finalize the archive once local handling has ended.
    ///
    /// The compressed stream is cached on this Task's entry for the process lifetime of the
    /// delivery, so an unreachable Hub does not trigger recompression on every poll. A
    /// required archive that is not yet confirmed is retried on later polls; delivery
    /// failures never discard the local `events.jsonl`, which is retained until the Hub
    /// verifies and confirms the exact stream.
    pub(super) async fn sync_archive(
        &self,
        entry: &TaskEntry,
        record: &LocalTaskRecord,
        connection_id: &str,
    ) {
        if self.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if !record.archive_required()
            || record.archive_confirmed
            || !(record.finish_pending() || record.finish_acked())
        {
            entry.clear_archive();
            return;
        }

        let archive = match entry.archive() {
            Some(archive) => archive,
            None => {
                let path = record.events_path();
                let archive = match tokio::task::spawn_blocking(move || compress_events(&path))
                    .await
                {
                    Ok(Ok(archive)) => Arc::new(archive),
                    Ok(Err(error)) => {
                        tracing::warn!(task = %record.task_id, %error, "Harness stdout could not be archived; local data is retained");
                        return;
                    }
                    Err(error) => {
                        tracing::warn!(task = %record.task_id, %error, "archive compression task failed");
                        return;
                    }
                };
                // A temporarily missing or truncated log must not become an immutable
                // empty/partial archive when we already acknowledged a longer prefix.
                if archive.raw_length < record.activity.offset {
                    tracing::warn!(task = %record.task_id, "archive shorter than the Activity checkpoint; retaining local evidence");
                    return;
                }
                entry.seed_archive(Arc::clone(&archive));
                archive
            }
        };

        match self.deliver_archive(&archive, record, connection_id).await {
            ArchiveOutcome::Confirmed => {
                entry.clear_archive();
                self.mark_archive_confirmed(&record.task_id).await;
            }
            ArchiveOutcome::Deferred => {}
        }
    }

    /// Upload the cached stream from the Hub-acknowledged prefix, then finalize it.
    async fn deliver_archive(
        &self,
        archive: &CompressedArchive,
        record: &LocalTaskRecord,
        connection_id: &str,
    ) -> ArchiveOutcome {
        // Start at zero every pass. The Hub reports its acknowledged prefix, so a restart or
        // an interrupted transfer resumes without any locally persisted upload offset.
        let mut offset = 0u64;
        let mut sent = 0usize;
        while let Some(chunk) = chunk_at(&archive.compressed, offset) {
            match self
                .reporter
                .post_archive_chunk(connection_id, &record.task_id, &chunk)
                .await
            {
                Ok(receipt) => {
                    if receipt.confirmed {
                        // The Hub already holds a confirmed archive, so it ignores further
                        // chunks. A receipt is not proof that this local stream matches it;
                        // finalize below re-checks the current uncompressed length and SHA-256.
                        break;
                    }
                    if receipt.received_bytes <= offset {
                        // No forward progress; leave the rest to a later poll.
                        return ArchiveOutcome::Deferred;
                    }
                    offset = receipt.received_bytes;
                    sent += 1;
                    if offset >= archive.compressed.len() as u64 {
                        break;
                    }
                    if sent >= MAX_ARCHIVE_CHUNKS_PER_SYNC {
                        return ArchiveOutcome::Deferred;
                    }
                }
                Err(error) => {
                    self.archive_write_error(&record.task_id, connection_id, &error);
                    return ArchiveOutcome::Deferred;
                }
            }
        }

        let request = ArchiveFinalizeRequest {
            raw_length: archive.raw_length,
            raw_sha256: archive.raw_sha256.clone(),
        };
        match self
            .reporter
            .finalize_archive(connection_id, &record.task_id, &request)
            .await
        {
            Ok(receipt) if receipt.confirmed => {
                tracing::info!(task = %record.task_id, "Task archive confirmed on the Hub");
                ArchiveOutcome::Confirmed
            }
            Ok(_) => ArchiveOutcome::Deferred,
            Err(error) => {
                self.archive_write_error(&record.task_id, connection_id, &error);
                ArchiveOutcome::Deferred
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

/// Whether one delivery pass confirmed the archive and may release the cached stream.
enum ArchiveOutcome {
    Confirmed,
    Deferred,
}
