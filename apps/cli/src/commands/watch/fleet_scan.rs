//! Bounded paginated visible-fleet scanning and the Hub-time wait watermark.

use std::time::Duration;

use tokio::time::Instant;

use client::Client;
use protocol::{SnapshotTaskSummary, TaskArchiveFilter, TaskListQuery};

use super::{pause, runtime, Backoff, TARGET_POLL_INTERVAL};
use crate::CliError;

/// One bounded page read while walking the visible fleet.
pub(super) struct TaskPage {
    pub tasks: Vec<SnapshotTaskSummary>,
    pub complete: bool,
}

pub(super) enum TaskStep {
    Page(TaskPage),
    Retry,
}

/// Preserves pagination progress across retries and transient read failures.
#[derive(Default)]
pub(super) struct TaskScan {
    next_cursor: Option<String>,
}

impl TaskScan {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) async fn next_step(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<TaskStep, CliError> {
        let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
        let query = TaskListQuery {
            archived: TaskArchiveFilter::Exclude,
            cursor: self.next_cursor.clone(),
            ..Default::default()
        };
        let read = tokio::time::timeout_at(end, client.list_tasks(&query)).await;
        let page = match read {
            Ok(Ok(page)) => page,
            Ok(Err(error)) if error.is_retryable() => return Ok(TaskStep::Retry),
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(CliError::Timeout);
                }
                return Ok(TaskStep::Retry);
            }
        };
        let repeated_cursor = match (&self.next_cursor, &page.next_cursor) {
            (Some(current), Some(next)) => current == next,
            _ => false,
        };
        let complete = page.next_cursor.is_none() || repeated_cursor;
        self.next_cursor = if complete { None } else { page.next_cursor };
        Ok(TaskStep::Page(TaskPage {
            tasks: page.tasks,
            complete,
        }))
    }
}

pub(super) async fn hub_watermark(
    client: &Client,
    deadline: Option<Instant>,
) -> Result<i64, CliError> {
    let mut backoff = Backoff::new();
    loop {
        let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
        match tokio::time::timeout_at(end, client.stats()).await {
            Ok(Ok(stats)) => return Ok(stats.generated_at_ms),
            Ok(Err(error)) if error.is_retryable() => {
                if pause(deadline, backoff.take()).await.is_err() {
                    return Err(CliError::Timeout);
                }
            }
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Err(CliError::Timeout);
                }
                if pause(deadline, backoff.take()).await.is_err() {
                    return Err(CliError::Timeout);
                }
            }
        }
    }
}
