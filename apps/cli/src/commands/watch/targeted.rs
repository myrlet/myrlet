//! Targeted waits for named Tasks: the polling loop behind `watch` for explicit Task IDs.
//!
//! `watch` supports terminal (`finished`/`failed`/`cancelled`), the current actionable Idle, a new
//! Round settlement after the wait begins, and durable settlement of an exact Round number.
//! Every decision comes from an authoritative Hub read, never from an SSE hint, a heartbeat
//! sample, or a previous Idle.
use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{TaskId, TaskReadResponse, TaskState};

use super::{
    finish_wait, is_not_found, pause, runtime, Backoff, Impossible, Observation, Target,
    TARGET_POLL_INTERVAL, TARGET_READ_CONCURRENCY,
};
use crate::output::{WatchDecision, WatchTerminal};
use crate::CliError;

pub(super) async fn watch<W: Write>(
    client: &Client,
    targets: Vec<String>,
    target: Target,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    // The deadline can elapse during a read or a pause.
    let result = wait(client, &targets, target, deadline).await;
    finish_wait(result, targets.clone(), json, stdout).await
}

/// Read every target in polling rounds, keeping at most [`TARGET_READ_CONCURRENCY`] reads
/// in flight. A transient error or read timeout on one target must not prevent observing
/// another target reach the condition. Back off only when every target read failed.
/// Each read has its own [`TARGET_POLL_INTERVAL`] bound, so a round with more than
/// [`TARGET_READ_CONCURRENCY`] slow targets can stretch to
/// ceil(targets / TARGET_READ_CONCURRENCY) seconds; otherwise the next round starts one
/// interval after the previous one began.
async fn wait(
    client: &Client,
    targets: &[String],
    target: Target,
    deadline: Option<Instant>,
) -> Result<WatchDecision, CliError> {
    let mut backoff = Backoff::new();
    let mut settled_baseline: HashMap<String, u32> = HashMap::new();
    loop {
        let poll_started = Instant::now();
        let baselines = settled_baseline.clone();
        let mut observations = stream::iter(targets.iter().enumerate().map(|(index, id)| {
            let baseline = baselines.get(id).copied();
            async move {
                (
                    index,
                    poll_target(client, id, target, baseline, deadline).await,
                )
            }
        }))
        .buffer_unordered(TARGET_READ_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
        // Completion order is not argument order; restore it before deciding.
        observations.sort_by_key(|(index, _)| *index);
        let mut matched: Vec<Option<WatchTerminal>> = vec![None; targets.len()];
        let mut baselines_seen = Vec::new();
        let mut reached_hub = false;
        let mut impossible = Vec::new();
        for (index, observation) in observations {
            let observation = match observation? {
                Some(observation) => observation,
                None => Observation::Retry,
            };
            reached_hub |= !matches!(observation, Observation::Retry);
            match observation {
                Observation::Reached(entry) => matched[index] = Some(entry),
                Observation::Baseline(settled) => baselines_seen.push((index, settled)),
                Observation::Pending | Observation::Retry => {}
                Observation::Impossible(reason) => {
                    impossible.push(reason.reason().to_string());
                }
            }
        }
        for (index, settled) in baselines_seen {
            settled_baseline.insert(targets[index].clone(), settled);
        }
        if impossible.len() == targets.len() {
            return Ok(WatchDecision::unavailable(
                targets.to_vec(),
                impossible.join(", "),
            ));
        }
        let (found, remaining) = split(targets, &matched);
        if !found.is_empty() {
            return Ok(WatchDecision::matched(found, remaining));
        }
        let delay = if reached_hub {
            backoff.reset();
            TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed())
        } else {
            backoff.take()
        };
        pause(deadline, delay).await?;
    }
}

/// Read one target with its own interval bound and the whole-command deadline. This bounds
/// each read, not the aggregate polling round.
async fn poll_target(
    client: &Client,
    id: &str,
    target: Target,
    baseline: Option<u32>,
    deadline: Option<Instant>,
) -> Result<Option<Observation>, CliError> {
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Ok(None);
    }
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
    match tokio::time::timeout_at(end, observe(client, id, target, baseline)).await {
        Ok(observation) => observation.map(Some),
        Err(_) => Ok(None),
    }
}

/// Read one watch target once.
async fn observe(
    client: &Client,
    id: &str,
    target: Target,
    baseline: Option<u32>,
) -> Result<Observation, CliError> {
    let task_id = crate::commands::parse_task_id(id)?;
    match target {
        Target::Terminal | Target::Idle => match client.get_task(&task_id).await {
            Ok(read) => Ok(state_observation(&read, target)),
            Err(error) if error.is_retryable() => Ok(Observation::Retry),
            Err(error) => Err(runtime(error)),
        },
        Target::Settled => match client.get_task(&task_id).await {
            Ok(TaskReadResponse::Full { task, .. }) => {
                // Only a cancelled Task may still report work accepted before cancellation.
                // A failed Task already closed its Round and can never start or settle another
                // Round, even while its claim is retained until Finish.
                let protected = matches!(
                    task.state,
                    TaskState::Execution(protocol::TaskStatus::Cancelled)
                ) && task.claimed_worker_id.is_some()
                    && task.claim_released_at_ms.is_none();
                if baseline.is_some_and(|baseline| task.rounds.settled > baseline) {
                    return Ok(Observation::Reached(WatchTerminal::round(
                        task.id.to_string(),
                        task.rounds.settled,
                    )));
                }
                if task.state.is_terminal() && !protected {
                    return Ok(Observation::Impossible(Impossible::Terminal(format!(
                        "Task {} is {} and cannot settle another Round",
                        task.id,
                        task.state.as_str()
                    ))));
                }
                Ok(match baseline {
                    Some(_) => Observation::Pending,
                    None => Observation::Baseline(task.rounds.settled),
                })
            }
            Ok(TaskReadResponse::Related { .. }) => {
                Ok(Observation::Impossible(Impossible::Unavailable(
                    "Waiting for Round settlement requires full Task access".to_owned(),
                )))
            }
            Err(error) if error.is_retryable() => Ok(Observation::Retry),
            Err(error) => Err(runtime(error)),
        },
        Target::Round(number) => match client.round(&task_id, number).await {
            // A Round is durably settled only once it carries an end time; an open Round
            // never satisfies the wait.
            Ok(detail) if detail.summary.ended_at_ms.is_some() => Ok(Observation::Reached(
                WatchTerminal::round(id.to_string(), number),
            )),
            Ok(_) => impossible_if_terminal(client, &task_id, number, "settle").await,
            Err(error) if is_not_found(&error) => {
                impossible_if_terminal(client, &task_id, number, "start").await
            }
            Err(error) if error.is_retryable() => Ok(Observation::Retry),
            Err(error) => Err(runtime(error)),
        },
        Target::Inbox | Target::Any | Target::Attention => {
            unreachable!("targeted waits do not use Inbox/Any/Attention")
        }
    }
}

/// A terminal Task can never start or settle the named Round; report that instead of waiting
/// for a deadline that cannot succeed.
async fn impossible_if_terminal(
    client: &Client,
    task_id: &TaskId,
    number: u32,
    verb: &str,
) -> Result<Observation, CliError> {
    match client.get_task(task_id).await {
        Ok(read) => {
            let state = read_state(&read);
            if matches!(&read, TaskReadResponse::Related { .. }) {
                return Ok(Observation::Impossible(Impossible::Unavailable(format!(
                    "Round {number} requires full Task access"
                ))));
            }
            // A cancelled Task still owing a protected claim can report and settle work that
            // was accepted before cancellation. Its Round numbers are gapless and monotonic,
            // so only the open Round or a not-yet-observed later number remains possible; an
            // older missing number can never appear. A failed Task can never start or settle
            // another Round even while its claim is retained until Finish.
            let protected = matches!(
                &read,
                TaskReadResponse::Full { task, .. }
                    if matches!(
                        task.state,
                        TaskState::Execution(protocol::TaskStatus::Cancelled)
                    ) && task.claimed_worker_id.is_some()
                        && task.claim_released_at_ms.is_none()
                        && (task.rounds.current == Some(number) || number > task.rounds.observed)
            );
            if state.is_terminal() && !protected {
                Ok(Observation::Impossible(Impossible::Terminal(format!(
                    "Round {number} cannot {verb}: the Task is already {}",
                    state.as_str()
                ))))
            } else {
                Ok(Observation::Pending)
            }
        }
        Err(error) if error.is_retryable() => Ok(Observation::Retry),
        Err(error) => Err(runtime(error)),
    }
}

fn state_observation(read: &TaskReadResponse, target: Target) -> Observation {
    match target {
        Target::Terminal => {
            let state = read_state(read);
            if state.is_terminal() {
                Observation::Reached(WatchTerminal::task(read_id(read), state))
            } else {
                Observation::Pending
            }
        }
        Target::Idle => match read {
            // Actionable Idle requires the Hub to prove a usable live control channel from
            // current-connection freshness data; a related summary never proves control.
            TaskReadResponse::Full { task, .. }
                if matches!(task.state, TaskState::Execution(protocol::TaskStatus::Idle))
                    && task.control_available =>
            {
                Observation::Reached(WatchTerminal::task(task.id.to_string(), task.state))
            }
            TaskReadResponse::Full { task, .. }
                if task.state.is_terminal()
                    || matches!(
                        task.state,
                        TaskState::Execution(protocol::TaskStatus::Closing)
                    ) =>
            {
                Observation::Impossible(Impossible::Terminal(format!(
                    "Task {} is {} and cannot become idle",
                    task.id,
                    task.state.as_str()
                )))
            }
            TaskReadResponse::Related { .. } => Observation::Impossible(Impossible::Unavailable(
                "Waiting for Idle requires full Task access".to_owned(),
            )),
            _ => Observation::Pending,
        },
        Target::Settled | Target::Round(_) | Target::Inbox | Target::Any | Target::Attention => {
            unreachable!("state_observation is only for terminal and idle targets")
        }
    }
}

fn read_id(read: &TaskReadResponse) -> String {
    match read {
        TaskReadResponse::Full { task, .. } => task.id.to_string(),
        TaskReadResponse::Related { summary } => summary.id.to_string(),
    }
}

/// The authoritative status carried by a full or limited one-hop Task read.
fn read_state(read: &TaskReadResponse) -> TaskState {
    match read {
        TaskReadResponse::Full { task, .. } => task.state,
        TaskReadResponse::Related { summary } => summary.state,
    }
}

/// Partition targets into matched entries and remaining IDs, in argument order.
fn split(
    targets: &[String],
    matched: &[Option<WatchTerminal>],
) -> (Vec<WatchTerminal>, Vec<String>) {
    let mut found = Vec::new();
    let mut remaining = Vec::new();
    for (id, matched) in targets.iter().zip(matched) {
        match matched {
            Some(entry) => found.push(entry.clone()),
            None => remaining.push(id.clone()),
        }
    }
    (found, remaining)
}
