//! `POST /v1/tasks/{id}/control`: relay one live append/interrupt/close request to the
//! claiming Worker (`hub-api.md#live-task-control`).
//!
//! Authorization and request shape keep their ordinary HTTP errors; every condition after
//! that is a `200 TaskControlReply`, except an Interrupt that is invalid for the Task's
//! current state, which is `409 InvalidTransition`. Nothing is persisted here: the Hub
//! forwards an optional `afterRound` compare-and-act guard, and the Worker's serialized
//! driver enforces it, correlating the started/settled Round and request ID. An Interrupt
//! on an already-`idle` Task is an idempotent success without Worker relay.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, ControlRequestError,
    ExecutorKind, TaskControlPayload, TaskControlReply, TaskControlRequest, TaskStatus, WorkerId,
    WorkerWireKind,
};
use store::commands::ControlTarget;

use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{control_credential, ids, read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};
use crate::ws::{encode_hub_frame, new_message_id};

/// `POST /v1/tasks/{id}/control`: Append, Interrupt, or Close (Task write authority or
/// Space `collaborate`).
pub async fn task_control(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let credential = control_credential(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    let request: TaskControlRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
    let reply = control_task(&state, credential, task_id, request).await?;
    Ok(Json(reply).into_response())
}

/// Apply one validated live-control request with an already-authorized coordinator.
pub(crate) async fn control_task(
    state: &HubState,
    credential: store::access::Coordinator,
    task_id: protocol::TaskId,
    request: TaskControlRequest,
) -> Result<TaskControlReply, ApiError> {
    // The shared command permit covers only validation and the short Store read. The
    // Worker relay below is admitted by its own fixed pool instead of retaining a
    // command permit for up to the full control-reply timeout.
    let (payload, target) = run_bounded(state.clone(), async {
        request.validate().map_err(invalid_request)?;
        let target = state
            .store
            .control_target(task_id.clone(), credential)
            .await?;
        if request.operation() == ControlOperation::Interrupt {
            interrupt_state(&target)?;
        }
        let payload = request.into_payload(task_id);
        let target = route_target(&target, payload.operation);
        Ok::<_, ApiError>((payload, target))
    })
    .await?;
    let _relay_permit = match &target {
        Target::Relay(_) => Some(super::acquire_ingress_permit(
            state,
            &state.control_relay_permits,
        )?),
        Target::Local(_) => None,
    };
    Ok(answer(state, payload, target).await)
}

/// A malformed control request is `400 InvalidInput`, naming the offending field.
fn invalid_request(error: ControlRequestError) -> ApiError {
    let field = match error {
        ControlRequestError::RequestId => "requestId",
        ControlRequestError::InvalidAfterRound => "afterRound",
        ControlRequestError::BlankMessage | ControlRequestError::MessageTooLarge => "message",
    };
    ApiError::invalid_field(
        field,
        error.to_string(),
        "see hub-api.md#live-task-control for the request shape",
    )
}

/// Interrupt is accepted only for `running` (relayed) or `idle` (idempotent no-op);
/// `starting`, `draft`, `queued`, `held`, `closing`, `finished`, `failed`, and `cancelled` reject with
/// `409 InvalidTransition`.
fn interrupt_state(target: &ControlTarget) -> Result<(), ApiError> {
    match target.status {
        TaskStatus::Running | TaskStatus::Idle => Ok(()),
        _ => Err(ApiError::from(store::StoreError::InvalidTransition)),
    }
}

/// Forward one Hub-routed message to a Task through the ordinary Append control path,
/// preserving its authorization, correlation, and outcome semantics.
async fn append_authorized(
    state: &HubState,
    task_id: protocol::TaskId,
    credential: store::access::Coordinator,
    request_id: String,
    message: String,
) -> Result<TaskControlReply, ApiError> {
    let target = state
        .store
        .control_target(task_id.clone(), credential)
        .await?;
    let payload = TaskControlPayload {
        task_id,
        request_id,
        operation: ControlOperation::Append,
        message: Some(message),
        after_round: None,
    };
    let target = route_target(&target, payload.operation);
    Ok(answer(state, payload, target).await)
}

/// Forward one Inbox answer to its immutable originating Task.
pub(crate) async fn append_for_inbox(
    state: &HubState,
    task_id: protocol::TaskId,
    credential: store::access::Coordinator,
    request_id: String,
    message: String,
) -> Result<TaskControlReply, ApiError> {
    append_authorized(state, task_id, credential, request_id, message).await
}

/// Forward one Space Chat mention to its resolved live Task.
pub(crate) async fn append_for_chat(
    state: &HubState,
    task_id: protocol::TaskId,
    credential: store::access::Coordinator,
    request_id: String,
    message: String,
) -> Result<TaskControlReply, ApiError> {
    append_authorized(state, task_id, credential, request_id, message).await
}

/// Answer one authorized request: locally when the claim or state rules it out, else by
/// relay.
async fn answer(state: &HubState, payload: TaskControlPayload, target: Target) -> TaskControlReply {
    let answer = match target {
        Target::Local(answer) => answer,
        Target::Relay(worker_id) => relay(state, &worker_id, &payload).await,
    };
    TaskControlReply::answering(&payload, answer)
}

/// Where an authorized control request goes.
#[derive(Debug)]
enum Target {
    Local(ControlAnswer),
    Relay(WorkerId),
}

/// The claiming Worker a control request may be relayed to, or the local answer.
///
/// Only a claimed live Task (`starting`, `running`, `idle`, `closing`) with an interactive
/// Executor has a Worker to relay to. New Append requests are rejected locally while the
/// Task is `closing`; the Worker-side serialized Closing gate remains the race-safe final
/// boundary. An Interrupt on an already-`idle` Task is an idempotent success without relay.
/// The `afterRound` guard is enforced at the Worker's serialized driver, not here.
fn relay_target(
    target: &ControlTarget,
    operation: ControlOperation,
) -> Result<Target, ControlAnswer> {
    let not_live = || ControlAnswer::bare(ControlOutcome::Rejected, ControlReason::TaskNotLive);
    if operation == ControlOperation::Interrupt && target.status == TaskStatus::Idle {
        return Ok(Target::Local(ControlAnswer {
            outcome: ControlOutcome::Accepted,
            reason: None,
            round_number: None,
            starts_round: false,
        }));
    }
    if !target.status.is_claimed() {
        return Err(not_live());
    }
    if operation == ControlOperation::Append && target.status == TaskStatus::Closing {
        return Err(ControlAnswer::bare(
            ControlOutcome::Rejected,
            ControlReason::Closing,
        ));
    }
    if target.executor_kind == Some(ExecutorKind::Process) {
        return Err(ControlAnswer::bare(
            ControlOutcome::Unsupported,
            ControlReason::NotInteractive,
        ));
    }
    let worker_id = target.claimed_worker_id.as_ref().ok_or_else(not_live)?;
    Ok(Target::Relay(worker_id.clone()))
}

fn route_target(target: &ControlTarget, operation: ControlOperation) -> Target {
    match relay_target(target, operation) {
        Ok(target) => target,
        Err(answer) => Target::Local(answer),
    }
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
            claimed_worker_id: Some(WorkerId::new("0000000000000000").unwrap()),
            executor_kind: kind,
        }
    }

    #[test]
    fn only_a_claimed_live_interactive_task_is_relayed() {
        let rejected =
            relay_target(&target(TaskStatus::Queued, None), ControlOperation::Append).unwrap_err();
        assert_eq!(rejected.reason, Some(ControlReason::TaskNotLive));
        let process = relay_target(
            &target(TaskStatus::Running, Some(ExecutorKind::Process)),
            ControlOperation::Append,
        )
        .unwrap_err();
        assert_eq!(process.outcome, ControlOutcome::Unsupported);
        assert_eq!(process.reason, Some(ControlReason::NotInteractive));
        assert!(matches!(
            relay_target(
                &target(TaskStatus::Running, Some(ExecutorKind::Codex)),
                ControlOperation::Append
            ),
            Ok(Target::Relay(_))
        ));
        for live in [TaskStatus::Starting, TaskStatus::Closing] {
            assert!(matches!(
                relay_target(
                    &target(live, Some(ExecutorKind::Codex)),
                    ControlOperation::Close
                ),
                Ok(Target::Relay(_))
            ));
        }
        // A new Append is rejected locally while closing; the Worker gate stays the final race
        // boundary.
        let closing = relay_target(
            &target(TaskStatus::Closing, Some(ExecutorKind::Codex)),
            ControlOperation::Append,
        )
        .unwrap_err();
        assert_eq!(
            (closing.outcome, closing.reason),
            (ControlOutcome::Rejected, Some(ControlReason::Closing))
        );
        for dead in [
            TaskStatus::Draft,
            TaskStatus::Held,
            TaskStatus::Finished,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ] {
            assert_eq!(
                relay_target(
                    &target(dead, Some(ExecutorKind::Codex)),
                    ControlOperation::Append
                )
                .unwrap_err()
                .reason,
                Some(ControlReason::TaskNotLive)
            );
        }
        // A released claim can no longer be relayed even while a status is momentarily live.
        let mut released = target(TaskStatus::Idle, Some(ExecutorKind::Codex));
        released.claimed_worker_id = None;
        assert_eq!(
            relay_target(&released, ControlOperation::Append)
                .unwrap_err()
                .reason,
            Some(ControlReason::TaskNotLive)
        );
    }

    #[test]
    fn idle_interrupt_is_idempotent_and_other_states_reject() {
        let idle = target(TaskStatus::Idle, Some(ExecutorKind::Codex));
        match relay_target(&idle, ControlOperation::Interrupt).unwrap() {
            Target::Local(answer) => assert_eq!(answer.outcome, ControlOutcome::Accepted),
            Target::Relay(_) => panic!("idle interrupt must not be relayed"),
        }
        let running = target(TaskStatus::Running, Some(ExecutorKind::Codex));
        assert!(matches!(
            relay_target(&running, ControlOperation::Interrupt),
            Ok(Target::Relay(_))
        ));
        for status in [
            TaskStatus::Starting,
            TaskStatus::Draft,
            TaskStatus::Held,
            TaskStatus::Queued,
            TaskStatus::Closing,
            TaskStatus::Finished,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ] {
            assert!(interrupt_state(&target(status, Some(ExecutorKind::Codex))).is_err());
        }
        assert!(interrupt_state(&target(TaskStatus::Running, None)).is_ok());
        assert!(interrupt_state(&target(TaskStatus::Idle, None)).is_ok());
    }
}
