//! Bounded concurrent archive transfer with per-Task retry backoff and unchanged-source reuse.
use super::{blocking, registry::TaskEntry, RuntimeCore};
use bytes::Bytes;
use execution::{compress_events, LocalTaskRecord};
use futures::stream::{FuturesUnordered, StreamExt};
use protocol::{ArchiveMetadata, TaskId};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use worker_sdk::reporting::ReportError;

const ARCHIVE_POLL: Duration = Duration::from_secs(3);
const ARCHIVE_CONCURRENCY: usize = 4;
const ARCHIVE_RETRY_BASE: Duration = ARCHIVE_POLL;
const ARCHIVE_RETRY_MAX: Duration = Duration::from_secs(60);

type ArchiveFuture = Pin<Box<dyn Future<Output = ArchiveAttempt> + Send>>;

struct CachedArchive {
    metadata: ArchiveMetadata,
    compressed: Bytes,
}

#[derive(Default)]
struct ArchiveSyncState {
    failures: u32,
    retry_after: Option<Instant>,
    cached: Option<CachedArchive>,
}

impl ArchiveSyncState {
    fn due(&self, now: Instant) -> bool {
        self.retry_after
            .is_none_or(|retry_after| now >= retry_after)
    }
}

struct ArchiveAttempt {
    task_id: TaskId,
    state: Option<ArchiveSyncState>,
}

impl ArchiveAttempt {
    fn waiting(task_id: TaskId, mut state: ArchiveSyncState, retry_in: Option<Duration>) -> Self {
        state.retry_after = retry_in.map(|delay| Instant::now() + delay);
        Self {
            task_id,
            state: Some(state),
        }
    }

    fn retrying(task_id: TaskId, mut state: ArchiveSyncState, now: Instant) -> Self {
        state.failures = state.failures.saturating_add(1);
        let exponent = state.failures.saturating_sub(1).min(5);
        let delay = ARCHIVE_RETRY_BASE
            .saturating_mul(1u32 << exponent)
            .min(ARCHIVE_RETRY_MAX);
        state.retry_after = Some(now + delay);
        Self {
            task_id,
            state: Some(state),
        }
    }

    fn finished(task_id: TaskId) -> Self {
        Self {
            task_id,
            state: None,
        }
    }
}

impl RuntimeCore {
    // Separate from the control, file reporting and Slot-probe loops.
    pub(super) async fn run_archives(self: Arc<Self>) {
        let mut tick = tokio::time::interval(ARCHIVE_POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut states = HashMap::new();
        let mut in_flight_ids = HashSet::new();
        let mut in_flight = FuturesUnordered::<ArchiveFuture>::new();
        loop {
            if !self.shutting_down.load(Ordering::SeqCst) {
                while in_flight.len() < ARCHIVE_CONCURRENCY {
                    let Some(connection) = self.session.connection_id() else {
                        break;
                    };
                    let Some((entry, record, state)) =
                        self.next_due_archive(&mut states, &in_flight_ids, Instant::now())
                    else {
                        break;
                    };
                    in_flight_ids.insert(record.task_id.clone());
                    in_flight.push(Box::pin(sync_archive(
                        Arc::clone(&self),
                        entry,
                        record,
                        connection,
                        state,
                    )));
                }
            }
            tokio::select! {
                _ = tick.tick() => {}
                Some(attempt) = in_flight.next(), if !in_flight.is_empty() => {
                    in_flight_ids.remove(&attempt.task_id);
                    if let Some(state) = attempt.state {
                        states.insert(attempt.task_id, state);
                    }
                }
            }
        }
    }

    fn next_due_archive(
        &self,
        states: &mut HashMap<TaskId, ArchiveSyncState>,
        in_flight: &HashSet<TaskId>,
        now: Instant,
    ) -> Option<(Arc<TaskEntry>, LocalTaskRecord, ArchiveSyncState)> {
        for task_id in self.store.archive_ids() {
            if in_flight.contains(&task_id) {
                continue;
            }
            let entry = self.registry.entry(&task_id);
            if entry.archive_blocked.load(Ordering::Relaxed) {
                states.remove(&task_id);
                continue;
            }
            let Some(record) = self.store.get(&task_id) else {
                states.remove(&task_id);
                continue;
            };
            if record.archive_settled() || !record.finish_acked() {
                states.remove(&task_id);
                continue;
            }
            let state = states.remove(&task_id).unwrap_or_default();
            if !state.due(now) {
                states.insert(task_id, state);
                continue;
            }
            return Some((entry, record, state));
        }
        None
    }

    /// Record Hub confirmation, which is what eventually permits local pruning.
    async fn mark_archive_confirmed(&self, task_id: &TaskId) -> bool {
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), |record| {
            record.archive_confirmed = true
        })
        .await
        {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "archive confirmation was not saved");
                false
            }
        }
    }
}

fn prepare_archive(path: &Path, cached: Option<CachedArchive>) -> std::io::Result<CachedArchive> {
    if let Some(cached) = cached {
        if execution::archive_source_metadata(path)? == cached.metadata {
            return Ok(cached);
        }
    }
    let archive = compress_events(path)?;
    Ok(CachedArchive {
        metadata: ArchiveMetadata {
            raw_length: archive.raw_length,
            raw_sha256: archive.raw_sha256,
        },
        compressed: Bytes::from(archive.compressed),
    })
}

async fn sync_archive(
    core: Arc<RuntimeCore>,
    entry: Arc<TaskEntry>,
    record: LocalTaskRecord,
    connection_id: String,
    mut state: ArchiveSyncState,
) -> ArchiveAttempt {
    let task_id = record.task_id.clone();
    if core.shutting_down.load(Ordering::SeqCst)
        || entry.archive_blocked.load(Ordering::Relaxed)
        || record.archive_settled()
        || !record.finish_acked()
    {
        return ArchiveAttempt::finished(task_id);
    }
    let path = record.events_path();
    let parsed = match execution::load_activity_checkpoint(&record.task_dir.join("activity.json")) {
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
    let cached = state.cached.take();
    let archive = match tokio::task::spawn_blocking(move || prepare_archive(&path, cached)).await {
        Ok(Ok(archive)) => archive,
        Ok(Err(error)) => {
            if error.kind() == std::io::ErrorKind::InvalidData {
                entry.archive_blocked.store(true, Ordering::Relaxed);
            }
            tracing::warn!(task=%record.task_id,%error,"retaining unarchived stdout");
            return if error.kind() == std::io::ErrorKind::InvalidData {
                ArchiveAttempt::finished(task_id)
            } else {
                ArchiveAttempt::retrying(task_id, state, Instant::now())
            };
        }
        Err(error) => {
            tracing::warn!(task=%record.task_id,%error,"archive compression task failed");
            return ArchiveAttempt::retrying(task_id, state, Instant::now());
        }
    };
    if archive.metadata.raw_length < parsed {
        state.cached = Some(archive);
        return ArchiveAttempt::waiting(task_id, state, Some(ARCHIVE_POLL));
    }
    let metadata = archive.metadata.clone();
    let compressed = archive.compressed.clone();
    state.cached = Some(archive);
    match core
        .reporter
        .put_archive(&connection_id, &record.task_id, &metadata, compressed)
        .await
    {
        Ok(receipt) if receipt.confirmed && receipt.task_id == record.task_id => {
            if core.mark_archive_confirmed(&record.task_id).await
                || core.store.get(&record.task_id).is_none()
            {
                ArchiveAttempt::finished(task_id)
            } else {
                ArchiveAttempt::retrying(task_id, state, Instant::now())
            }
        }
        Ok(receipt) => {
            tracing::warn!(
                task = %record.task_id,
                ?receipt,
                "archive receipt did not confirm the upload"
            );
            ArchiveAttempt::retrying(task_id, state, Instant::now())
        }
        Err(ReportError::StaleWrite(_)) => {
            core.stale_write(&connection_id);
            ArchiveAttempt::waiting(task_id, state, None)
        }
        Err(error) => {
            if error.is_retryable() {
                tracing::warn!(task=%record.task_id,%error,"archive not confirmed, preserving source");
                ArchiveAttempt::retrying(task_id, state, Instant::now())
            } else {
                entry.archive_blocked.store(true, Ordering::Relaxed);
                tracing::warn!(task=%record.task_id,%error,"retaining unarchived stdout");
                ArchiveAttempt::finished(task_id)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn private_tempdir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().expect("temp dir");
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
            .expect("private temp dir");
        directory
    }

    #[test]
    fn unchanged_source_reuses_cached_compressed_bytes() {
        let directory = private_tempdir();
        let path = directory.path().join("events.jsonl");
        protocol::write_private_file_atomic(&path, b"stable stdout").expect("events");
        let cached_bytes = Bytes::from_static(b"cached compressed bytes");
        let cached = CachedArchive {
            metadata: execution::archive_source_metadata(&path).expect("source metadata"),
            compressed: cached_bytes.clone(),
        };

        let prepared = prepare_archive(&path, Some(cached)).expect("prepare archive");

        assert_eq!(prepared.compressed, cached_bytes);
    }

    #[test]
    fn changed_same_length_source_replaces_cached_compressed_bytes() {
        let directory = private_tempdir();
        let path = directory.path().join("events.jsonl");
        protocol::write_private_file_atomic(&path, b"aaaa").expect("events");
        let cached = CachedArchive {
            metadata: execution::archive_source_metadata(&path).expect("source metadata"),
            compressed: Bytes::from_static(b"cached compressed bytes"),
        };
        protocol::write_private_file_atomic(&path, b"bbbb").expect("replacement events");

        let prepared = prepare_archive(&path, Some(cached)).expect("prepare archive");

        assert_ne!(
            prepared.compressed,
            Bytes::from_static(b"cached compressed bytes")
        );
        assert_eq!(prepared.metadata.raw_sha256, protocol::sha256_hex(b"bbbb"));
    }
}
