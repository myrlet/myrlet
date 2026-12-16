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
    AppendDelivery, ControlAnswer, ControlOperation, ControlOutcome, ControlReason,
    ControlRequestError, ExecutorKind, TaskControlPayload, TaskControlReply, TaskControlRequest,
    TaskId, TaskInputStatus, WorkerId, WorkerWireKind,
};
use store::commands::ControlTarget;
use store::task_inputs::SubmitInputOutcome;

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
        let operation = request.operation;
        let delivery = request.delivery.unwrap_or(AppendDelivery::FollowUp);
        // Append defaults to durable followUp: persist before any delivery attempt. Only
        // explicit steer uses the ephemeral synchronous live-control relay.
        if operation == ControlOperation::Append && delivery == AppendDelivery::FollowUp {
            return submit_follow_up(&state, task_id, request, credential).await;
        }
        let target = state
            .store
            .control_target(task_id.clone(), credential)
            .await?;
        // Previously accepted inputs must drain before a graceful Close latches; try once
        // synchronously before forwarding the Close frame.
        if operation == ControlOperation::Close {
            crate::task_inputs::drain_task(&state, task_id.clone()).await;
        }
        let payload = request.into_payload(task_id.clone());
        let answer = answer(&state, &target, payload).await;
        let closed =
            operation == ControlOperation::Close && answer.outcome == ControlOutcome::Accepted;
        if !closed {
            // A completed live request may release control-busy for pending durable inputs.
            crate::task_inputs::wake(&state, task_id);
        }
        Ok(Json(answer).into_response())
    })
    .await
}

/// Persist one durable followUp input and attempt an immediate delivery drain.
///
/// Acceptance is the SQLite commit; the reply reports both the durable input identity/status
/// and, when the immediate drain produced one, the correlated delivery outcome. Temporary
/// Worker-offline / control-busy conditions remain accepted with inputStatus pending.
async fn submit_follow_up(
    state: &HubState,
    task_id: TaskId,
    request: TaskControlRequest,
    credential: store::access::Coordinator,
) -> Result<Response, ApiError> {
    let request_id = request.request_id.clone();
    let message = request.message.clone().unwrap_or_default();
    let submit_request = protocol::SubmitTaskInputRequest {
        request_id: request_id.clone(),
        message,
        after_round: request.after_round,
        source_task_id: request.source_task_id.clone(),
    };
    let outcome = state
        .store
        .submit_task_input(task_id.clone(), submit_request, credential, now_ms())
        .await?;
    let (input, events) = match outcome {
        SubmitInputOutcome::Accepted { input, events, .. } => (*input, events),
        SubmitInputOutcome::Rejected(reason) => {
            let reply = TaskControlReply {
                task_id,
                request_id,
                operation: ControlOperation::Append,
                outcome: ControlOutcome::Rejected,
                delivery: Some(AppendDelivery::FollowUp),
                reason: Some(reason),
                round_number: None,
                starts_round: false,
                input_id: None,
                input_status: None,
                batch_id: None,
                target_round_number: None,
            };
            return Ok(Json(reply).into_response());
        }
    };
    state.publish_events(events);
    crate::task_inputs::drain_task(state, task_id.clone()).await;
    let input = state
        .store
        .read_task_input(task_id.clone(), input.id.clone())
        .await?
        .unwrap_or(input);
    let reason = input.reason.as_deref().and_then(|raw| {
        serde_json::from_value::<ControlReason>(serde_json::Value::String(raw.to_owned())).ok()
    });
    let outcome = match input.status {
        TaskInputStatus::Pending | TaskInputStatus::Delivered | TaskInputStatus::Settled => {
            ControlOutcome::Accepted
        }
        TaskInputStatus::Failed => match reason {
            Some(ControlReason::NotInteractive | ControlReason::NotSupported) => {
                ControlOutcome::Unsupported
            }
            _ => ControlOutcome::Rejected,
        },
        TaskInputStatus::Uncertain => ControlOutcome::Uncertain,
    };
    let reply = TaskControlReply {
        task_id,
        request_id,
        operation: ControlOperation::Append,
        outcome,
        delivery: Some(AppendDelivery::FollowUp),
        reason,
        round_number: input.target_round_number,
        starts_round: false,
        input_id: Some(input.id),
        input_status: Some(input.status),
        batch_id: input.batch_id,
        target_round_number: input.target_round_number,
    };
    Ok(Json(reply).into_response())
}

/// A malformed control request is `400 InvalidInput`, naming the offending field.
fn invalid_request(error: ControlRequestError) -> ApiError {
    let field = match error {
        ControlRequestError::RequestId => "requestId",
        ControlRequestError::InvalidAfterRound => "afterRound",
        ControlRequestError::SourceTaskId => "sourceTaskId",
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
