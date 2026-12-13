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

/// What one authoritative read pass observed.
enum Wake {
    /// At least one target was confirmed terminal; `remaining` keeps argument order.
    Terminal {
        terminal: Vec<WatchTerminal>,
        remaining: Vec<String>,
    },
    /// Every target was read and none was terminal.
    Waiting,
}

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

/// Wait for any target to become terminal, or fail with [`CliError::Timeout`] at the deadline.
async fn wait(
    client: &Client,
    targets: &[String],
    deadline: Option<Instant>,
) -> Result<WatchDecision, CliError> {
    loop {
        if let Wake::Terminal {
            terminal,
            remaining,
        } = probe(client, targets, deadline).await?
        {
            return Ok(WatchDecision::terminal(terminal, remaining));
        }
        pause(deadline, Duration::from_secs(1)).await?;
    }
}

/// Read every target authoritatively and report the first pass that finds a terminal one.
///
/// A transient read failure never becomes a status: that target is retried with backoff,
/// and if the deadline passes first it stays outstanding rather than being reported
/// terminal. A target already confirmed terminal earlier in the same pass is preserved even
/// when a later read reaches the deadline, so a timeout never overrides the `any` decision.
/// A missing or forbidden target is fatal instead of silently ignored.
async fn probe(
    client: &Client,
    targets: &[String],
    deadline: Option<Instant>,
) -> Result<Wake, CliError> {
    let mut statuses: Vec<Option<TaskState>> = vec![None; targets.len()];
    let mut pending: Vec<usize> = (0..targets.len()).collect();
    let mut backoff = Backoff::new();
    loop {
        let mut failed = Vec::new();
        for index in pending.drain(..) {
            let id = TaskId::new(targets[index].as_str());
            match before(deadline, client.get_task(&id)).await {
                Ok(Ok(read)) => statuses[index] = Some(read_status(&read)),
                Ok(Err(error)) if error.is_retryable() => failed.push(index),
                Ok(Err(error)) => return Err(runtime(error)),
                // The deadline expired mid-pass. A status already confirmed earlier in
                // this pass is authoritative, so it must outrank the timeout: keep it and
                // leave only unverified targets outstanding. Without one, the whole
                // command has genuinely timed out.
                Err(CliError::Timeout) => {
                    let (terminal, remaining) = split(targets, &statuses);
                    return if terminal.is_empty() {
                        Err(CliError::Timeout)
                    } else {
                        Ok(Wake::Terminal {
                            terminal,
                            remaining,
                        })
                    };
                }
                Err(error) => return Err(error),
            }
        }
        let (terminal, remaining) = split(targets, &statuses);
        if !terminal.is_empty() {
            return Ok(Wake::Terminal {
                terminal,
                remaining,
            });
        }
        if failed.is_empty() {
            return Ok(Wake::Waiting);
        }
        pause(deadline, backoff.take()).await?;
        pending = failed;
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
