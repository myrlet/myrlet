//! Deliver the one compressed Harness stdout archive after local handling ends.
//!
//! Compression is deterministic, so an interrupted upload resumes from the Hub-acknowledged
//! compressed offset and a restart produces the same stream. The local `events.jsonl` and
//! the durable archive state are retained until the Hub verifies the declared uncompressed
//! length and SHA-256; only then may the Task directory be pruned.

use std::sync::Arc;

use myrlet_protocol::{ArchiveFinalizeRequest, TaskId};
use myrlet_worker::{chunk_requests, compress_events, ArchiveCheckpoint, LocalTaskRecord};

use super::{blocking, RuntimeCore};
use crate::reporting::ReportError;

impl RuntimeCore {
    /// Upload and finalize the archive once local handling has ended.
    ///
    /// A required archive that is not yet confirmed is retried on later polls. A permanent
    /// rejection stops attempts but still never permits pruning, honoring "retain until
    /// confirmed"; the failure is logged for the operator.
    pub(super) async fn sync_archive(&self, record: &LocalTaskRecord, connection_id: &str) {
        if self.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if !record.archive_required()
            || record.archive.confirmed
            || record.archive.aborted
            || !(record.finish_pending() || record.finish_acked())
        {
            return;
        }

        let mut checkpoint = record.archive.clone();

        // If every compressed byte was already acknowledged, only verification remains.
        let fully_uploaded = matches!(
            (checkpoint.raw_length, checkpoint.raw_sha256.as_ref(), checkpoint.compressed_length),
            (Some(_), Some(_), Some(length)) if checkpoint.uploaded_bytes >= length
        );

        if !fully_uploaded {
            let path = record.events_path();
            let archive = match tokio::task::spawn_blocking(move || compress_events(&path)).await {
                Ok(Ok(archive)) => archive,
                Ok(Err(error)) => {
                    tracing::warn!(task = %record.task_id, %error, "events.jsonl could not be compressed for the archive");
                    return;
                }
                Err(error) => {
                    tracing::warn!(task = %record.task_id, %error, "archive compression task failed");
                    return;
                }
            };

            // A changed source stream invalidates a partially acknowledged prefix: the Hub
            // would reject a mismatched overlap, and the new stream must start at zero.
            let same_stream = checkpoint.raw_sha256.as_deref() == Some(archive.raw_sha256.as_str())
                && checkpoint.compressed_length == Some(archive.compressed.len() as u64);
            if !same_stream {
                checkpoint.uploaded_bytes = 0;
            }
            checkpoint.raw_length = Some(archive.raw_length);
            checkpoint.raw_sha256 = Some(archive.raw_sha256.clone());
            checkpoint.compressed_length = Some(archive.compressed.len() as u64);
            if !self.persist_archive(&record.task_id, &checkpoint).await {
                return;
            }

            for chunk in chunk_requests(&archive.compressed) {
                let end = chunk.offset + base64_decoded_len(&chunk.data_base64) as u64;
                if end <= checkpoint.uploaded_bytes {
                    continue;
                }
                match self
                    .reporter
                    .post_archive_chunk(connection_id, &record.task_id, &chunk)
                    .await
                {
                    Ok(receipt) => {
                        if receipt.received_bytes > checkpoint.uploaded_bytes {
                            checkpoint.uploaded_bytes = receipt.received_bytes;
                            if !self.persist_archive(&record.task_id, &checkpoint).await {
                                return;
                            }
                        }
                        if receipt.confirmed {
                            checkpoint.confirmed = true;
                            self.persist_archive(&record.task_id, &checkpoint).await;
                            return;
                        }
                    }
                    Err(error) => {
                        match self.archive_error(&record.task_id, connection_id, &error) {
                            ArchiveDisposition::Reset => {
                                checkpoint.uploaded_bytes = 0;
                                self.persist_archive(&record.task_id, &checkpoint).await;
                            }
                            ArchiveDisposition::Abort => {
                                self.abort_archive(&record.task_id, &checkpoint).await;
                            }
                            ArchiveDisposition::Retry => {}
                        }
                        return;
                    }
                }
            }
        }

        let (Some(raw_length), Some(raw_sha256)) =
            (checkpoint.raw_length, checkpoint.raw_sha256.clone())
        else {
            return;
        };
        let request = ArchiveFinalizeRequest {
            raw_length,
            raw_sha256,
        };
        match self
            .reporter
            .finalize_archive(connection_id, &record.task_id, &request)
            .await
        {
            Ok(receipt) if receipt.confirmed => {
                checkpoint.confirmed = true;
                self.persist_archive(&record.task_id, &checkpoint).await;
                tracing::info!(task = %record.task_id, "Task archive confirmed on the Hub");
            }
            Ok(_) => {}
            Err(error) => match self.archive_error(&record.task_id, connection_id, &error) {
                ArchiveDisposition::Reset => {
                    checkpoint.uploaded_bytes = 0;
                    checkpoint.raw_length = None;
                    checkpoint.raw_sha256 = None;
                    checkpoint.compressed_length = None;
                    self.persist_archive(&record.task_id, &checkpoint).await;
                }
                ArchiveDisposition::Abort => {
                    self.abort_archive(&record.task_id, &checkpoint).await;
                }
                ArchiveDisposition::Retry => {}
            },
        }
    }

    /// Persist archive delivery state; returns whether the record still exists and was saved.
    async fn persist_archive(&self, task_id: &TaskId, checkpoint: &ArchiveCheckpoint) -> bool {
        let checkpoint = checkpoint.clone();
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
            record.archive = checkpoint;
        })
        .await
        {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "archive checkpoint was not saved");
                false
            }
        }
    }

    /// Classify an archive delivery failure. `Reset` means the Hub rejected the prefix and
    /// the next attempt must restart at offset zero; `Abort` stops retries for a permanent
    /// rejection (the local directory is still retained); `Retry` waits for a later poll.
    fn archive_error(
        &self,
        task_id: &TaskId,
        connection_id: &str,
        error: &ReportError,
    ) -> ArchiveDisposition {
        match error {
            ReportError::StaleWrite(_) => {
                self.stale_write(connection_id);
                ArchiveDisposition::Retry
            }
            ReportError::Response { status, .. } if *status == 409 => {
                tracing::warn!(task = %task_id, "archive prefix was rejected; restarting the upload");
                ArchiveDisposition::Reset
            }
            ReportError::Response { status, .. }
                if (400..500).contains(status) && *status != 408 && *status != 429 =>
            {
                tracing::warn!(task = %task_id, %error, "the Hub permanently rejected the archive; local data is retained");
                ArchiveDisposition::Abort
            }
            _ => {
                tracing::debug!(task = %task_id, %error, "archive delivery deferred until the next poll");
                ArchiveDisposition::Retry
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveDisposition {
    Retry,
    Reset,
    Abort,
}

/// Decoded length of a standard padded base64 chunk without allocating the bytes.
fn base64_decoded_len(encoded: &str) -> usize {
    let padding = encoded
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'=')
        .count();
    encoded.len() / 4 * 3 - padding
}

impl RuntimeCore {
    /// Persist the terminal `aborted` observation for an archive the Hub permanently
    /// rejected. Local `events.jsonl` and the unconfirmed state remain.
    async fn abort_archive(&self, task_id: &TaskId, checkpoint: &ArchiveCheckpoint) {
        let mut next = checkpoint.clone();
        next.aborted = true;
        let _ = self.persist_archive(task_id, &next).await;
    }
}
