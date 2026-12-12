//! `POST /v1/tasks/{id}/control`: relay one live append request to the claiming Worker
//! (`hub-api.md#live-task-control`).
//!
//! Authorization and request shape keep their ordinary HTTP errors; every condition after
//! that is a `200 TaskControlReply`. Nothing is persisted: no event, Task column or
//! idempotency record is written, because `requestId` is the end-to-end correlation key.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    ControlAnswer, ControlOutcome, ControlReason, ControlRequestError, ExecutorKind,
    TaskControlPayload, TaskControlReply, TaskControlRequest, TaskStatus, WorkerId, WorkerWireKind,
};
use store::commands::ControlTarget;

use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{coordination_credential, ids, read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};
use crate::ws::{encode_hub_frame, new_message_id};

/// `POST /v1/tasks/{id}/control`: Append Message (Task write authority).
pub async fn task_control(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let credential = coordination_credential(&state, &headers).await?;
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
fn relay_target(target: &ControlTarget) -> Result<&WorkerId, ControlAnswer> {
    let not_dispatched =
        || ControlAnswer::bare(ControlOutcome::Rejected, ControlReason::TaskNotDispatched);
    if target.status != TaskStatus::Dispatched {
        return Err(not_dispatched());
    }
    if target.executor_kind == Some(ExecutorKind::Process) {
        return Err(ControlAnswer::bare(
            ControlOutcome::Unsupported,
            ControlReason::NotInteractive,
        ));
    }
    target.claimed_worker_id.as_ref().ok_or_else(not_dispatched)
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

    fn target(status: TaskStatus, kind: Option<ExecutorKind>) -> ControlTarget {
        ControlTarget {
            status,
            claimed_worker_id: Some(WorkerId::new("0000000000000000")),
            executor_kind: kind,
        }
    }

    #[test]
    fn only_a_dispatched_interactive_claim_is_relayed() {
        let rejected = relay_target(&target(TaskStatus::Queued, None)).unwrap_err();
        assert_eq!(rejected.reason, Some(ControlReason::TaskNotDispatched));
        let process =
            relay_target(&target(TaskStatus::Dispatched, Some(ExecutorKind::Process))).unwrap_err();
        assert_eq!(process.outcome, ControlOutcome::Unsupported);
        assert_eq!(process.reason, Some(ControlReason::NotInteractive));
        assert!(relay_target(&target(TaskStatus::Dispatched, Some(ExecutorKind::Codex))).is_ok());
    }
}
