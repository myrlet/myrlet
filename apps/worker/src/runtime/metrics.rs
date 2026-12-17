//! Latest resource-metric sample carried by the existing Worker heartbeat
//! (`worker-protocol.md#worker-resource-metrics`).
//!
//! The MetricsCollector samples at the fixed 10-second cadence; the latest sample since the
//! previous heartbeat rides along in `worker.heartbeat` as `metrics`. A failed or offline
//! observation leaves a gap: there is no pending queue, durable report path, or replay.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::RuntimeCore;
use crate::metrics::MetricsCollector;

impl RuntimeCore {
    /// Sample the execution boundary at the fixed cadence and keep only the latest sample
    /// until the next heartbeat carries it.
    pub(super) async fn run_metrics(self: Arc<Self>) {
        let mut collector = MetricsCollector::new(self.home.worker_dir(), "/");
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;
        let mut seq = 0u64;
        loop {
            tick.tick().await;
            let now = crate::now_ms();
            seq = (seq + 1).max(now.max(0) as u64);
            // An all-unsupported boundary is a gap, not an empty reading.
            let Some(sample) = collector.collect(seq, now) else {
                continue;
            };
            self.latest_metrics.record(sample);
        }
    }
}

/// The latest metric sample awaiting the next heartbeat.
#[derive(Default)]
pub(crate) struct PendingMetrics {
    latest: Mutex<Option<protocol::WorkerMetricSample>>,
}

impl PendingMetrics {
    /// Keep the newest sampled value, replacing any unsent older sample.
    pub(crate) fn record(&self, sample: protocol::WorkerMetricSample) {
        *self
            .latest
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sample);
    }

    /// Take the latest sample for one heartbeat, if any was sampled since the last one.
    pub(crate) fn take(&self) -> Option<protocol::WorkerMetricSample> {
        self.latest
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}
