//! Authoritative checks that confirm replayed stream hints.

use tokio::time::Instant;

use client::Client;
use protocol::{TaskId, TaskRecord, TaskStatus, WorkerApprovalStatus, WorkerId};

use super::super::{is_not_found, runtime};
use crate::output::{WatchTerminal, WatchWorkerEvent, WatchWorkerEventKind};
use crate::CliError;

/// Result of one authoritative check; transient failure leaves the event unresolved.
pub(crate) enum Check<T> {
    Resolved(T),
    Unresolved,
}
async fn read_task(
    client: &Client,
    task_id: &TaskId,
    end: Instant,
) -> Result<Check<Option<TaskRecord>>, CliError> {
    if Instant::now() >= end {
        return Ok(Check::Unresolved);
    }
    match tokio::time::timeout_at(end, client.get_task(task_id)).await {
        Ok(Ok(protocol::TaskReadResponse::Full { task, .. })) => Ok(Check::Resolved(Some(task))),
        Ok(Err(error)) if error.is_retryable() || is_not_found(&error) => Ok(Check::Unresolved),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => Ok(Check::Unresolved),
    }
}

pub(crate) async fn failed_task(
    client: &Client,
    task_id: &TaskId,
    end: Instant,
) -> Result<Check<Option<WatchTerminal>>, CliError> {
    let Check::Resolved(task) = read_task(client, task_id, end).await? else {
        return Ok(Check::Unresolved);
    };
    Ok(Check::Resolved(
        task.filter(|task| {
            task.archived_at_ms.is_none() && matches!(task.status, TaskStatus::Failed)
        })
        .map(|task| WatchTerminal::task(task.id.to_string(), task.status)),
    ))
}

/// Confirm a replayed settlement signal through the authoritative Task read.
pub(crate) async fn settled_task(
    client: &Client,
    task_id: &TaskId,
    observed_at_ms: i64,
    end: Instant,
) -> Result<Check<Option<WatchTerminal>>, CliError> {
    let Check::Resolved(task) = read_task(client, task_id, end).await? else {
        return Ok(Check::Unresolved);
    };
    Ok(Check::Resolved(
        task.filter(|task| {
            task.archived_at_ms.is_none()
                && task.rounds.settled > 0
                && task
                    .rounds
                    .settled_received_at_ms
                    .is_none_or(|received| received >= observed_at_ms)
        })
        .map(|task| WatchTerminal::round(task.id.to_string(), task.rounds.settled)),
    ))
}

/// Confirm replayed Worker offline and pending-approval signals through the Worker list.
pub(crate) async fn worker_events(
    client: &Client,
    offline: &[WorkerId],
    pending: &[WorkerId],
    end: Instant,
) -> Result<Check<Vec<WatchWorkerEvent>>, CliError> {
    if offline.is_empty() && pending.is_empty() {
        return Ok(Check::Resolved(Vec::new()));
    }
    if Instant::now() >= end {
        return Ok(Check::Unresolved);
    }
    let workers = match tokio::time::timeout_at(end, client.list_workers()).await {
        Ok(Ok(response)) => response.workers,
        Ok(Err(error)) if error.is_retryable() => return Ok(Check::Unresolved),
        Ok(Err(error)) => return Err(runtime(error)),
        Err(_) => return Ok(Check::Unresolved),
    };
    let mut events = Vec::new();
    for worker in workers {
        if worker.revoked {
            continue;
        }
        if offline.contains(&worker.worker_id)
            && worker.approval == WorkerApprovalStatus::Approved
            && !worker.online
        {
            events.push(WatchWorkerEvent::new(
                worker.worker_id.clone(),
                WatchWorkerEventKind::Offline,
            ));
        }
        if pending.contains(&worker.worker_id) && worker.approval == WorkerApprovalStatus::Pending {
            events.push(WatchWorkerEvent::new(
                worker.worker_id,
                WatchWorkerEventKind::PendingApproval,
            ));
        }
    }
    Ok(Check::Resolved(events))
}
