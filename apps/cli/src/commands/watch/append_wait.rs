//! Append request correlation wait behind `append --wait`.

use std::future::Future;
use std::time::Duration;

use tokio::time::Instant;

use client::Client;
use protocol::{TaskId, TaskReadResponse};

use super::{is_not_found, pause, runtime, Backoff, Impossible, Observation};
use crate::output::{AppendOutcome, WatchTerminal};
use crate::CliError;

/// Fixed bound for `append --wait` when the caller supplies no `--timeout`.
const APPEND_WAIT_BOUND: Duration = Duration::from_secs(300);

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
