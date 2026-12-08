//! Targeted `watch`: wait for any named Task to reach `finished` or `cancelled`.
//!
//! The event cursor is anchored before any target is read. Events are invalidation hints
//! only: every decision comes from a fresh authoritative `GET /v1/tasks/{id}` read, so a
//! status is never reported from an event payload or a previously cached value.

use std::future::Future;
use std::io::Write;
use std::time::Duration;

use myrlet_client::{Client, ClientError, EventStream};
use myrlet_protocol::{HubEventEnvelope, TaskId, TaskListQuery, TaskReadResponse, TaskStatus};
use tokio::time::Instant;

use super::{runtime, INITIAL_RECONNECT_BACKOFF, MAX_RECONNECT_BACKOFF};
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
        // The deadline can elapse during the initial anchor, a read, backoff, or the stream.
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
    // Anchor before the first target read: an event committed after this point is replayed
    // even if the Task becomes terminal between the read and the subscription.
    let mut cursor = anchor(client, deadline).await?;
    if let Wake::Terminal {
        terminal,
        remaining,
    } = probe(client, targets, deadline).await?
    {
        return Ok(WatchDecision::terminal(terminal, remaining));
    }

    let mut backoff = INITIAL_RECONNECT_BACKOFF;
    let mut first_open = true;
    loop {
        match before(deadline, client.open_events(Some(cursor))).await {
            Err(error) => return Err(error),
            Ok(Ok(stream)) => {
                // A reconnect may have missed an invalidation; re-read before waiting again.
                if !first_open {
                    if let Wake::Terminal {
                        terminal,
                        remaining,
                    } = probe(client, targets, deadline).await?
                    {
                        return Ok(WatchDecision::terminal(terminal, remaining));
                    }
                }
                first_open = false;
                let mut delivered = false;
                let decision = follow(
                    client,
                    targets,
                    stream,
                    deadline,
                    &mut cursor,
                    &mut delivered,
                )
                .await?;
                if let Some(decision) = decision {
                    return Ok(decision);
                }
                if delivered {
                    backoff = INITIAL_RECONNECT_BACKOFF;
                }
            }
            Ok(Err(ClientError::CursorExpired)) => {
                // Events behind an expired cursor are lost; re-anchor before re-reading.
                cursor = anchor(client, deadline).await?;
                if let Wake::Terminal {
                    terminal,
                    remaining,
                } = probe(client, targets, deadline).await?
                {
                    return Ok(WatchDecision::terminal(terminal, remaining));
                }
                backoff = INITIAL_RECONNECT_BACKOFF;
                continue;
            }
            Ok(Err(error)) if error.is_retryable() => {}
            Ok(Err(error)) => return Err(runtime(error)),
        }
        pause(deadline, backoff).await?;
        backoff = (backoff * 2).min(MAX_RECONNECT_BACKOFF);
    }
}

/// Consume one open stream until it ends or a terminal target is observed.
async fn follow(
    client: &Client,
    targets: &[String],
    mut stream: EventStream,
    deadline: Option<Instant>,
    cursor: &mut u64,
    delivered: &mut bool,
) -> Result<Option<WatchDecision>, CliError> {
    loop {
        match before(deadline, stream.next()).await {
            Err(error) => return Err(error),
            Ok(Some(Ok(event))) => {
                *cursor = event.seq;
                *delivered = true;
                if !event_may_affect(&event, targets) {
                    continue;
                }
                if let Wake::Terminal {
                    terminal,
                    remaining,
                } = probe(client, targets, deadline).await?
                {
                    return Ok(Some(WatchDecision::terminal(terminal, remaining)));
                }
            }
            Ok(Some(Err(error))) if error.is_retryable() => return Ok(None),
            Ok(Some(Err(error))) => return Err(runtime(error)),
            Ok(None) => return Ok(None),
        }
    }
}

/// Read the current end of the event log without printing anything.
async fn anchor(client: &Client, deadline: Option<Instant>) -> Result<u64, CliError> {
    let mut backoff = INITIAL_RECONNECT_BACKOFF;
    loop {
        let query = TaskListQuery {
            limit: Some(1),
            ..TaskListQuery::default()
        };
        match before(deadline, client.list_tasks(&query)).await {
            Err(error) => return Err(error),
            Ok(Ok(page)) => return Ok(page.event_cursor),
            Ok(Err(error)) if error.is_retryable() => {
                pause(deadline, backoff).await?;
                backoff = (backoff * 2).min(MAX_RECONNECT_BACKOFF);
            }
            Ok(Err(error)) => return Err(runtime(error)),
        }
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
    let mut statuses: Vec<Option<TaskStatus>> = vec![None; targets.len()];
    let mut pending: Vec<usize> = (0..targets.len()).collect();
    let mut backoff = INITIAL_RECONNECT_BACKOFF;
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
        pause(deadline, backoff).await?;
        backoff = (backoff * 2).min(MAX_RECONNECT_BACKOFF);
        pending = failed;
    }
}

/// The authoritative status carried by a full or limited one-hop Task read.
fn read_status(read: &TaskReadResponse) -> TaskStatus {
    match read {
        TaskReadResponse::Full { task, .. } => task.status,
        TaskReadResponse::Related { summary } => summary.status,
    }
}

/// Partition targets into verified terminal entries and remaining IDs, in argument order.
fn split(targets: &[String], statuses: &[Option<TaskStatus>]) -> (Vec<WatchTerminal>, Vec<String>) {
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

/// Whether an event could have changed a target's state.
///
/// Lifecycle events name their Task; an event naming another Task cannot affect a target.
/// An event without a Task ID is treated as relevant rather than risk missing a change.
fn event_may_affect(event: &HubEventEnvelope, targets: &[String]) -> bool {
    match event.payload.get("taskId").and_then(|value| value.as_str()) {
        Some(task_id) => targets.iter().any(|target| target == task_id),
        None => true,
    }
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
