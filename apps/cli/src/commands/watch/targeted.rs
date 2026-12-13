//! Targeted `watch`: wait for any named Task to reach `finished` or `cancelled`.
//!
use std::future::Future;
use std::io::Write;
use std::time::Duration;

use client::Client;
use protocol::{TaskId, TaskReadResponse, TaskState};
use tokio::time::Instant;

use super::{runtime, Backoff};
use crate::output::{self, WatchDecision, WatchTerminal};
use crate::CliError;

pub(super) async fn watch<W: Write>(
    client: &Client,
    targets: Vec<String>,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let decision = match wait(client, &targets, deadline).await {
        Ok(decision) => decision,
        // The deadline can elapse during a read or a pause.
        Err(CliError::Timeout) => WatchDecision::timeout(targets.clone()),
        Err(error) => return Err(error),
    };
    output::watch_decision(stdout, &decision, json)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    if decision.timed_out() {
        Err(CliError::Timeout)
    } else {
        Ok(())
    }
}

/// A transient error for one target must not prevent observing another target finish.
/// Back off when the whole Hub is unreachable. Otherwise poll every target each second.
async fn wait(
    client: &Client,
    targets: &[String],
    deadline: Option<Instant>,
) -> Result<WatchDecision, CliError> {
    let mut backoff = Backoff::new();
    loop {
        let mut statuses = vec![None; targets.len()];
        for (target, status) in targets.iter().zip(&mut statuses) {
            let id = TaskId::new(target.as_str());
            match before(deadline, client.get_task(&id)).await {
                Ok(Ok(read)) => *status = Some(read_status(&read)),
                Ok(Err(error)) if error.is_retryable() => continue,
                Ok(Err(error)) => return Err(runtime(error)),
                // Keep terminal observations even if the deadline interrupts a later read.
                Err(CliError::Timeout) => break,
                Err(error) => return Err(error),
            }
        }
        let (terminal, remaining) = split(targets, &statuses);
        if !terminal.is_empty() {
            return Ok(WatchDecision::terminal(terminal, remaining));
        }
        let delay = if statuses.iter().any(Option::is_some) {
            backoff.reset();
            Duration::from_secs(1)
        } else {
            backoff.take()
        };
        pause(deadline, delay).await?;
    }
}

/// The authoritative status carried by a full or limited one-hop Task read.
fn read_status(read: &TaskReadResponse) -> TaskState {
    match read {
        TaskReadResponse::Full { task, .. } => task.state,
        TaskReadResponse::Related { summary } => summary.state,
    }
}

/// Partition targets into verified terminal entries and remaining IDs, in argument order.
fn split(targets: &[String], statuses: &[Option<TaskState>]) -> (Vec<WatchTerminal>, Vec<String>) {
    let mut terminal = Vec::new();
    let mut remaining = Vec::new();
    for (id, status) in targets.iter().zip(statuses) {
        match status {
            Some(status) if status.is_terminal() => terminal.push(WatchTerminal {
                id: id.clone(),
                status: *status,
            }),
            _ => remaining.push(id.clone()),
        }
    }
    (terminal, remaining)
}

/// Await one operation, failing with [`CliError::Timeout`] when the whole-command deadline passes.
async fn before<T>(
    deadline: Option<Instant>,
    future: impl Future<Output = T>,
) -> Result<T, CliError> {
    match deadline {
        None => Ok(future.await),
        Some(deadline) => tokio::time::timeout_at(deadline, future)
            .await
            .map_err(|_| CliError::Timeout),
    }
}

/// Sleep for the reconnect delay, but never past the whole-command deadline.
async fn pause(deadline: Option<Instant>, delay: Duration) -> Result<(), CliError> {
    let Some(deadline) = deadline else {
        tokio::time::sleep(delay).await;
        return Ok(());
    };
    tokio::time::sleep_until((Instant::now() + delay).min(deadline)).await;
    if Instant::now() >= deadline {
        Err(CliError::Timeout)
    } else {
        Ok(())
    }
}
