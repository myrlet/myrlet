//! Task submission and management commands.

mod reads;

pub use reads::{
    get_task, get_task_tree, list_tasks, task_activity, task_eligibility, task_round, task_rounds,
};

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    CancelTaskRequest, PendingTaskUpdate, SubmitTaskResponse, TakeOwnershipRequest,
    TaskBundleImportRequest, TaskCancelPayload, TaskDefinition, TaskId, TaskStatus,
    TriggerTaskRequest, WorkerId, WorkerWireKind, MAX_WS_FRAME_BYTES,
};

use crate::config::{MAX_BODY_BYTES, MAX_BUNDLE_BYTES};
use crate::error::ApiError;
use crate::http::{authorize_command, ids, run_command};
use crate::state::{now_ms, HubState};
use crate::wakeup::{context_changed, request_wakeup};
use crate::ws::build_hub_frame;

async fn authorize_task_command(
    state: &HubState,
    headers: &HeaderMap,
    task_id: String,
) -> Result<(String, store::access::Coordinator, TaskId), ApiError> {
    let (key, caller) = authorize_command(state, headers).await?;
    Ok((key, caller, ids::task_id(task_id)?))
}

fn created(value: impl serde::Serialize) -> Response {
    (StatusCode::CREATED, Json(value)).into_response()
}

/// `POST /v1/tasks`: submit one Task, which authorizes it for execution.
pub async fn create_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, owner) = authorize_command(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |definition: TaskDefinition| async move {
            let (record, events, _) = state
                .store
                .create_task(key, definition, owner, now_ms())
                .await?;
            state.publish_events(events);
            let eligible = record.status == TaskStatus::Queued;
            if eligible {
                request_wakeup(&state);
            }
            let response = SubmitTaskResponse {
                task: record,
                eligible,
            };
            Ok(created(response))
        },
    )
    .await
}

/// `POST /v1/tasks/drafts`: capture a Task without authorizing execution.
///
/// A title suffices for an unscheduled draft. Arming requires a complete definition.
pub async fn create_draft(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, owner) = authorize_command(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |definition: TaskDefinition| async move {
            let (record, events, _) = state
                .store
                .create_draft(key, definition, owner, now_ms())
                .await?;
            state.publish_events(events);
            Ok(created(record))
        },
    )
    .await
}

/// `POST /v1/tasks/{id}/trigger`: manually release an existing draft Task.
///
/// The Task ID stays the same.
pub async fn trigger_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller, task_id) = authorize_task_command(&state, &headers, task_id).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: TriggerTaskRequest| async move {
            let (response, events, _) = state
                .store
                .trigger_task(key, task_id, request, caller, now_ms())
                .await?;
            state.publish_events(events);
            if response.status == TaskStatus::Queued {
                request_wakeup(&state);
            }
            Ok(Json(response).into_response())
        },
    )
    .await
}

pub async fn import_bundle(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, owner) = authorize_command(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BUNDLE_BYTES,
        move |request: TaskBundleImportRequest| async move {
            let (response, events, _) = state
                .store
                .import_bundle(key, request, owner, now_ms())
                .await?;
            state.publish_events(events);
            if !response.eligible_task_ids.is_empty() {
                request_wakeup(&state);
            }
            Ok(created(response))
        },
    )
    .await
}

/// `PATCH /v1/tasks/{id}`: edits to an unclaimed Task the caller has authority over.
pub async fn update_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller, task_id) = authorize_task_command(&state, &headers, task_id).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: PendingTaskUpdate| async move {
            let (record, events, _) = state
                .store
                .update_task(key, task_id, request, caller, now_ms())
                .await?;
            state.publish_events(events);
            // An edit may shrink the Task's Context, so refused claims are hinted again.
            context_changed(&state);
            Ok(Json(record).into_response())
        },
    )
    .await
}

pub async fn cancel_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller, task_id) = authorize_task_command(&state, &headers, task_id).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: CancelTaskRequest| async move {
            let record = cancel_task_authorized(&state, key, task_id, request, caller).await?;
            Ok(Json(record).into_response())
        },
    )
    .await
}

/// Cancel one Task with an already-authorized coordinator, publishing its event and
/// notifying the claiming Worker's live connection.
pub(crate) async fn cancel_task_authorized(
    state: &HubState,
    key: String,
    task_id: TaskId,
    request: CancelTaskRequest,
    caller: store::access::Coordinator,
) -> Result<protocol::TaskReceipt, ApiError> {
    request.validate().map_err(|message| {
        ApiError::invalid_field("reason", message, "shorten the cancel reason")
    })?;
    let reason = request.reason.clone();
    let (record, claimed_worker, event, replay) = state
        .store
        .cancel_task(key, task_id, request, caller, now_ms())
        .await?;
    state.publish_event(event);
    if let (Some(worker_id), false) = (claimed_worker, replay) {
        send_cancel(state, &record.id, &worker_id, reason);
    }
    Ok(record)
}

/// `POST /v1/tasks/{id}/owner`: unconditionally take ownership of a Task.
pub async fn take_ownership(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller, task_id) = authorize_task_command(&state, &headers, task_id).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |_: TakeOwnershipRequest| async move {
            let (record, events, _) = state
                .store
                .take_ownership(key, task_id, caller, now_ms())
                .await?;
            state.publish_events(events);
            Ok(Json(record).into_response())
        },
    )
    .await
}

/// Best-effort `task.cancel` for the live connection of a just-cancelled Task.
///
/// A frame that cannot be queued (Worker offline, or its full queue just forced a
/// reconnect) is not an HTTP failure: the durable Task row plus `worker.hello` replay is
/// the delivery mechanism.
fn send_cancel(state: &HubState, task_id: &TaskId, worker_id: &WorkerId, reason: Option<String>) {
    let payload = TaskCancelPayload {
        task_id: task_id.clone(),
        reason,
    };
    let Some(frame) = build_hub_frame(WorkerWireKind::TaskCancel, worker_id, now_ms(), payload)
    else {
        return;
    };
    // Defense in depth: the bounded reason keeps this unreachable, but a frame the WSS
    // transport would reject must never be queued or written.
    if frame.len() > MAX_WS_FRAME_BYTES {
        tracing::error!(
            %task_id,
            %worker_id,
            "task.cancel frame exceeds the WSS frame bound"
        );
        return;
    }
    if !state.send_or_reconnect(worker_id, frame) {
        tracing::debug!(
            %task_id,
            %worker_id,
            "task.cancel was not queued; replay on reconnect delivers it"
        );
    }
}
