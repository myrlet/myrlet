//! Durable, bounded Worker metric spool.
//!
//! `worker/metrics-spool.json` holds the persistent `sampleSeq` counter and the samples the
//! Hub has not yet accepted. Every mutation is written atomically with `0600` permissions, so
//! a crash before acknowledgement replays the same sequence and payload. The spool is bounded:
//! when full, a newly collected sample is dropped with a persisted counter and a log line;
//! an already-spooled sample is never discarded or coalesced to make room.

use std::collections::HashSet;
use std::path::PathBuf;

use protocol::{verify_private_file, write_private_file_atomic, PathError, WorkerMetricSample};
use serde::{Deserialize, Serialize};

/// Maximum unacknowledged samples kept on disk (one hour at the 10-second cadence).
pub const MAX_SPOOL_SAMPLES: usize = 360;
/// Maximum accepted spool file size.
const MAX_SPOOL_BYTES: u64 = 1024 * 1024;

/// The outcome of collecting one sample into the spool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordOutcome {
    /// The sample is durable and pending delivery.
    Recorded,
    /// The spool was full; this new sample was dropped and counted.
    Dropped,
    /// The sample failed protocol validation; it was dropped and counted.
    Rejected,
}

/// Durable spool state. It is the only owner of the persistent sequence counter.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SpoolState {
    next_sample_seq: u64,
    samples: Vec<WorkerMetricSample>,
    /// Samples dropped because the spool was full. Preserved for observability.
    #[serde(default)]
    dropped_samples: u64,
    /// Samples permanently rejected locally or by the Hub.
    #[serde(default)]
    rejected_samples: u64,
}

impl Default for SpoolState {
    fn default() -> Self {
        Self {
            next_sample_seq: 1,
            samples: Vec::new(),
            dropped_samples: 0,
            rejected_samples: 0,
        }
    }
}

/// One open, durable metric spool.
pub struct MetricsSpool {
    path: PathBuf,
    state: SpoolState,
}

impl MetricsSpool {
    /// Open the spool, or create an empty state when the file does not exist.
    ///
    /// An unreadable, oversized, corrupt, or permissively-moded file fails closed; the caller
    /// disables metric collection rather than reset the persistent sequence and collide with
    /// already stored samples.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, SpoolError> {
        let path = path.into();
        if !path.exists() {
            return Ok(Self {
                path,
                state: SpoolState::default(),
            });
        }
        verify_private_file(&path)?;
        let length = std::fs::metadata(&path)
            .map_err(|source| SpoolError::Io {
                path: path.clone(),
                source,
            })?
            .len();
        if length > MAX_SPOOL_BYTES {
            return Err(SpoolError::TooLarge { bytes: length });
        }
        let bytes = std::fs::read(&path).map_err(|source| SpoolError::Io {
            path: path.clone(),
            source,
        })?;
        let state: SpoolState = serde_json::from_slice(&bytes)?;
        let mut seen = HashSet::with_capacity(state.samples.len());
        for sample in &state.samples {
            if !seen.insert(sample.sample_seq) {
                return Err(SpoolError::Corrupt(format!(
                    "duplicate pending sampleSeq {}",
                    sample.sample_seq
                )));
            }
            if sample.sample_seq >= state.next_sample_seq {
                return Err(SpoolError::Corrupt(format!(
                    "pending sampleSeq {} is not below nextSampleSeq {}",
                    sample.sample_seq, state.next_sample_seq
                )));
            }
            sample
                .validate()
                .map_err(|error| SpoolError::Corrupt(error.to_string()))?;
        }
        if state.samples.len() > MAX_SPOOL_SAMPLES {
            return Err(SpoolError::Corrupt(format!(
                "spool holds {} samples, maximum is {MAX_SPOOL_SAMPLES}",
                state.samples.len()
            )));
        }
        Ok(Self { path, state })
    }

    /// The sequence the next collected sample will receive.
    pub fn next_sample_seq(&self) -> u64 {
        self.state.next_sample_seq
    }

    /// Persist one collected sample, assigning the next persistent sequence.
    ///
    /// The sequence advances even when the sample is invalid or the spool is full, so a gap is
    /// explicit and a dropped observation is never later confused with a stored one. Every
    /// mutation is committed only after the replacement state is durable.
    pub fn record(&mut self, mut sample: WorkerMetricSample) -> Result<RecordOutcome, SpoolError> {
        let mut next = self.state.clone();
        sample.sample_seq = next.next_sample_seq;
        next.next_sample_seq = next.next_sample_seq.saturating_add(1);
        if sample.validate().is_err() {
            next.rejected_samples = next.rejected_samples.saturating_add(1);
            self.commit(next)?;
            return Ok(RecordOutcome::Rejected);
        }
        if next.samples.len() >= MAX_SPOOL_SAMPLES {
            next.dropped_samples = next.dropped_samples.saturating_add(1);
            self.commit(next)?;
            return Ok(RecordOutcome::Dropped);
        }
        next.samples.push(sample);
        self.commit(next)?;
        Ok(RecordOutcome::Recorded)
    }

    /// The oldest pending samples, in report order.
    pub fn pending_batch(&self, limit: usize) -> Vec<WorkerMetricSample> {
        self.state.samples.iter().take(limit).cloned().collect()
    }

    /// Settle one successful receipt in a single atomic update.
    ///
    /// Every sent sample is removed. Accepted and idempotent-duplicate samples are not
    /// counted; only sequences the Hub rejected because their stored content conflicts are
    /// added to `rejected_samples`. Counting happens in the same persisted commit that drops
    /// the samples, so a reopen observes both effects together. A conflicting sequence is
    /// counted at most once, and only while it is still pending, so duplicate conflict IDs
    /// and a replayed settlement of an already-removed batch cannot inflate the counter.
    pub fn settle(
        &mut self,
        sent: &[WorkerMetricSample],
        conflicts: &[u64],
    ) -> Result<(), SpoolError> {
        let mut next = self.state.clone();
        let sent_seqs: HashSet<u64> = sent.iter().map(|sample| sample.sample_seq).collect();
        // The receipt only names sequences from this batch; ignore anything else so a
        // malformed receipt can never inflate the rejection count.
        let conflict_seqs: HashSet<u64> = conflicts
            .iter()
            .copied()
            .filter(|sequence| sent_seqs.contains(sequence))
            .collect();
        // Count the pending samples this settlement actually removes. A repeated conflict ID
        // or a replay after removal finds nothing to count.
        let rejected = next
            .samples
            .iter()
            .filter(|sample| conflict_seqs.contains(&sample.sample_seq))
            .count() as u64;
        next.rejected_samples = next.rejected_samples.saturating_add(rejected);
        retain_unsent(&mut next.samples, &sent_seqs);
        self.commit(next)
    }

    /// Remove samples the Hub permanently rejected; counted separately from overflow drops.
    pub fn reject(&mut self, sent: &[WorkerMetricSample]) -> Result<(), SpoolError> {
        let mut next = self.state.clone();
        next.rejected_samples = next.rejected_samples.saturating_add(sent.len() as u64);
        let sent_seqs: HashSet<u64> = sent.iter().map(|sample| sample.sample_seq).collect();
        retain_unsent(&mut next.samples, &sent_seqs);
        self.commit(next)
    }

    /// Samples dropped because the spool was full.
    pub fn dropped_samples(&self) -> u64 {
        self.state.dropped_samples
    }

    /// Samples permanently rejected by the Hub.
    pub fn rejected_samples(&self) -> u64 {
        self.state.rejected_samples
    }

    fn commit(&mut self, next: SpoolState) -> Result<(), SpoolError> {
        let bytes = serde_json::to_vec(&next)?;
        write_private_file_atomic(&self.path, &bytes)?;
        self.state = next;
        Ok(())
    }
}

fn retain_unsent(samples: &mut Vec<WorkerMetricSample>, sent: &HashSet<u64>) {
    samples.retain(|sample| !sent.contains(&sample.sample_seq));
}

#[derive(Debug, thiserror::Error)]
pub enum SpoolError {
    #[error("metric spool {path:?} could not be read or written: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Path(#[from] PathError),
    #[error("metric spool is not valid JSON")]
    Json(#[from] serde_json::Error),
    #[error("metric spool is {bytes} bytes, maximum is {MAX_SPOOL_BYTES}")]
    TooLarge { bytes: u64 },
    #[error("metric spool is corrupt: {0}")]
    Corrupt(String),
}

/// Test the bounded spool without constructing a runtime.
#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{CpuMetrics, DiskMetrics, MemoryMetrics, MetricScope};

    fn sample(seq: u64) -> WorkerMetricSample {
        WorkerMetricSample {
            sample_seq: seq,
            sampled_at_ms: 1_000,
            interval_ms: 10_000,
            scope: MetricScope::Container,
            cpu: CpuMetrics::default(),
            memory: MemoryMetrics::default(),
            disk: DiskMetrics::default(),
        }
    }

    fn spool() -> (tempfile::TempDir, PathBuf, MetricsSpool) {
        let directory = tempfile::tempdir().unwrap();
        // The real Worker home is private; let `open` create and verify the 0700 parent.
        let path = directory.path().join("worker").join("metrics-spool.json");
        let spool = MetricsSpool::open(path.clone()).unwrap();
        (directory, path, spool)
    }

    #[test]
    fn the_sequence_and_pending_samples_survive_reopen() {
        let (_directory, path, mut spool) = spool();
        assert_eq!(spool.next_sample_seq(), 1);
        assert_eq!(spool.record(sample(0)).unwrap(), RecordOutcome::Recorded);
        assert_eq!(spool.next_sample_seq(), 2);
        assert_eq!(spool.record(sample(0)).unwrap(), RecordOutcome::Recorded);
        assert_eq!(spool.pending_batch(10).len(), 2);
        assert_eq!(spool.pending_batch(10)[1].sample_seq, 2);

        let reopened = MetricsSpool::open(&path).unwrap();
        assert_eq!(reopened.next_sample_seq(), 3);
        assert_eq!(reopened.pending_batch(10).len(), 2);
        assert_eq!(reopened.pending_batch(10)[0].sample_seq, 1);
    }

    #[test]
    fn acknowledgement_removes_only_the_sent_samples() {
        let (_directory, path, mut spool) = spool();
        for _ in 0..3 {
            spool.record(sample(0)).unwrap();
        }
        let sent = spool.pending_batch(2);
        spool.settle(&sent, &[]).unwrap();
        assert_eq!(spool.pending_batch(10).len(), 1);
        assert_eq!(
            spool.rejected_samples(),
            0,
            "accepted samples are not rejected"
        );
        let reopened = MetricsSpool::open(&path).unwrap();
        assert_eq!(reopened.pending_batch(10)[0].sample_seq, 3);
        assert_eq!(reopened.next_sample_seq(), 4);
    }

    #[test]
    fn a_mixed_receipt_counts_only_conflicts_and_survives_reopen() {
        let (_directory, path, mut spool) = spool();
        for _ in 0..3 {
            spool.record(sample(0)).unwrap();
        }
        let sent = spool.pending_batch(10);
        // One accepted sample, one idempotent duplicate, and one conflicting sequence.
        spool.settle(&sent, &[2]).unwrap();
        assert!(
            spool.pending_batch(10).is_empty(),
            "every sent sample settled"
        );
        assert_eq!(spool.rejected_samples(), 1);
        // A conflict outside the batch is ignored, not counted.
        spool.settle(&sent, &[99]).unwrap();
        assert_eq!(spool.rejected_samples(), 1);

        // Reopening the spool observes the settled rejection and the empty pending set.
        let reopened = MetricsSpool::open(&path).unwrap();
        assert_eq!(reopened.rejected_samples(), 1);
        assert!(reopened.pending_batch(10).is_empty());
    }

    #[test]
    fn an_idempotent_duplicate_receipt_never_counts_as_rejection() {
        let (_directory, path, mut spool) = spool();
        for _ in 0..2 {
            spool.record(sample(0)).unwrap();
        }
        let sent = spool.pending_batch(2);
        // The Hub reports both samples as unchanged duplicates.
        spool.settle(&sent, &[]).unwrap();
        // A replay of the same receipt (as after a lost acknowledgement) is still not a
        // rejection and does not double-count.
        spool.settle(&sent, &[]).unwrap();
        assert_eq!(spool.rejected_samples(), 0);
        assert_eq!(MetricsSpool::open(&path).unwrap().rejected_samples(), 0);
    }

    #[test]
    fn duplicate_conflict_ids_are_counted_once() {
        let (_directory, path, mut spool) = spool();
        for _ in 0..2 {
            spool.record(sample(0)).unwrap();
        }
        let sent = spool.pending_batch(2);
        // The same conflicting sequence named three times is one rejected sample.
        spool.settle(&sent, &[2, 2, 2]).unwrap();
        assert!(spool.pending_batch(10).is_empty());
        assert_eq!(spool.rejected_samples(), 1);
        assert_eq!(MetricsSpool::open(&path).unwrap().rejected_samples(), 1);
    }

    #[test]
    fn replaying_a_conflicting_settlement_does_not_count_again() {
        let (_directory, path, mut spool) = spool();
        for _ in 0..2 {
            spool.record(sample(0)).unwrap();
        }
        let sent = spool.pending_batch(2);
        spool.settle(&sent, &[1]).unwrap();
        assert_eq!(spool.rejected_samples(), 1);
        // A lost acknowledgement replays the same receipt after the sample was removed.
        spool.settle(&sent, &[1]).unwrap();
        assert_eq!(spool.rejected_samples(), 1);
        assert_eq!(MetricsSpool::open(&path).unwrap().rejected_samples(), 1);
    }

    #[test]
    fn a_full_spool_drops_only_the_new_sample_and_advances_the_sequence() {
        let (_directory, _path, mut spool) = spool();
        for _ in 0..MAX_SPOOL_SAMPLES {
            assert_eq!(spool.record(sample(0)).unwrap(), RecordOutcome::Recorded);
        }
        let oldest = spool.pending_batch(1)[0].clone();
        assert_eq!(spool.record(sample(0)).unwrap(), RecordOutcome::Dropped);
        assert_eq!(spool.dropped_samples(), 1);
        assert_eq!(
            spool.pending_batch(MAX_SPOOL_SAMPLES).len(),
            MAX_SPOOL_SAMPLES
        );
        // No already-spooled sample was discarded or coalesced.
        assert_eq!(spool.pending_batch(1)[0], oldest);
        assert_eq!(
            spool.next_sample_seq(),
            MAX_SPOOL_SAMPLES as u64 + 2,
            "the dropped observation leaves an explicit gap"
        );
    }

    #[test]
    fn a_permanent_rejection_is_counted() {
        let (_directory, _path, mut spool) = spool();
        spool.record(sample(0)).unwrap();
        let sent = spool.pending_batch(1);
        spool.reject(&sent).unwrap();
        assert!(spool.pending_batch(10).is_empty());
        assert_eq!(spool.rejected_samples(), 1);
    }

    #[test]
    fn an_invalid_sample_is_isolated_and_consumes_only_its_sequence() {
        let (_directory, path, mut spool) = spool();
        let mut invalid = sample(0);
        invalid.interval_ms = 0;
        assert_eq!(spool.record(invalid).unwrap(), RecordOutcome::Rejected);
        assert!(spool.pending_batch(10).is_empty());
        assert_eq!(spool.rejected_samples(), 1);
        assert_eq!(spool.next_sample_seq(), 2);

        assert_eq!(spool.record(sample(0)).unwrap(), RecordOutcome::Recorded);
        assert_eq!(spool.pending_batch(10)[0].sample_seq, 2);
        let reopened = MetricsSpool::open(&path).unwrap();
        assert_eq!(reopened.next_sample_seq(), 3);
        assert_eq!(reopened.rejected_samples(), 1);
        assert_eq!(reopened.pending_batch(10).len(), 1);
    }

    #[test]
    fn a_failed_persist_leaves_the_in_memory_state_matching_disk() {
        use std::os::unix::fs::PermissionsExt;

        let (directory, path, mut spool) = spool();
        spool.record(sample(0)).unwrap();
        let worker = path.parent().expect("worker directory");
        std::fs::set_permissions(worker, std::fs::Permissions::from_mode(0o500)).unwrap();
        assert!(spool.record(sample(0)).is_err());
        assert_eq!(spool.next_sample_seq(), 2);
        assert_eq!(spool.pending_batch(10).len(), 1);

        std::fs::set_permissions(worker, std::fs::Permissions::from_mode(0o700)).unwrap();
        let reopened = MetricsSpool::open(&path).unwrap();
        assert_eq!(reopened.next_sample_seq(), 2);
        assert_eq!(reopened.pending_batch(10).len(), 1);
        drop(directory);
    }

    #[test]
    fn a_corrupt_or_oversized_spool_fails_closed() {
        let directory = tempfile::tempdir().unwrap();
        let worker = directory.path().join("worker");
        std::fs::create_dir(&worker).unwrap();
        std::fs::set_permissions(&worker, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();

        let path = worker.join("metrics-spool.json");
        std::fs::write(&path, b"{not json").unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
        assert!(matches!(
            MetricsSpool::open(&path),
            Err(SpoolError::Json(_))
        ));

        let path = worker.join("large.json");
        std::fs::write(&path, vec![b' '; MAX_SPOOL_BYTES as usize + 1]).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
        assert!(matches!(
            MetricsSpool::open(&path),
            Err(SpoolError::TooLarge { .. })
        ));
    }
}
