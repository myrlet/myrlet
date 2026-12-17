//! Targeted waits for named Tasks: the shared polling loop behind `watch` and `append --wait`.
//!
//! `watch` supports terminal (`finished`/`cancelled`), the current actionable Idle, a new
//! Round settlement after the wait begins, and durable settlement of an exact Round number.
//! `append --wait` correlates one accepted control request with the Round it actually
//! affected. Every decision comes from an authoritative Hub read, never from an SSE hint, a
//! heartbeat sample, or a previous Idle.
use std::collections::HashMap;
use std::future::Future;
use std::io::Write;
use std::time::Duration;

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{TaskId, TaskReadResponse, TaskState};

use super::{
    finish_wait, is_not_found, pause, runtime, Backoff, Target, TARGET_POLL_INTERVAL,
    TARGET_READ_CONCURRENCY,
};
use crate::output::{AppendOutcome, WatchDecision, WatchTerminal};
use crate::CliError;

/// Fixed bound for `append --wait` when the caller supplies no `--timeout`.
const APPEND_WAIT_BOUND: Duration = Duration::from_secs(300);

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

/// One poll of one target.
enum Observation {
    /// The requested condition was observed.
    Reached(WatchTerminal),
    /// The first authoritative read for a `--until settled` target; the wait starts here.
    Baseline(u32),
    /// The condition has not been observed yet, but may still occur.
    Pending,
    /// No authoritative response arrived. Back off without resubmitting control.
    Retry,
    /// The condition can no longer occur.
    Impossible(Impossible),
}

/// Why a requested condition can never occur.
enum Impossible {
    /// The exact input was durably rejected without starting work.
    Rejected(String),
    /// The Task became terminal without the requested start or settlement.
    Terminal(String),
    /// The read cannot prove the condition (for example, a one-hop related summary).
    Unavailable(String),
}

impl Impossible {
    fn reason(&self) -> &str {
        match self {
            Self::Rejected(reason) | Self::Terminal(reason) | Self::Unavailable(reason) => reason,
        }
    }
}

/// Read every target within one bounded polling round, keeping at most
/// [`TARGET_READ_CONCURRENCY`] reads in flight. A transient error or read timeout on one
/// target must not prevent observing another target reach the condition. Back off only when
/// every target read failed. Otherwise poll once per second.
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

/// Read one target without letting a slow response hold the polling round past its bound or
/// the whole-command deadline.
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
    let task_id = TaskId::new(id);
    match target {
        Target::Terminal | Target::Idle => match client.get_task(&task_id).await {
            Ok(read) => Ok(state_observation(&read, target)),
            Err(error) if error.is_retryable() => Ok(Observation::Retry),
            Err(error) => Err(runtime(error)),
        },
        Target::Settled => match client.get_task(&task_id).await {
            Ok(TaskReadResponse::Full { task, .. }) => {
                let protected =
                    task.claimed_worker_id.is_some() && task.claim_released_at_ms.is_none();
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
        Target::Inbox | Target::Any => unreachable!("targeted waits do not use Inbox/Any"),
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
            // A terminal Task still owing a protected claim can report and settle work that
            // was accepted before cancellation. Its Round numbers are gapless and monotonic,
            // so only the open Round or a not-yet-observed later number remains possible; an
            // older missing number can never appear. A released claim proves no further
            // report can come.
            let protected = matches!(
                &read,
                TaskReadResponse::Full { task, .. }
                    if task.claimed_worker_id.is_some()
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
        Target::Settled | Target::Round(_) | Target::Inbox | Target::Any => {
            unreachable!("state_observation is only for terminal and idle targets")
        }
    }
}

/// The result of correlating one accepted `append` with the Round it affected.
pub(crate) struct AppendWaitResult {
    pub outcome: AppendOutcome,
    pub round_number: Option<u32>,
    pub reason: Option<String>,
}

/// Correlate one accepted control request with the Round it actually affected.
///
/// Success always requires the exact Round to be durably settled; an open Round never
/// satisfies `--wait`. With `starts_round == true` the settled Round must carry this exact
/// `requestId`; a different request that started the anticipated Round, a durable
/// `lastRejectedRequestId` match, or a terminal Task that never settled it is a distinct
/// nonzero outcome, never a success and never inferred from a previous Idle. With
/// `starts_round == false` the wait requires the exact returned active Round to settle. The
/// wait is bounded by `timeout_seconds`, or the fixed bound when none is supplied.
pub(crate) async fn wait_for_append(
    client: &Client,
    task_id: &TaskId,
    request_id: &str,
    round_number: Option<u32>,
    starts_round: bool,
    timeout_seconds: Option<u64>,
) -> Result<AppendWaitResult, CliError> {
    let Some(number) = round_number else {
        return Ok(AppendWaitResult {
            outcome: AppendOutcome::Unavailable,
            round_number: None,
            reason: Some("the Hub reply named no Round to correlate".to_string()),
        });
    };
    let bound = timeout_seconds.map_or(APPEND_WAIT_BOUND, Duration::from_secs);
    let deadline = Instant::now() + bound;
    let mut backoff = Backoff::new();
    loop {
        let observation = before(
            Some(deadline),
            poll_append(client, task_id, number, request_id, starts_round),
        )
        .await;
        match observation {
            Ok(Observation::Reached(_)) => {
                return Ok(AppendWaitResult {
                    outcome: AppendOutcome::Settled,
                    round_number: Some(number),
                    reason: None,
                });
            }
            Ok(wait @ (Observation::Pending | Observation::Retry)) => {
                let delay = if matches!(wait, Observation::Retry) {
                    backoff.take()
                } else {
                    backoff.reset();
                    Duration::from_secs(1)
                };
                if pause(Some(deadline), delay).await.is_err() {
                    return Ok(AppendWaitResult {
                        outcome: AppendOutcome::Timeout,
                        round_number: Some(number),
                        reason: Some(format!(
                            "Round {number} was not observed within the bounded wait"
                        )),
                    });
                }
            }
            Ok(Observation::Impossible(reason)) => {
                let outcome = match reason {
                    Impossible::Rejected(_) => AppendOutcome::Rejected,
                    Impossible::Terminal(_) => AppendOutcome::Terminal,
                    Impossible::Unavailable(_) => AppendOutcome::Unavailable,
                };
                return Ok(AppendWaitResult {
                    outcome,
                    round_number: Some(number),
                    reason: Some(reason.reason().to_string()),
                });
            }
            Ok(Observation::Baseline(_)) => unreachable!("append correlation has no baseline"),
            // The deadline can elapse during a poll; report it as a timeout outcome.
            Err(CliError::Timeout) => {
                return Ok(AppendWaitResult {
                    outcome: AppendOutcome::Timeout,
                    round_number: Some(number),
                    reason: Some(format!(
                        "Round {number} was not observed within the bounded wait"
                    )),
                });
            }
            Err(error) => return Err(error),
        }
    }
}

/// One poll of an append correlation.
///
/// `--wait` never succeeds on an open Round: it requires the exact Round to be durably
/// settled. With `starts_round == true` the Round must also carry this exact `requestId`; a
/// different request that started the same anticipated Round cannot satisfy this input.
async fn poll_append(
    client: &Client,
    task_id: &TaskId,
    number: u32,
    request_id: &str,
    starts_round: bool,
) -> Result<Observation, CliError> {
    let read = match client.get_task(task_id).await {
        Ok(read) => read,
        Err(error) if error.is_retryable() => return Ok(Observation::Retry),
        Err(error) => return Err(runtime(error)),
    };
    let TaskReadResponse::Full { task, .. } = read else {
        return Ok(Observation::Impossible(Impossible::Unavailable(
            "the Task is readable only as a one-hop summary, so no Round can be correlated"
                .to_string(),
        )));
    };
    // Durable proof that this exact input was rejected without starting work.
    if task.last_rejected_request_id.as_deref() == Some(request_id) {
        return Ok(Observation::Impossible(Impossible::Rejected(format!(
            "the input {request_id} was rejected without starting a Round"
        ))));
    }
    let round = match client.round(task_id, number).await {
        Ok(detail) => Some(detail.summary),
        Err(error) if is_not_found(&error) => None,
        Err(error) if error.is_retryable() => return Ok(Observation::Retry),
        Err(error) => return Err(runtime(error)),
    };
    if let Some(summary) = round {
        if starts_round && summary.request_id.as_deref() != Some(request_id) {
            // The anticipated Round was started by a different input; our accepted input can
            // never be proven to have started it.
            return Ok(Observation::Impossible(Impossible::Rejected(format!(
                "Round {number} was started by a different request, not {request_id}"
            ))));
        }
        if summary.ended_at_ms.is_some() {
            return Ok(Observation::Reached(WatchTerminal::round(
                task_id.to_string(),
                number,
            )));
        }
    }
    if task.state.is_terminal() {
        // Cancellation is terminal immediately, but a still-protected claim means the Worker
        // may yet report and settle work it accepted before cancellation. Keep waiting under
        // the caller's bound instead of ending the wait early; a released claim proves the
        // Round can no longer settle, and a gapless number already passed can never appear.
        if task.claimed_worker_id.is_some()
            && task.claim_released_at_ms.is_none()
            && (task.rounds.current == Some(number) || number > task.rounds.observed)
        {
            return Ok(Observation::Pending);
        }
        return Ok(Observation::Impossible(Impossible::Terminal(format!(
            "the Task reached {} without settling Round {number}",
            task.state.as_str()
        ))));
    }
    Ok(Observation::Pending)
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

/// Await one operation, failing with [`CliError::Timeout`] when the whole-command deadline passes.
async fn before<T>(
    deadline: Option<Instant>,
    future: impl Future<Output = Result<T, CliError>>,
) -> Result<T, CliError> {
    match deadline {
        None => future.await,
        Some(deadline) => tokio::time::timeout_at(deadline, future)
            .await
            .map_err(|_| CliError::Timeout)?,
    }
}
