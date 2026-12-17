//! Latest in-memory Worker resource metric snapshot per connected Worker.
//!
//! The Hub keeps only the latest sample per connected Worker, supplied by the Worker's
//! heartbeat (or the lightweight liveness envelope carrying it). There is no persistent
//! metric store, history route, or retention sweep. A Hub restart may temporarily show
//! metrics as `neverReported` until the next heartbeat; historical samples are never
//! reconstructed or replayed.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use protocol::{WorkerId, WorkerMetricSample, WorkerMetricSampleRecord};

/// The latest metric sample accepted from each currently connected Worker.
#[derive(Default)]
pub struct MetricSnapshots {
    latest: Mutex<HashMap<WorkerId, WorkerMetricSampleRecord>>,
}

impl MetricSnapshots {
    /// Record one sample from `worker_id`, accepted at Hub time `now_ms`.
    ///
    /// A sample whose `sampleSeq` is not newer than the stored one for that Worker is
    /// ignored, so a delayed heartbeat cannot move the latest snapshot backwards.
    pub fn record(&self, worker_id: WorkerId, sample: WorkerMetricSample, now_ms: i64) {
        let mut guard = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        let replace = match guard.get(&worker_id) {
            None => true,
            Some(existing) => sample.sample_seq > existing.sample.sample_seq,
        };
        if replace {
            guard.insert(
                worker_id,
                WorkerMetricSampleRecord {
                    sample,
                    accepted_at_ms: now_ms,
                },
            );
        }
    }

    /// The latest sample for one Worker, if any has been reported on its current connection.
    pub fn latest(&self, worker_id: &WorkerId) -> Option<WorkerMetricSampleRecord> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(worker_id)
            .cloned()
    }

    /// The latest sample for every Worker that has reported one.
    pub fn all(&self) -> HashMap<WorkerId, WorkerMetricSampleRecord> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Drop a Worker's snapshot when its connection ends or is replaced.
    pub fn forget(&self, worker_id: &WorkerId) {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(worker_id);
    }
}
