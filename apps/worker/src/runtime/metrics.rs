//! A failed or offline observation leaves a gap. There is no replay work.
use super::RuntimeCore;
use crate::metrics::MetricsCollector;
use protocol::WorkerMetricsReportRequest;
use std::{sync::Arc, time::Duration};
use worker_sdk::reporting::ReportError;

impl RuntimeCore {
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
            let Some(connection) = self.session.connection_id() else {
                continue;
            };
            let request = WorkerMetricsReportRequest {
                samples: vec![sample],
            };
            match self.reporter.post_metrics(&connection, &request).await {
                Ok(_) => {}
                Err(ReportError::StaleWrite(_)) => self.stale_write(&connection),
                Err(error) => tracing::debug!(%error,"metric sample dropped"),
            }
        }
    }
}
