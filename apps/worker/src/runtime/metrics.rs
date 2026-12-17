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

    /// Take the latest sample for one heartbeat, dropping a sample that fails the
    /// protocol envelope validation instead of letting one bad reading close the WSS session.
    pub(crate) fn take_valid(&self) -> Option<protocol::WorkerMetricSample> {
        let sample = self
            .latest
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()?;
        match sample.validate() {
            Ok(()) => Some(sample),
            Err(error) => {
                tracing::warn!(%error, "dropping an invalid metric sample before heartbeat");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{CpuMetrics, DiskMetrics, MemoryMetrics, MetricScope};

    fn sample(interval_ms: u64) -> protocol::WorkerMetricSample {
        protocol::WorkerMetricSample {
            sample_seq: 1,
            sampled_at_ms: 10,
            interval_ms,
            scope: MetricScope::Host,
            cpu: CpuMetrics {
                usage_cores: Some(0.5),
                capacity_cores: Some(2.0),
            },
            memory: MemoryMetrics {
                used_bytes: Some(1),
                capacity_bytes: Some(2),
            },
            disk: DiskMetrics::default(),
        }
    }

    #[test]
    fn an_invalid_pending_metric_sample_is_dropped_not_attached_to_the_heartbeat() {
        let pending = PendingMetrics::default();
        pending.record(sample(protocol::MAX_METRIC_INTERVAL_MS + 1));
        assert!(
            pending.take_valid().is_none(),
            "a sample outside the envelope is omitted, not sent as a protocol error"
        );
        assert!(
            pending.take_valid().is_none(),
            "the invalid sample was consumed"
        );

        pending.record(sample(10));
        assert_eq!(
            pending.take_valid().map(|sample| sample.interval_ms),
            Some(10)
        );
    }
}
