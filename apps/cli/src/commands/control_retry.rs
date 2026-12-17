//! Short bounded retries for definitely-not-delivered live Append outcomes
//! (`hub-api.md#live-task-control`, `worker-protocol.md#live-harness-control`).
//!
//! Only an explicit `controlBusy` rejection, an explicit `workerOffline`/unavailable with
//! proof no frame was queued, and a Hub HTTP 503 `ServiceUnavailable` that guarantees no
//! acceptance or relay are retried. Every attempt reuses the exact same `requestId` and
//! request body. `uncertain`, `replyTimeout`, `connectionChanged`,
//! `nativeDeliveryUnknown`, `requestInFlight`, and all permanent outcomes — including
//! `supersededByInterrupt` — are never retried automatically.

use std::time::Duration;

use client::{Client, ClientError, CONNECT_TIMEOUT};
use protocol::{
    ControlOutcome, ControlReason, TaskControlReply, TaskControlRequest, TaskId,
    CONTROL_REPLY_TIMEOUT_MS,
};

/// Per-attempt wait covers connection establishment, the Hub's full reply wait, and transport
/// margin.
const ATTEMPT_TIMEOUT: Duration =
    Duration::from_millis(CONNECT_TIMEOUT.as_secs() * 1_000 + CONTROL_REPLY_TIMEOUT_MS + 2_000);
/// Total delay budget between retries (separate from any `--wait` timeout and from the
/// per-attempt bound above).
const RETRY_WINDOW: Duration = Duration::from_secs(8);
/// Initial backoff between attempts.
const RETRY_BASE: Duration = Duration::from_millis(100);
/// Maximum backoff between attempts.
const RETRY_MAX: Duration = Duration::from_millis(1_000);

#[derive(Clone, Copy)]
struct RetryPolicy {
    attempt_timeout: Duration,
    retry_window: Duration,
    retry_base: Duration,
    retry_max: Duration,
}

const CLI_POLICY: RetryPolicy = RetryPolicy {
    attempt_timeout: ATTEMPT_TIMEOUT,
    retry_window: RETRY_WINDOW,
    retry_base: RETRY_BASE,
    retry_max: RETRY_MAX,
};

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

/// Whether an HTTP failure proves the Hub itself refused the command before acceptance.
///
/// Only the Hub's structured `503 ServiceUnavailable` qualifies: a generic 503 from a proxy
/// or other intermediary does not prove that the request was not forwarded and accepted.
fn retryable_error(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Http {
            status: 503,
            code,
            ..
        } if code == "ServiceUnavailable"
    )
}

/// Send one Append, retrying only proven non-delivery within the bounded retry-delay budget.
///
/// Each attempt may wait the full Hub reply bound; the retry window bounds only the delays
/// between attempts. An attempt that exceeds its own bound ends as an uncertain transport
/// failure and is never retried.
pub(super) async fn send_append(
    client: &Client,
    task_id: &TaskId,
    request: &TaskControlRequest,
) -> Result<TaskControlReply, ClientError> {
    send_append_with_policy(client, task_id, request, CLI_POLICY).await
}

async fn send_append_with_policy(
    client: &Client,
    task_id: &TaskId,
    request: &TaskControlRequest,
    policy: RetryPolicy,
) -> Result<TaskControlReply, ClientError> {
    let mut retry_delay_spent = Duration::ZERO;
    let mut delay = policy.retry_base;
    loop {
        let attempt = match tokio::time::timeout(
            policy.attempt_timeout,
            client.control_task(task_id, request),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => {
                return Err(ClientError::Transport(
                    "the control request outcome is uncertain: no answer within the \
                         attempt bound"
                        .to_string(),
                ))
            }
        };
        let budget_exhausted =
            |spent: Duration, next: Duration| spent.saturating_add(next) > policy.retry_window;
        match attempt {
            Ok(reply) if retryable_reply(&reply) => {
                if budget_exhausted(retry_delay_spent, delay) {
                    return Ok(reply);
                }
            }
            Err(error) if retryable_error(&error) => {
                if budget_exhausted(retry_delay_spent, delay) {
                    return Err(error);
                }
            }
            other => return other,
        }
        tokio::time::sleep(delay).await;
        retry_delay_spent = retry_delay_spent.saturating_add(delay);
        delay = (delay * 2).min(policy.retry_max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use axum::extract::Path;
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::{Json, Router};
    use protocol::ControlOperation;
    use serde_json::{json, Value};
    use tokio::net::TcpListener;

    #[test]
    fn attempt_timeout_includes_connection_establishment() {
        assert_eq!(
            ATTEMPT_TIMEOUT,
            CONNECT_TIMEOUT + Duration::from_millis(CONTROL_REPLY_TIMEOUT_MS + 2_000)
        );
    }

    fn request() -> TaskControlRequest {
        TaskControlRequest {
            request_id: "req_retry".into(),
            operation: ControlOperation::Append,
            message: Some("continue".into()),
            after_round: None,
        }
    }

    fn policy(attempt_timeout_ms: u64, retry_window_ms: u64) -> RetryPolicy {
        RetryPolicy {
            attempt_timeout: Duration::from_millis(attempt_timeout_ms),
            retry_window: Duration::from_millis(retry_window_ms),
            retry_base: Duration::from_millis(5),
            retry_max: Duration::from_millis(10),
        }
    }

    async fn serve(
        handler: impl Fn(usize, Value) -> (StatusCode, Value) + Send + Sync + Clone + 'static,
    ) -> (String, Arc<AtomicUsize>) {
        let attempts = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&attempts);
        let app = Router::new().route(
            "/v1/tasks/:id/control",
            post(move |Path(_id): Path<String>, Json(body): Json<Value>| {
                let handler = handler.clone();
                let counter = Arc::clone(&counter);
                async move {
                    let attempt = counter.fetch_add(1, Ordering::SeqCst);
                    let (status, body) = handler(attempt, body);
                    (status, Json(body))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let address = listener.local_addr().expect("address");
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{address}"), attempts)
    }

    fn accepted() -> Value {
        json!({
            "taskId": "R1DX502S605EFK24",
            "requestId": "req_retry",
            "operation": "append",
            "outcome": "accepted",
            "startsRound": false
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_slow_success_is_not_cut_by_the_retry_delay_window() {
        let (url, attempts) = serve(|_, _| {
            std::thread::sleep(Duration::from_millis(80));
            (StatusCode::OK, accepted())
        })
        .await;
        let client = Client::new(url, "token").unwrap();
        let task_id = TaskId::new("R1DX502S605EFK24");
        let reply = send_append_with_policy(&client, &task_id, &request(), policy(300, 20))
            .await
            .expect("slow success");
        assert_eq!(reply.outcome, ControlOutcome::Accepted);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_retryable_hub_503_and_control_busy_retry_until_accepted() {
        let (url, attempts) = serve(|attempt, _| match attempt {
            0 => (
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "error": "ServiceUnavailable", "message": "draining" }),
            ),
            1 => (
                StatusCode::OK,
                json!({
                    "taskId": "R1DX502S605EFK24",
                    "requestId": "req_retry",
                    "operation": "append",
                    "outcome": "rejected",
                    "reason": "controlBusy",
                    "startsRound": false
                }),
            ),
            _ => (StatusCode::OK, accepted()),
        })
        .await;
        let client = Client::new(url, "token").unwrap();
        let task_id = TaskId::new("R1DX502S605EFK24");
        let reply = send_append_with_policy(&client, &task_id, &request(), policy(300, 100))
            .await
            .expect("retried to accepted");
        assert_eq!(reply.outcome, ControlOutcome::Accepted);
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_non_hub_503_is_not_retried() {
        let (url, attempts) = serve(|_, _| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "error": "ProxyUnavailable", "message": "proxy failure" }),
            )
        })
        .await;
        let client = Client::new(url, "token").unwrap();
        let task_id = TaskId::new("R1DX502S605EFK24");
        let error = send_append_with_policy(&client, &task_id, &request(), policy(300, 100))
            .await
            .expect_err("a non-Hub 503 is permanent");
        assert!(
            matches!(
                &error,
                ClientError::Http { status: 503, code, .. } if code == "ProxyUnavailable"
            ),
            "{error:?}"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retry_delays_are_bounded_and_return_the_last_proven_outcome() {
        let (url, attempts) = serve(|_, _| {
            (
                StatusCode::OK,
                json!({
                    "taskId": "R1DX502S605EFK24",
                    "requestId": "req_retry",
                    "operation": "append",
                    "outcome": "rejected",
                    "reason": "controlBusy",
                    "startsRound": false
                }),
            )
        })
        .await;
        let client = Client::new(url, "token").unwrap();
        let task_id = TaskId::new("R1DX502S605EFK24");
        let reply = send_append_with_policy(&client, &task_id, &request(), policy(300, 25))
            .await
            .expect("returns the proven busy reply");
        assert_eq!(reply.reason, Some(ControlReason::ControlBusy));
        let count = attempts.load(Ordering::SeqCst);
        assert!(count > 1, "retries happened: {count}");
        assert!(count <= 5, "retry delays stayed bounded: {count}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn attempt_timeout_is_uncertain_and_never_retried() {
        let (url, attempts) = serve(|_, _| {
            std::thread::sleep(Duration::from_millis(120));
            (StatusCode::OK, accepted())
        })
        .await;
        let client = Client::new(url, "token").unwrap();
        let task_id = TaskId::new("R1DX502S605EFK24");
        let error = send_append_with_policy(&client, &task_id, &request(), policy(30, 100))
            .await
            .expect_err("timed out attempt is uncertain");
        assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }
}
