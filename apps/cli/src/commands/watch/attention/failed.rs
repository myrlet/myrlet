//! Failed-Task candidate verification for the attention wait.

use std::collections::HashSet;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{SnapshotTaskSummary, TaskId, TaskReadResponse, TaskStatus};

use super::super::{is_not_found, runtime, TARGET_POLL_INTERVAL, TARGET_READ_CONCURRENCY};
use crate::output::WatchTerminal;
use crate::CliError;

/// Re-reads `failed` fleet candidates and matches only an authoritative terminal stamp
/// observed after the wait's Hub watermark.
///
/// A Task summary's `updatedAtMs` can change after termination (for example a later
/// ownership change), so a historical `failed` Task must not wake merely because its
/// summary was touched. Confirmed historical failures are cached for the wait, and
/// unverified candidates are retained across cycles with fair rotation so a large page of
/// candidates plus slow detail reads cannot permanently starve the last one.
#[derive(Default)]
pub(crate) struct FailedWatch {
    historical: HashSet<TaskId>,
    pending: Vec<TaskId>,
}

enum FailedCheck {
    New(WatchTerminal),
    Historical,
    Pending,
}

impl FailedWatch {
    pub(crate) async fn observe(
        &mut self,
        client: &Client,
        tasks: &[SnapshotTaskSummary],
        watermark: i64,
        deadline: Option<Instant>,
    ) -> Result<Vec<WatchTerminal>, CliError> {
        for task in tasks {
            if matches!(task.status, TaskStatus::Failed)
                && !self.historical.contains(&task.id)
                && !self.pending.contains(&task.id)
            {
                self.pending.push(task.id.clone());
            }
        }
        if self.pending.is_empty() {
            return Ok(Vec::new());
        }
        let ordered = std::mem::take(&mut self.pending);
        let cycle_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(cycle_end, |deadline| deadline.min(cycle_end));
        let mut results = stream::iter(ordered.into_iter().enumerate().map(
            |(index, task_id)| async move {
                let outcome = verify_failed(client, &task_id, watermark, end).await;
                (index, task_id, outcome)
            },
        ))
        .buffer_unordered(TARGET_READ_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
        results.sort_by_key(|(index, _, _)| *index);
        let mut matched = Vec::new();
        let mut next_pending = Vec::new();
        for (_, task_id, outcome) in results {
            match outcome? {
                FailedCheck::New(terminal) => matched.push(terminal),
                FailedCheck::Historical => {
                    self.historical.insert(task_id);
                }
                FailedCheck::Pending => next_pending.push(task_id),
            }
        }
        if !next_pending.is_empty() {
            let step = TARGET_READ_CONCURRENCY.min(next_pending.len()) % next_pending.len();
            next_pending.rotate_left(step);
        }
        self.pending = next_pending;
        Ok(matched)
    }
}

async fn verify_failed(
    client: &Client,
    task_id: &TaskId,
    watermark: i64,
    end: Instant,
) -> Result<FailedCheck, CliError> {
    if Instant::now() >= end {
        return Ok(FailedCheck::Pending);
    }
    match tokio::time::timeout_at(end, client.get_task(task_id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if matches!(task.status, TaskStatus::Failed) =>
        {
            match task.terminal_at_ms {
                Some(terminal_at_ms) if terminal_at_ms >= watermark => Ok(FailedCheck::New(
                    WatchTerminal::task(task.id.to_string(), task.status),
                )),
                Some(_) => Ok(FailedCheck::Historical),
                None => Ok(FailedCheck::Pending),
            }
        }
        Ok(Ok(_)) => Ok(FailedCheck::Pending),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(FailedCheck::Pending),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(FailedCheck::Pending),
    }
}
