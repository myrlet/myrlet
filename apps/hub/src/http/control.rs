//! `POST /v1/tasks/{id}/control`: relay one live append/close request to the claiming
//! Worker (`hub-api.md#live-task-control`).
//!
//! Authorization and request shape keep their ordinary HTTP errors; every condition after
//! that is a `200 TaskControlReply`. Nothing is persisted here: the Hub forwards an optional
//! `afterRound` compare-and-act guard, and the Worker's serialized driver enforces it,
//! correlating the started/settled Round and request ID. `requestId` is the end-to-end
//! correlation key.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    ControlAnswer, ControlOutcome, ControlReason, ControlRequestError, ExecutorKind,
    TaskControlPayload, TaskControlReply, TaskControlRequest, WorkerId, WorkerWireKind,
};
use store::commands::ControlTarget;

use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{control_credential, ids, read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};
use crate::ws::{encode_hub_frame, new_message_id};

/// `POST /v1/tasks/{id}/control`: Append Message or Close (Task write authority or Space
/// `collaborate`).
pub async fn task_control(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let credential = control_credential(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    run_bounded(state.clone(), async move {
        let request: TaskControlRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        request.validate().map_err(invalid_request)?;
        let target = state
            .store
            .control_target(task_id.clone(), credential)
            .await?;
        let payload = request.into_payload(task_id);
        Ok(Json(answer(&state, &target, payload).await).into_response())
    })
    .await
}

/// A malformed control request is `400 InvalidInput`, naming the offending field.
fn invalid_request(error: ControlRequestError) -> ApiError {
    let field = match error {
        ControlRequestError::RequestId => "requestId",
        ControlRequestError::InvalidAfterRound => "afterRound",
        ControlRequestError::BlankMessage
        | ControlRequestError::MessageTooLarge
        | ControlRequestError::UnexpectedMessage => "message",
    };
    ApiError::invalid_field(
        field,
        error.to_string(),
        "see hub-api.md#live-task-control for the request shape",
    )
}

/// Answer one authorized request: locally when the claim rules it out, else by relay.
async fn answer(
    state: &HubState,
    target: &ControlTarget,
    payload: TaskControlPayload,
) -> TaskControlReply {
    let answer = match relay_target(target) {
        Ok(worker_id) => relay(state, worker_id, &payload).await,
        Err(answer) => answer,
    };
    TaskControlReply::answering(&payload, answer)
}

/// The claiming Worker a control request may be relayed to, or the local answer.
///
/// Only a claimed live Task (`starting`, `running`, `idle`, `closing`) with an interactive
/// Executor has a Worker to relay to. The `afterRound` guard is enforced at the Worker's
/// serialized driver, not here.
fn relay_target(target: &ControlTarget) -> Result<&WorkerId, ControlAnswer> {
    let not_live = || ControlAnswer::bare(ControlOutcome::Rejected, ControlReason::TaskNotLive);
    if !target.status.is_claimed() {
        return Err(not_live());
    }
    if target.executor_kind == Some(ExecutorKind::Process) {
        return Err(ControlAnswer::bare(
            ControlOutcome::Unsupported,
            ControlReason::NotInteractive,
        ));
    }
    target.claimed_worker_id.as_ref().ok_or_else(not_live)
}

/// Queue one `task.control` frame on the claiming Worker's current connection and wait,
/// bounded, for its correlated reply.
async fn relay(
    state: &HubState,
    worker_id: &WorkerId,
    payload: &TaskControlPayload,
) -> ControlAnswer {
    let message_id = new_message_id();
    let Some(frame) = encode_hub_frame(
        WorkerWireKind::TaskControl,
        worker_id,
        now_ms(),
        &message_id,
        payload,
    ) else {
        return ControlAnswer::bare(ControlOutcome::Unavailable, ControlReason::WorkerOffline);
    };
    match state.queue_control(worker_id, payload, &message_id, frame) {
        Ok(waiter) => waiter.wait().await,
        Err(answer) => answer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::TaskStatus;

    fn target(status: TaskStatus, kind: Option<ExecutorKind>) -> ControlTarget {
        ControlTarget {
            status,
            claimed_worker_id: Some(WorkerId::new("0000000000000000")),
            executor_kind: kind,
        }
    }

    #[test]
    fn only_a_claimed_live_interactive_task_is_relayed() {
        let rejected = relay_target(&target(TaskStatus::Queued, None)).unwrap_err();
        assert_eq!(rejected.reason, Some(ControlReason::TaskNotLive));
        let process =
            relay_target(&target(TaskStatus::Running, Some(ExecutorKind::Process))).unwrap_err();
        assert_eq!(process.outcome, ControlOutcome::Unsupported);
        assert_eq!(process.reason, Some(ControlReason::NotInteractive));
        assert!(relay_target(&target(TaskStatus::Running, Some(ExecutorKind::Codex))).is_ok());
        for live in [TaskStatus::Starting, TaskStatus::Idle, TaskStatus::Closing] {
            assert!(relay_target(&target(live, Some(ExecutorKind::Codex))).is_ok());
        }
        for dead in [
            TaskStatus::Draft,
            TaskStatus::Held,
            TaskStatus::Finished,
            TaskStatus::Cancelled,
        ] {
            assert_eq!(
                relay_target(&target(dead, Some(ExecutorKind::Codex)))
                    .unwrap_err()
                    .reason,
                Some(ControlReason::TaskNotLive)
            );
        }
        // A released claim can no longer be relayed even while a status is momentarily live.
        let mut released = target(TaskStatus::Idle, Some(ExecutorKind::Codex));
        released.claimed_worker_id = None;
        assert_eq!(
            relay_target(&released).unwrap_err().reason,
            Some(ControlReason::TaskNotLive)
        );
    }
}
