//! Fleet candidate selection and bounded authoritative verification reads.

use std::collections::HashMap;
use std::future::Future;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{SnapshotTaskSummary, TaskId, TaskReadResponse};

use super::super::{is_not_found, runtime, TARGET_READ_CONCURRENCY};
use crate::output::WatchTerminal;
use crate::CliError;

/// Pick Tasks whose settled count grew since the baseline, carrying each comparison baseline.
pub(in super::super) fn settled_candidates(
    tasks: &[SnapshotTaskSummary],
    baseline: &mut HashMap<TaskId, u32>,
) -> Vec<(TaskId, u32)> {
    let mut candidates = Vec::new();
    for task in tasks {
        match baseline.get(&task.id).copied() {
            Some(recorded) if task.rounds.settled > recorded => {
                candidates.push((task.id.clone(), recorded));
            }
            Some(_) => {}
            None if task.rounds.settled > 0 => {
                candidates.push((task.id.clone(), 0));
            }
            None => {
                baseline.insert(task.id.clone(), 0);
            }
        }
    }
    candidates
}

fn idle_candidates(tasks: &[SnapshotTaskSummary]) -> Vec<TaskId> {
    tasks
        .iter()
        .filter(|task| matches!(task.status, protocol::TaskStatus::Idle) && task.control_available)
        .map(|task| task.id.clone())
        .collect()
}

/// Verify candidates concurrently within the fan-out bound, preserving input order.
async fn verify_all<T, F, Fut>(
    candidates: Vec<T>,
    verify: F,
) -> Result<Vec<WatchTerminal>, CliError>
where
    F: Fn(T) -> Fut,
    Fut: Future<Output = Result<Option<WatchTerminal>, CliError>>,
{
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let mut results = stream::iter(
        candidates
            .into_iter()
            .enumerate()
            .map(|(index, candidate)| {
                let future = verify(candidate);
                async move { (index, future.await) }
            }),
    )
    .buffer_unordered(TARGET_READ_CONCURRENCY)
    .collect::<Vec<_>>()
    .await;
    results.sort_by_key(|(index, _)| *index);
    let mut matched = Vec::new();
    for (_, result) in results {
        if let Some(entry) = result? {
            matched.push(entry);
        }
    }
    Ok(matched)
}

pub(super) async fn observe_fleet_idle(
    client: &Client,
    tasks: &[SnapshotTaskSummary],
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    let candidates = idle_candidates(tasks);
    verify_all(candidates, |id| async move {
        verify_idle(client, &id, deadline).await
    })
    .await
}

async fn verify_idle(
    client: &Client,
    id: &TaskId,
    deadline: Option<Instant>,
) -> Result<Option<WatchTerminal>, CliError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Ok(None);
    }
    let end = super::super::poll_end(deadline);
    match tokio::time::timeout_at(end, client.get_task(id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if matches!(task.status, protocol::TaskStatus::Idle) && task.control_available =>
        {
            Ok(Some(WatchTerminal::task(task.id.to_string(), task.status)))
        }
        Ok(Ok(_)) => Ok(None),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(None),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(None),
    }
}

pub(super) async fn observe_fleet_round(
    client: &Client,
    tasks: &[SnapshotTaskSummary],
    number: u32,
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    let candidates: Vec<TaskId> = tasks
        .iter()
        .filter(|task| task.rounds.settled >= number)
        .map(|task| task.id.clone())
        .collect();
    verify_all(candidates, |id| async move {
        verify_round(client, &id, number, deadline).await
    })
    .await
}

async fn verify_round(
    client: &Client,
    id: &TaskId,
    number: u32,
    deadline: Option<Instant>,
) -> Result<Option<WatchTerminal>, CliError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Ok(None);
    }
    let end = super::super::poll_end(deadline);
    let read = tokio::time::timeout_at(end, client.round(id, number)).await;
    match read {
        Ok(Ok(detail)) if detail.summary.ended_at_ms.is_some() => {
            Ok(Some(WatchTerminal::round(id.to_string(), number)))
        }
        Ok(Ok(_)) => Ok(None),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(None),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(None),
    }
}

pub(in super::super) async fn observe_fleet_settled(
    client: &Client,
    candidates: Vec<(TaskId, u32)>,
    deadline: Option<Instant>,
) -> Result<Vec<WatchTerminal>, CliError> {
    verify_all(candidates, |(id, baseline)| async move {
        verify_settled(client, &id, baseline, deadline).await
    })
    .await
}

async fn verify_settled(
    client: &Client,
    id: &TaskId,
    baseline: u32,
    deadline: Option<Instant>,
) -> Result<Option<WatchTerminal>, CliError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Ok(None);
    }
    let end = super::super::poll_end(deadline);
    match tokio::time::timeout_at(end, client.get_task(id)).await {
        Ok(Ok(TaskReadResponse::Full { task, .. }))
            if task.archived_at_ms.is_none() && task.rounds.settled > baseline =>
        {
            Ok(Some(WatchTerminal::round(
                task.id.to_string(),
                task.rounds.settled,
            )))
        }
        Ok(Ok(_)) => Ok(None),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(None),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn verify_all_preserves_candidate_order_when_reads_complete_out_of_order() {
        let matched = verify_all(vec![1u8, 2, 3], |index| async move {
            if index == 1 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            Ok(Some(WatchTerminal::task(
                format!("task-{index}"),
                protocol::TaskStatus::Idle,
            )))
        })
        .await
        .unwrap();
        let ids: Vec<&str> = matched.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(ids, ["task-1", "task-2", "task-3"]);
    }
}
