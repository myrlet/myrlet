//! Background Worker resource-metric task.
//!
//! The task samples on its own cadence, persists every observation in the durable spool, and
//! offers pending samples to the Hub whenever a current connection token exists. It shares
//! only the short-lived session-token lock with Task coordination: a slow or unavailable
//! sampler or reporting channel can delay metric delivery, never heartbeats, claims,
//! cancellation, Finish, or the Progress/Result/Activity report loop.

use std::sync::Arc;

use protocol::WorkerMetricsReportRequest;

use super::RuntimeCore;
use crate::metrics::{
    MetricsCollector, MetricsSpool, RecordOutcome, FLUSH_INTERVAL, MAX_REPORT_BATCH,
    SAMPLE_INTERVAL,
};
use crate::reporting::ReportError;

impl RuntimeCore {
    /// Run until shutdown: sample every cadence, flush pending samples on every flush tick.
    pub(super) async fn run_metrics(self: Arc<Self>) {
        let path = self.home.worker_metrics_spool();
        let mut spool = match MetricsSpool::open(&path) {
            Ok(spool) => spool,
            Err(error) => {
                // A corrupt or unusable spool must not reset the persistent sequence and
                // collide with stored samples, and it must not affect Task coordination.
                tracing::error!(
                    %error,
                    path = %path.display(),
                    "metric spool is unusable; resource sampling is disabled until it is repaired"
                );
                return;
            }
        };
        let mut collector = MetricsCollector::new(self.home.worker_dir(), "/");
        let mut sample_tick = tokio::time::interval(SAMPLE_INTERVAL);
        sample_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Tokio's first interval tick is immediate; wait one full cadence before sampling.
        sample_tick.tick().await;
        let mut flush_tick = tokio::time::interval(FLUSH_INTERVAL);
        flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = sample_tick.tick() => {
                    let sample = collector.collect(spool.next_sample_seq(), crate::now_ms());
                    match spool.record(sample) {
                        Ok(RecordOutcome::Recorded) => {}
                        Ok(RecordOutcome::Dropped) => tracing::warn!(
                            dropped = spool.dropped_samples(),
                            "metric spool is full; the newest sample was dropped, not an older one"
                        ),
                        Ok(RecordOutcome::Rejected) => tracing::warn!(
                            rejected = spool.rejected_samples(),
                            "an invalid metric sample was dropped before it could poison a batch"
                        ),
                        Err(error) => {
                            tracing::error!(%error, "a metric sample could not be saved")
                        }
                    }
                }
                _ = flush_tick.tick() => self.flush_metrics(&mut spool).await,
            }
        }
    }

    /// Offer the oldest pending samples to the Hub in bounded batches.
    async fn flush_metrics(&self, spool: &mut MetricsSpool) {
        let Some(connection_id) = self.session.connection_id() else {
            return;
        };
        loop {
            let batch = spool.pending_batch(MAX_REPORT_BATCH);
            if batch.is_empty() {
                return;
            }
            let batch_was_full = batch.len() == MAX_REPORT_BATCH;
            let request = WorkerMetricsReportRequest { samples: batch };
            match self.reporter.post_metrics(&connection_id, &request).await {
                Ok(receipt) => {
                    // One atomic update: remove every settled sample and count only the
                    // sequences the Hub rejected as conflicting. Accepted and idempotent
                    // duplicates are settled without inflating `rejectedSamples`.
                    if let Err(error) = spool.settle(&request.samples, &receipt.conflicts) {
                        tracing::error!(%error, "acknowledged metric samples could not be removed");
                        return;
                    }
                    if !receipt.conflicts.is_empty() {
                        tracing::error!(
                            conflicts = ?receipt.conflicts,
                            "the Hub rejected metric sequences whose stored content differs"
                        );
                    }
                    if !batch_was_full {
                        return;
                    }
                }
                Err(ReportError::StaleWrite(_)) => {
                    self.stale_write(&connection_id);
                    return;
                }
                Err(error) if is_permanent_batch_rejection(&error) => {
                    tracing::error!(
                        %error,
                        samples = request.samples.len(),
                        "the Hub permanently rejected a metric batch; dropping it"
                    );
                    if let Err(error) = spool.reject(&request.samples) {
                        tracing::error!(%error, "rejected metric samples could not be removed");
                        return;
                    }
                }
                Err(error) => {
                    // Keep the spool; reconnect or the next flush retries in sequence.
                    tracing::debug!(%error, "metric reporting deferred");
                    return;
                }
            }
        }
    }
}

/// A malformed request cannot succeed on retry, so that batch is dropped explicitly. A
/// credential or transport failure keeps the spool untouched.
fn is_permanent_batch_rejection(error: &ReportError) -> bool {
    matches!(error, ReportError::Response { status: 400, .. })
}
