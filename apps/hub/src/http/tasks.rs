//! Task control-plane handlers: submission, reads, pending edits, cancel, finish,
//! ownership, and activity reads.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    CancelTaskRequest, FinishTaskRequest, PendingTaskUpdate, SubmitTaskResponse,
    TakeOwnershipRequest, TaskBundleImportRequest, TaskCancelPayload, TaskDefinition,
    TaskEligibility, TaskId, TaskReadResponse, TaskStatus, TriggerTaskRequest, WorkerId,
    WorkerWireKind, MAX_WS_FRAME_BYTES,
};
use serde::Serialize;

use crate::auth::{authenticate, require_global_reader};
use crate::config::{MAX_BODY_BYTES, MAX_BUNDLE_BYTES};
use crate::error::ApiError;
use crate::http::ids;
use crate::http::query;
use crate::http::{authorize_command, run_command};
use crate::state::{now_ms, HubState};
use crate::wakeup::spawn_wakeup;
use crate::ws::build_hub_frame;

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
                spawn_wakeup(&state);
            }
            let response = SubmitTaskResponse {
                task: record,
                eligible,
            };
            Ok((StatusCode::CREATED, Json(response)).into_response())
        },
    )
    .await
}

/// `POST /v1/tasks/drafts`: capture a Task without authorizing execution.
///
/// A title suffices; the complete executable definition is required only when an authorized
/// manual trigger releases the existing Task ID.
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
            Ok((StatusCode::CREATED, Json(record)).into_response())
        },
    )
    .await
}

/// `POST /v1/tasks/{id}/trigger`: manually release an existing draft Task.
///
/// The Task ID never changes. A repeat draft also creates exactly one successor draft in the
/// same transaction; the response names it.
pub async fn trigger_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller) = authorize_command(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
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
                spawn_wakeup(&state);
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
                spawn_wakeup(&state);
            }
            Ok((StatusCode::CREATED, Json(response)).into_response())
        },
    )
    .await
}

/// `GET /v1/tasks`: bounded, filtered, keyset-paginated global Task summaries.
///
/// Owner/Admin only. Filters and `cursor` combine with `AND`; the page stays newest-first
/// by `(createdAtMs, id)` and `nextCursor` continues strictly after the last returned Task.
pub async fn list_tasks(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    let request = query::task_list(query)?;
    Ok(Json(state.store.list_tasks(request).await?).into_response())
}

/// `GET /v1/tasks/{id}`: a global reader gets the full Task; a `worker`-tier credential
/// gets its own claimed Task or a one-hop related summary, never anything else.
pub async fn get_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    if caller.is_global() {
        let task = state.store.get_task(task_id.clone()).await?;
        let execution_state = execution_state(&state, &task_id).await;
        return Ok(Json(TaskReadResponse::Full {
            task,
            related: Vec::new(),
            related_truncated: false,
            execution_state,
        })
        .into_response());
    }
    let worker_id = caller.worker_scope()?;
    let read = state
        .store
        .worker_task_read(worker_id, task_id.clone())
        .await?;
    concealed(match read {
        Some(TaskReadResponse::Full {
            task,
            related,
            related_truncated,
            ..
        }) => {
            let execution_state = execution_state(&state, &task_id).await;
            Some(TaskReadResponse::Full {
                task,
                related,
                related_truncated,
                execution_state,
            })
        }
        other => other,
    })
}

/// The claiming Worker's current-connection observation of this Task's live execution, when
/// the Worker still holds the same connection and reported one. Sampled by the heartbeat,
/// never derived from Progress, assistant text, or Task status; a related-only read never
/// carries it.
async fn execution_state(state: &HubState, task_id: &TaskId) -> Option<protocol::ExecutionState> {
    let worker_id = state
        .store
        .dispatched_worker(task_id.clone())
        .await
        .ok()??;
    let connection_id = state.current_connection(&worker_id)?;
    state.execution_state(&worker_id, &connection_id, task_id)
}

/// `GET /v1/tasks/{id}/activity`: a `seq`-ordered Activity page. Owner/Admin for any Task;
/// a Worker only for its own claimed Task.
pub async fn task_activity(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let query::ActivityQuery { after, limit } = query::task_activity(query)?;
    let task_id = ids::task_id(task_id)?;
    if caller.is_global() {
        let page = state.store.task_activity(task_id, after, limit).await?;
        return Ok(Json(page).into_response());
    }
    let worker_id = caller.worker_scope()?;
    concealed(
        state
            .store
            .worker_task_activity(worker_id, task_id, after, limit)
            .await?,
    )
}

/// `GET /v1/tasks/{id}/eligibility`: whether this Task can be claimed, and why not.
///
/// Owner/Admin and a Worker both receive read-only fleet diagnostics. Worker visibility is
/// checked first, and a Task outside that boundary is concealed as `404`.
pub async fn task_eligibility(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    if caller.is_global() {
        let eligibility: TaskEligibility = state
            .store
            .task_eligibility_diagnostics(task_id, state.online_map(), now_ms())
            .await?;
        return Ok(Json(eligibility).into_response());
    }
    let worker_id = caller.worker_scope()?;
    concealed(
        state
            .store
            .worker_task_eligibility(worker_id, task_id, state.online_map(), now_ms())
            .await?,
    )
}

pub async fn get_task_tree(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    if caller.is_global() {
        let query::TreeQuery {
            direction,
            max_depth,
            limit,
        } = query::task_tree(query)?;
        let tree = state
            .store
            .get_task_tree(task_id, direction, max_depth, limit)
            .await?;
        return Ok(Json(tree).into_response());
    }
    // Worker-scoped tree reads are always the anchor Task plus the fixed one-hop related
    // page. Traversal bounds apply only to the global bounded walk, so reject them rather
    // than accept parameters that have no effect.
    query::worker_task_tree(query)?;
    let worker_id = caller.worker_scope()?;
    concealed(state.store.worker_task_tree(worker_id, task_id).await?)
}

/// Map an optional Worker-scoped read to JSON, concealing an out-of-scope Task as `404`.
fn concealed<T: Serialize>(value: Option<T>) -> Result<Response, ApiError> {
    value
        .map(|value| Json(value).into_response())
        .ok_or_else(ApiError::not_found)
}

/// `POST /v1/tasks/{id}`: edits to an unclaimed Task the caller has authority over.
pub async fn update_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller) = authorize_command(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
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
            if record.status == TaskStatus::Queued {
                spawn_wakeup(&state);
            }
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
    let (key, caller) = authorize_command(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: CancelTaskRequest| async move {
            let (record, claimed_worker, event, replay) = state
                .store
                .cancel_task(key, task_id, request, caller, now_ms())
                .await?;
            state.publish_event(event);
            if let (Some(worker_id), false) = (claimed_worker, replay) {
                send_cancel(&state, &record.id, &worker_id, record.cancel_reason.clone());
            }
            Ok(Json(record).into_response())
        },
    )
    .await
}

pub async fn finish_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller) = authorize_command(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: FinishTaskRequest| async move {
            let (record, events, _) = state
                .store
                .finish_coordination_task(key, task_id, request, caller, now_ms())
                .await?;
            state.publish_events(events);
            spawn_wakeup(&state);
            Ok(Json(record).into_response())
        },
    )
    .await
}

/// `POST /v1/tasks/{id}/owner`: unconditionally take ownership of a Task.
pub async fn take_ownership(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller) = authorize_command(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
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
