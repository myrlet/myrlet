//! Short bounded retries for definitely-not-delivered live Append outcomes
//! (`hub-api.md#live-task-control`, `worker-protocol.md#live-harness-control`).
//!
//! Only an explicit `controlBusy` rejection, an explicit `workerOffline`/unavailable with
//! proof no frame was queued, and an HTTP 503 that guarantees no acceptance or relay are
//! retried. Every attempt reuses the exact same `requestId` and request body. `uncertain`,
//! `replyTimeout`, `connectionChanged`, `nativeDeliveryUnknown`, `requestInFlight`, and all
//! permanent outcomes — including `supersededByInterrupt` — are never retried automatically.

use std::time::{Duration, Instant};

use client::{Client, ClientError};
use protocol::{ControlOutcome, ControlReason, TaskControlReply, TaskControlRequest, TaskId};

/// Total retry window bound for the delivery retry (separate from any `--wait` timeout).
const RETRY_WINDOW: Duration = Duration::from_secs(8);
/// Initial backoff between attempts.
const RETRY_BASE: Duration = Duration::from_millis(100);
/// Maximum backoff between attempts.
const RETRY_MAX: Duration = Duration::from_millis(1_000);

/// Whether a control answer proves the request was rejected before any frame was sent.
fn retryable_reply(reply: &TaskControlReply) -> bool {
    matches!(
        (reply.outcome, reply.reason),
        (ControlOutcome::Rejected, Some(ControlReason::ControlBusy))
            | (
                ControlOutcome::Unavailable,
                Some(ControlReason::WorkerOffline)
            )
    )
}

/// Whether an HTTP failure proves the Hub accepted or relayed nothing.
fn retryable_error(error: &ClientError) -> bool {
    matches!(error, ClientError::Http { status: 503, .. })
}

/// Send one Append, retrying only proven non-delivery within the bounded total window.
///
/// The whole operation (including every attempt and every Hub-side wait) is bounded by
/// `RETRY_WINDOW`: an attempt that does not answer within the remaining budget ends as an
/// uncertain transport failure and is never retried.
pub(super) async fn send_append(
    client: &Client,
    task_id: &TaskId,
    request: &TaskControlRequest,
) -> Result<TaskControlReply, ClientError> {
    let started = Instant::now();
    let mut delay = RETRY_BASE;
    loop {
        let remaining = RETRY_WINDOW.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(ClientError::Transport(
                "the bounded control retry window expired before a definite outcome".to_string(),
            ));
        }
        let attempt = tokio::time::timeout(remaining, client.control_task(task_id, request))
            .await
            .map_err(|_| {
                ClientError::Transport(
                    "the control request outcome is uncertain: no answer within the bounded \
                     retry window"
                        .to_string(),
                )
            });
        let attempt: Result<TaskControlReply, ClientError> = attempt.and_then(|result| result);
        let retry_after = match attempt {
            Ok(reply) if retryable_reply(&reply) => {
                let remaining = RETRY_WINDOW.saturating_sub(started.elapsed());
                if remaining <= delay {
                    return Ok(reply);
                }
                true
            }
            Err(error) if retryable_error(&error) => {
                let remaining = RETRY_WINDOW.saturating_sub(started.elapsed());
                if remaining <= delay {
                    return Err(error);
                }
                true
            }
            other => return other,
        };
        if retry_after {
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(RETRY_MAX);
        }
    }
}
