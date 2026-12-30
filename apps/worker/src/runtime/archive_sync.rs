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
/// Global budget for compressed stdout retained across archive attempts. In-flight buffers are
/// separately bounded by `ARCHIVE_CONCURRENCY` and one archive's compressed size.
const ARCHIVE_CACHE_BUDGET_BYTES: usize = 2 * protocol::MAX_ARCHIVE_COMPRESSED_BYTES as usize;

type ArchiveFuture = Pin<Box<dyn Future<Output = ArchiveAttempt> + Send>>;

#[derive(Clone)]
struct CachedArchive {
    metadata: ArchiveMetadata,
    compressed: Bytes,
}

#[derive(Default)]
struct ArchiveSyncState {
    failures: u32,
    retry_after: Option<Instant>,
}

impl ArchiveSyncState {
    fn due(&self, now: Instant) -> bool {
        self.retry_after
            .is_none_or(|retry_after| now >= retry_after)
    }
}

struct CachedArchiveEntry {
    archive: CachedArchive,
    last_used: u64,
    active: bool,
}

struct ArchiveCache {
    limit: usize,
    used: usize,
    clock: u64,
    entries: HashMap<TaskId, CachedArchiveEntry>,
}

impl ArchiveCache {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            used: 0,
            clock: 0,
            entries: HashMap::new(),
        }
    }

    fn mark_active(&mut self, task_id: &TaskId) -> Option<CachedArchive> {
        let entry = self.entries.get_mut(task_id)?;
        entry.active = true;
        Some(entry.archive.clone())
    }

    fn complete(&mut self, task_id: &TaskId, cached: Option<CachedArchive>) {
        let Some(archive) = cached else {
            self.remove(task_id);
            return;
        };
        self.clock = self.clock.saturating_add(1);
        if let Some(entry) = self.entries.get_mut(task_id) {
            self.used = self.used.saturating_sub(entry.archive.compressed.len());
            self.used = self.used.saturating_add(archive.compressed.len());
            entry.archive = archive;
            entry.last_used = self.clock;
            entry.active = false;
        } else {
            self.used = self.used.saturating_add(archive.compressed.len());
            self.entries.insert(
                task_id.clone(),
                CachedArchiveEntry {
                    archive,
                    last_used: self.clock,
                    active: false,
                },
            );
        }
        self.evict_over_budget();
    }

    fn remove(&mut self, task_id: &TaskId) {
        if let Some(entry) = self.entries.remove(task_id) {
            self.used = self.used.saturating_sub(entry.archive.compressed.len());
        }
    }

    fn retain(&mut self, keep: impl Fn(&TaskId) -> bool) {
        self.entries.retain(|task_id, _| keep(task_id));
        self.used = self.entries.values().fold(0usize, |total, entry| {
            total.saturating_add(entry.archive.compressed.len())
        });
    }

    fn evict_over_budget(&mut self) {
        while self.used > self.limit {
            let Some(victim) = self
                .entries
                .iter()
                .filter(|(_, entry)| !entry.active)
                .min_by(|(left_id, left), (right_id, right)| {
                    left.last_used
                        .cmp(&right.last_used)
                        .then_with(|| left_id.cmp(right_id))
                })
                .map(|(task_id, _)| task_id.clone())
            else {
                break;
            };
            self.remove(&victim);
        }
    }

    #[cfg(test)]
    fn cached_len(&self, task_id: &TaskId) -> Option<usize> {
        self.entries
            .get(task_id)
            .map(|entry| entry.archive.compressed.len())
    }
}

struct ArchiveAttempt {
    task_id: TaskId,
    state: Option<ArchiveSyncState>,
    cached: Option<CachedArchive>,
}

impl ArchiveAttempt {
    fn waiting(
        task_id: TaskId,
        mut state: ArchiveSyncState,
        cached: Option<CachedArchive>,
        retry_in: Option<Duration>,
    ) -> Self {
        state.retry_after = retry_in.map(|delay| Instant::now() + delay);
        Self {
            task_id,
            state: Some(state),
            cached,
        }
    }

    fn retrying(
        task_id: TaskId,
        mut state: ArchiveSyncState,
        cached: Option<CachedArchive>,
        now: Instant,
    ) -> Self {
        state.failures = state.failures.saturating_add(1);
        let exponent = state.failures.saturating_sub(1).min(5);
        let delay = ARCHIVE_RETRY_BASE
            .saturating_mul(1u32 << exponent)
            .min(ARCHIVE_RETRY_MAX);
        state.retry_after = Some(now + delay);
        Self {
            task_id,
            state: Some(state),
            cached,
        }
    }

    fn finished(task_id: TaskId) -> Self {
        Self {
            task_id,
            state: None,
            cached: None,
        }
    }
}

impl RuntimeCore {
    // Separate from the control, file reporting and Slot-probe loops.
    pub(super) async fn run_archives(self: Arc<Self>) {
        let mut tick = tokio::time::interval(ARCHIVE_POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut states = HashMap::new();
        let mut cache = ArchiveCache::new(ARCHIVE_CACHE_BUDGET_BYTES);
        let mut in_flight_ids = HashSet::new();
        let mut in_flight = FuturesUnordered::<ArchiveFuture>::new();
        loop {
            let archive_ids = self.store.archive_ids();
            prune_removed_archives(&archive_ids, &mut states, &mut cache);
            if !self.shutting_down.load(Ordering::SeqCst) {
                while in_flight.len() < ARCHIVE_CONCURRENCY {
                    let Some(connection) = self.session.connection_id() else {
                        break;
                    };
                    let Some((entry, record, state, cached)) = self.next_due_archive(
                        &archive_ids,
                        &mut states,
                        &mut cache,
                        &in_flight_ids,
                        Instant::now(),
                    ) else {
                        break;
                    };
                    in_flight_ids.insert(record.task_id.clone());
                    in_flight.push(Box::pin(sync_archive(
                        Arc::clone(&self),
                        entry,
                        record,
                        connection,
                        state,
                        cached,
                    )));
                }
            }
            tokio::select! {
                _ = tick.tick() => {}
                Some(attempt) = in_flight.next(), if !in_flight.is_empty() => {
                    in_flight_ids.remove(&attempt.task_id);
                    let still_pending = self.store.get(&attempt.task_id).is_some_and(|record| {
                        record.finish_acked() && !record.archive_settled()
                    }) && self
                        .registry
                        .get(&attempt.task_id)
                        .is_none_or(|entry| !entry.archive_blocked.load(Ordering::Relaxed));
                    record_archive_attempt(
                        attempt.task_id,
                        attempt.state,
                        attempt.cached,
                        still_pending,
                        &mut states,
                        &mut cache,
                    );
                }
            }
        }
    }

    fn next_due_archive(
        &self,
        archive_ids: &[TaskId],
        states: &mut HashMap<TaskId, ArchiveSyncState>,
        cache: &mut ArchiveCache,
        in_flight: &HashSet<TaskId>,
        now: Instant,
    ) -> Option<(
        Arc<TaskEntry>,
        LocalTaskRecord,
        ArchiveSyncState,
        Option<CachedArchive>,
    )> {
        for task_id in archive_ids {
            if in_flight.contains(task_id) {
                continue;
            }
            if !archive_retry_due(states, task_id, now) {
                continue;
            }
            let entry = self.registry.entry(task_id);
            if entry.archive_blocked.load(Ordering::Relaxed) {
                states.remove(task_id);
                cache.remove(task_id);
                continue;
            }
            let Some(record) = self.store.get(task_id) else {
                states.remove(task_id);
                cache.remove(task_id);
                continue;
            };
            if record.archive_settled() || !record.finish_acked() {
                states.remove(task_id);
                cache.remove(task_id);
                continue;
            }
            let state = states.remove(task_id).unwrap_or_default();
            let cached = cache.mark_active(task_id);
            return Some((entry, record, state, cached));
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

fn archive_retry_due(
    states: &HashMap<TaskId, ArchiveSyncState>,
    task_id: &TaskId,
    now: Instant,
) -> bool {
    states.get(task_id).is_none_or(|state| state.due(now))
}

fn prune_removed_archives(
    archive_ids: &[TaskId],
    states: &mut HashMap<TaskId, ArchiveSyncState>,
    cache: &mut ArchiveCache,
) {
    states.retain(|task_id, _| archive_ids.binary_search(task_id).is_ok());
    cache.retain(|task_id| archive_ids.binary_search(task_id).is_ok());
}

fn record_archive_attempt(
    task_id: TaskId,
    state: Option<ArchiveSyncState>,
    cached: Option<CachedArchive>,
    still_pending: bool,
    states: &mut HashMap<TaskId, ArchiveSyncState>,
    cache: &mut ArchiveCache,
) {
    if still_pending {
        if let Some(state) = state {
            states.insert(task_id.clone(), state);
            cache.complete(&task_id, cached);
            return;
        }
    } else {
        states.remove(&task_id);
    }
    cache.remove(&task_id);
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
    state: ArchiveSyncState,
    cached: Option<CachedArchive>,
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
                ArchiveAttempt::retrying(task_id, state, None, Instant::now())
            };
        }
        Err(error) => {
            tracing::warn!(task=%record.task_id,%error,"archive compression task failed");
            return ArchiveAttempt::retrying(task_id, state, None, Instant::now());
        }
    };
    if archive.metadata.raw_length < parsed {
        return ArchiveAttempt::waiting(task_id, state, Some(archive), Some(ARCHIVE_POLL));
    }
    let metadata = archive.metadata.clone();
    let compressed = archive.compressed.clone();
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
                ArchiveAttempt::retrying(task_id, state, Some(archive), Instant::now())
            }
        }
        Ok(receipt) => {
            tracing::warn!(
                task = %record.task_id,
                ?receipt,
                "archive receipt did not confirm the upload"
            );
            ArchiveAttempt::retrying(task_id, state, Some(archive), Instant::now())
        }
        Err(ReportError::StaleWrite(_)) => {
            core.stale_write(&connection_id);
            ArchiveAttempt::waiting(task_id, state, Some(archive), None)
        }
        Err(error) => {
            if error.is_retryable() {
                tracing::warn!(task=%record.task_id,%error,"archive not confirmed, preserving source");
                ArchiveAttempt::retrying(task_id, state, Some(archive), Instant::now())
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

    #[test]
    fn retry_backoff_is_checked_by_task_id_before_record_selection() {
        let retrying = task_id(1);
        let now = Instant::now();
        let retry_after = now + ARCHIVE_POLL;
        let states = HashMap::from([(
            retrying.clone(),
            ArchiveSyncState {
                failures: 2,
                retry_after: Some(retry_after),
            },
        )]);

        assert!(!archive_retry_due(&states, &retrying, now));
        assert_eq!(
            states.get(&retrying).map(|state| state.failures),
            Some(2),
            "backoff eligibility must be checked without discarding state"
        );
        assert!(archive_retry_due(&states, &retrying, retry_after));
    }

    fn task_id(index: u8) -> TaskId {
        TaskId::new(format!("00000000000000{index:02}")).expect("Task ID")
    }

    fn cached(bytes: &'static [u8]) -> CachedArchive {
        CachedArchive {
            metadata: ArchiveMetadata {
                raw_length: bytes.len() as u64,
                raw_sha256: protocol::sha256_hex(bytes),
            },
            compressed: Bytes::from_static(bytes),
        }
    }

    #[test]
    fn cache_evicts_the_oldest_inactive_entry_when_over_budget() {
        let mut cache = ArchiveCache::new(8);
        let first = task_id(1);
        let second = task_id(2);
        let third = task_id(3);

        cache.complete(&first, Some(cached(b"1111")));
        cache.complete(&second, Some(cached(b"2222")));
        cache.complete(&third, Some(cached(b"3333")));

        assert_eq!(cache.cached_len(&first), None);
        assert_eq!(cache.cached_len(&second), Some(4));
        assert_eq!(cache.cached_len(&third), Some(4));
        assert_eq!(cache.used, 8);
    }

    #[test]
    fn cache_drops_over_budget_bytes_without_evicting_active_entries() {
        let mut cache = ArchiveCache::new(8);
        let active = task_id(1);
        let overflow = task_id(2);

        cache.complete(&active, Some(cached(b"1111")));
        assert!(cache.mark_active(&active).is_some());
        cache.complete(&overflow, Some(cached(b"222222")));

        assert_eq!(cache.cached_len(&active), Some(4));
        assert_eq!(cache.cached_len(&overflow), None);
        assert_eq!(cache.used, 4);
    }

    #[test]
    fn record_archive_attempt_keeps_retry_metadata_when_cache_is_full() {
        let mut cache = ArchiveCache::new(4);
        let active = task_id(1);
        let retrying = task_id(2);
        let mut states = HashMap::new();

        cache.complete(&active, Some(cached(b"1111")));
        assert!(cache.mark_active(&active).is_some());
        record_archive_attempt(
            retrying.clone(),
            Some(ArchiveSyncState {
                failures: 2,
                retry_after: None,
            }),
            Some(cached(b"2222")),
            true,
            &mut states,
            &mut cache,
        );

        assert_eq!(states.get(&retrying).map(|state| state.failures), Some(2));
        assert_eq!(cache.cached_len(&retrying), None);
        assert_eq!(cache.cached_len(&active), Some(4));
        assert_eq!(cache.used, 4);
    }

    #[test]
    fn archive_removal_releases_cache_accounting() {
        let mut cache = ArchiveCache::new(8);
        let first = task_id(1);
        let second = task_id(2);
        let mut states = HashMap::new();

        cache.complete(&first, Some(cached(b"1111")));
        cache.complete(&second, Some(cached(b"2222")));
        record_archive_attempt(first.clone(), None, None, false, &mut states, &mut cache);
        assert_eq!(cache.cached_len(&first), None);
        assert_eq!(cache.used, 4);

        prune_removed_archives(&[], &mut states, &mut cache);
        assert_eq!(cache.cached_len(&second), None);
        assert_eq!(cache.used, 0);
    }
}
