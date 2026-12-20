//! Worker connectivity and approval polling for `watch --until attention`.

use tokio::time::Instant;

use client::Client;
use protocol::WatchWorkerTracker;

use super::{runtime, TARGET_POLL_INTERVAL};
use crate::output::WatchWorkerEvent;
use crate::CliError;

/// One authoritative Worker-list poll.
pub(super) enum WorkerStep {
    Ready(Vec<WatchWorkerEvent>),
    Retry,
    TimedOut,
}

/// Tracks the first successful Worker list as a baseline and reports later transitions.
pub(super) struct WorkerWatch {
    tracker: WatchWorkerTracker,
}

impl WorkerWatch {
    pub(super) fn new() -> Self {
        Self {
            tracker: WatchWorkerTracker::new(),
        }
    }

    pub(super) async fn poll(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<WorkerStep, CliError> {
        let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
        let workers = match tokio::time::timeout_at(end, client.list_workers()).await {
            Ok(Ok(response)) => response.workers,
            Ok(Err(error)) if error.is_retryable() => return Ok(WorkerStep::Retry),
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                return Ok(
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        WorkerStep::TimedOut
                    } else {
                        WorkerStep::Retry
                    },
                );
            }
        };
        let events = self.tracker.observe(&workers);
        Ok(WorkerStep::Ready(events))
    }
}
