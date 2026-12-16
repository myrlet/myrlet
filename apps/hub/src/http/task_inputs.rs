//! Durable Task inputs: `GET/POST /v1/tasks/{id}/inputs` and explicit resolution of an
//! uncertain batch (`hub-api.md#task-inputs`).
//!
//! Inputs are distinct from the Admin Inbox: they are execution-bearing Task commands
//! persisted in `task_inputs`. Submission is authorized with the existing live-control
//! Task authority (Admin, effective owner, or Space `collaborate`); resolution requires
//! Task write authority (the Task's effective owner or Admin).

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    is_task_input_batch_id, ResolveTaskInputBatchRequest, ResolveTaskInputBatchResponse,
    SubmitTaskInputRequest, TaskId, TaskInputStatus, TaskInputValidationError,
};

use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{
    caller_proof, control_credential, coordination_credential, ids, read_bounded_json, run_bounded,
};
use crate::state::{now_ms, HubState};
use store::access::Coordinator;
use store::task_inputs::SubmitInputOutcome;

async fn reader(state: &HubState, headers: &HeaderMap) -> Result<Coordinator, ApiError> {
    let caller = crate::auth::authenticate(state, headers).await?;
    caller_proof(caller, headers)
}

fn invalid_submit(error: TaskInputValidationError) -> ApiError {
    let field = match error {
        TaskInputValidationError::RequestId => "requestId",
        TaskInputValidationError::BlankMessage | TaskInputValidationError::MessageTooLarge => {
            "message"
        }
        TaskInputValidationError::InvalidAfterRound => "afterRound",
        TaskInputValidationError::InvalidSourceTaskId => "sourceTaskId",
    };
    ApiError::invalid_field(
        field,
        error.to_string(),
        "see hub-api.md#task-inputs for the request shape",
    )
}

/// `GET /v1/tasks/{id}/inputs`: inputs for a fully readable Task.
pub async fn list_inputs(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = reader(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let task_id = ids::task_id(task_id)?;
        let mut status: Option<TaskInputStatus> = None;
        for (key, value) in query {
            if key != "status" || status.is_some() {
                return Err(ApiError::invalid_param(
                    &key,
                    "only one status filter is accepted",
                    "use at most one status=pending|delivered|settled|failed|uncertain",
                ));
            }
            status = Some(TaskInputStatus::parse(&value).ok_or_else(|| {
                ApiError::invalid_param(
                    "status",
                    "status is not a Task input state",
                    "use pending, delivered, settled, failed, or uncertain",
                )
            })?);
        }
        let response = state
            .store
            .list_task_inputs(task_id, caller, status)
            .await?;
        Ok(Json(response).into_response())
    })
    .await
}

/// `POST /v1/tasks/{id}/inputs`: durably persist one followUp input before delivery.
pub async fn submit_input(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let credential = control_credential(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    run_bounded(state.clone(), async move {
        let request: SubmitTaskInputRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        request.validate().map_err(invalid_submit)?;
        let outcome = state
            .store
            .submit_task_input(task_id.clone(), request, credential, now_ms())
            .await?;
        let input = match outcome {
            SubmitInputOutcome::Accepted { input, events, .. } => {
                let input = *input;
                state.publish_events(events);
                crate::task_inputs::drain_task(&state, task_id.clone()).await;
                state
                    .store
                    .read_task_input(task_id, input.id.clone())
                    .await?
                    .unwrap_or(input)
            }
            SubmitInputOutcome::Rejected(reason) => {
                if reason == protocol::ControlReason::RequestIdReused {
                    return Err(ApiError::new(
                        StatusCode::CONFLICT,
                        "IdempotencyConflict",
                        "requestId was reused with a different Task input",
                    ));
                }
                let message = match reason {
                    protocol::ControlReason::Closing => {
                        "the Task is closing and accepts no new inputs"
                    }
                    _ => {
                        "draft, closing, finished, and cancelled Tasks reject new inputs; \
                         held, queued, starting, running, and idle Tasks accept them"
                    }
                };
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "InvalidTransition",
                    message,
                ));
            }
        };
        Ok((StatusCode::CREATED, Json(input)).into_response())
    })
    .await
}

/// `POST /v1/tasks/{id}/inputs/batches/{batchId}/resolve`: explicit Owner resolution of one
/// uncertain batch. Applies to that batch only; never replays unrelated pending inputs.
pub async fn resolve_batch(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, batch_id)): Path<(String, String)>,
    body: Body,
) -> Result<Response, ApiError> {
    let credential = coordination_credential(&state, &headers).await?;
    let task_id: TaskId = ids::task_id(task_id)?;
    if !is_task_input_batch_id(&batch_id) {
        return Err(ApiError::invalid_param(
            "batchId",
            "batchId is not a valid Task input batch identifier",
            "batch ids are the shared input requestId token (1-64 characters of A-Z a-z 0-9 _ -)",
        ));
    }
    run_bounded(state.clone(), async move {
        let request: ResolveTaskInputBatchRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let resolution = request.resolution;
        let (inputs, events) = state
            .store
            .resolve_task_input_batch(
                task_id.clone(),
                batch_id.clone(),
                resolution,
                credential,
                now_ms(),
            )
            .await?;
        state.publish_events(events);
        if resolution == protocol::TaskInputResolution::Retry {
            crate::task_inputs::wake(&state, task_id.clone());
        }
        Ok(Json(ResolveTaskInputBatchResponse {
            task_id,
            batch_id,
            resolution,
            inputs,
        })
        .into_response())
    })
    .await
}
