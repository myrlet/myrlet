//! Task control-plane handlers: submission, reads, pending edits, cancel, finish,
//! ownership, and activity reads.

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{
    CancelTaskRequest, FinishTaskRequest, SubmitTaskResponse, TakeOwnershipRequest,
    TaskBundleImportRequest, TaskCancelPayload, TaskCursor, TaskDefinition, TaskEligibility,
    TaskId, TaskListQuery, TaskReadResponse, TaskStatus, TaskTreeDirection, UpdateTaskRequest,
    WorkerId, WorkerWireKind,
};

use crate::auth::{authenticate, require_global_reader};
use crate::config::{MAX_BODY_BYTES, MAX_BUNDLE_BYTES};
use crate::error::ApiError;
use crate::http::{authorize_command, read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};
use crate::wakeup::spawn_wakeup;
use crate::ws::build_hub_frame;

/// Stored free text; an absent value reads as `None`.
type Text = String;

const MAX_TREE_DEPTH: u8 = 5;
const DEFAULT_TREE_LIMIT: usize = 200;
const MAX_TREE_LIMIT: usize = 500;
const DEFAULT_TASK_LIST_LIMIT: usize = 500;
const MAX_TASK_LIST_LIMIT: usize = 2_000;
const DEFAULT_ACTIVITY_LIMIT: usize = 200;
const MAX_ACTIVITY_LIMIT: usize = 1_000;

/// `POST /v1/tasks`: submit one Task, which authorizes it for execution.
pub async fn create_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, owner) = authorize_command(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let definition: TaskDefinition = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (record, event, _) = state
            .store
            .create_task(key, definition, owner, now_ms())
            .await?;
        state.publish_event(event);
        let eligible = record.status == TaskStatus::Queued;
        if eligible {
            spawn_wakeup(&state);
        }
        let response = SubmitTaskResponse {
            task: record,
            eligible,
        };
        Ok((StatusCode::CREATED, Json(response)).into_response())
    })
    .await
}

pub async fn import_bundle(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, owner) = authorize_command(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: TaskBundleImportRequest = read_bounded_json(body, MAX_BUNDLE_BYTES).await?;
        let (response, events, _) = state
            .store
            .import_bundle(key, request, owner, now_ms())
            .await?;
        for event in events {
            state.publish_event(Some(event));
        }
        if !response.eligible_task_ids.is_empty() {
            spawn_wakeup(&state);
        }
        Ok((StatusCode::CREATED, Json(response)).into_response())
    })
    .await
}

/// `GET /v1/tasks`: bounded, filtered, keyset-paginated global Task summaries.
///
/// Owner/Admin only. Filters and `cursor` combine with `AND`; the page stays newest-first
/// by `(createdAtMs, id)` and `nextCursor` continues strictly after the last returned Task.
pub async fn list_tasks(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    let mut request = TaskListQuery {
        limit: Some(DEFAULT_TASK_LIST_LIMIT),
        ..Default::default()
    };
    for (name, value) in &query {
        match name.as_str() {
            "limit" => request.limit = Some(bounded(value, "limit")?.clamp(1, MAX_TASK_LIST_LIMIT)),
            "status" => request.status = Some(parse_status(value)?),
            "parentTaskId" => request.parent_task_id = Some(TaskId::new(value)),
            "category" => request.category = Some(value.clone()),
            "claimedWorkerId" => request.claimed_worker_id = Some(WorkerId::new(value)),
            "ownerWorkerId" => request.owner_worker_id = Some(WorkerId::new(value)),
            "cursor" => {
                TaskCursor::decode(value).ok_or_else(|| {
                    ApiError::bad_request("cursor is not a cursor this Hub issued")
                })?;
                request.cursor = Some(value.clone());
            }
            _ => {}
        }
    }
    Ok(Json(state.store.list_tasks(request).await?).into_response())
}

/// Parse a `status` filter into one of the five Task states.
fn parse_status(raw: &str) -> Result<TaskStatus, ApiError> {
    match raw {
        "held" => Ok(TaskStatus::Held),
        "queued" => Ok(TaskStatus::Queued),
        "dispatched" => Ok(TaskStatus::Dispatched),
        "finished" => Ok(TaskStatus::Finished),
        "cancelled" => Ok(TaskStatus::Cancelled),
        _ => Err(ApiError::bad_request(
            "status must be held, queued, dispatched, finished, or cancelled",
        )),
    }
}

/// `GET /v1/tasks/{id}`: a global reader gets the full Task; a `worker`-tier credential
/// gets its own claimed Task or a one-hop related summary, never anything else.
pub async fn get_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let task_id = TaskId::new(task_id);
    if caller.is_global() {
        let task = state.store.get_task(task_id).await?;
        return Ok(Json(TaskReadResponse {
            task: Some(task),
            summary: None,
            related: Vec::new(),
            related_truncated: false,
        })
        .into_response());
    }
    let worker_id = caller.worker_scope()?;
    match state.store.worker_task_read(worker_id, task_id).await? {
        Some(read) => Ok(Json(read).into_response()),
        // Conceal a Task outside the Worker's visibility boundary.
        None => Err(ApiError::from(myrlet_store::StoreError::NotFound)),
    }
}

/// `GET /v1/tasks/{id}/activity`: a `seq`-ordered Activity page. Owner/Admin for any Task;
/// a Worker only for its own claimed Task.
pub async fn task_activity(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let after = match query.get("after") {
        Some(raw) => Some(
            raw.parse::<u64>()
                .map_err(|_| ApiError::bad_request("after must be a sequence number"))?,
        ),
        None => None,
    };
    let limit = match query.get("limit") {
        Some(raw) => bounded(raw, "limit")?.clamp(1, MAX_ACTIVITY_LIMIT),
        None => DEFAULT_ACTIVITY_LIMIT,
    };
    let task_id = TaskId::new(task_id);
    if caller.is_global() {
        let page = state.store.task_activity(task_id, after, limit).await?;
        return Ok(Json(page).into_response());
    }
    let worker_id = caller.worker_scope()?;
    match state
        .store
        .worker_task_activity(worker_id, task_id, after, limit)
        .await?
    {
        Some(page) => Ok(Json(page).into_response()),
        None => Err(ApiError::from(myrlet_store::StoreError::NotFound)),
    }
}

/// `GET /v1/tasks/{id}/eligibility`: whether this Task can be claimed, and why not.
///
/// Owner/Admin receive the base claimability plus read-only fleet diagnostics. A Worker
/// receives the base fields for its claimed or directly related Task (its view does not
/// include the global fleet).
pub async fn task_eligibility(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let task_id = TaskId::new(task_id);
    if caller.is_global() {
        let eligibility: TaskEligibility = state
            .store
            .task_eligibility_diagnostics(task_id, state.online_map(), now_ms())
            .await?;
        return Ok(Json(eligibility).into_response());
    }
    let worker_id = caller.worker_scope()?;
    match state
        .store
        .worker_task_eligibility(worker_id, task_id)
        .await?
    {
        Some(eligibility) => Ok(Json(eligibility).into_response()),
        None => Err(ApiError::from(myrlet_store::StoreError::NotFound)),
    }
}

pub async fn get_task_tree(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let mut direction = TaskTreeDirection::Descendants;
    let mut max_depth = MAX_TREE_DEPTH;
    let mut limit = DEFAULT_TREE_LIMIT;
    for (name, value) in &query {
        match name.as_str() {
            "direction" if value == "descendants" => direction = TaskTreeDirection::Descendants,
            "direction" if value == "ancestors" => direction = TaskTreeDirection::Ancestors,
            "direction" => return Err(ApiError::bad_request("unknown direction value")),
            "maxDepth" => {
                let depth = bounded(value, "maxDepth")?.clamp(1, usize::from(MAX_TREE_DEPTH));
                max_depth = u8::try_from(depth).unwrap_or(MAX_TREE_DEPTH);
            }
            "limit" => limit = bounded(value, "limit")?.clamp(1, MAX_TREE_LIMIT),
            _ => {}
        }
    }
    let task_id = TaskId::new(task_id);
    if caller.is_global() {
        let tree = state
            .store
            .get_task_tree(task_id, direction, max_depth, limit)
            .await?;
        return Ok(Json(tree).into_response());
    }
    let worker_id = caller.worker_scope()?;
    match state.store.worker_task_tree(worker_id, task_id).await? {
        Some(tree) => Ok(Json(tree).into_response()),
        None => Err(ApiError::from(myrlet_store::StoreError::NotFound)),
    }
}

fn bounded(raw: &str, name: &str) -> Result<usize, ApiError> {
    raw.parse()
        .map_err(|_| ApiError::bad_request(format!("{name} must be a positive integer")))
}

/// `POST /v1/tasks/{id}`: edits to an unclaimed Task the caller has authority over.
pub async fn update_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller) = authorize_command(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: UpdateTaskRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (record, event, _) = state
            .store
            .update_task(key, TaskId::new(task_id), request, caller, now_ms())
            .await?;
        state.publish_event(event);
        if record.status == TaskStatus::Queued {
            spawn_wakeup(&state);
        }
        Ok(Json(record).into_response())
    })
    .await
}

pub async fn cancel_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller) = authorize_command(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: CancelTaskRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (record, claimed_worker, event, replay) = state
            .store
            .cancel_task(key, TaskId::new(task_id), request, caller, now_ms())
            .await?;
        state.publish_event(event);
        if let (Some(worker_id), false) = (claimed_worker, replay) {
            send_cancel(&state, &record.id, &worker_id, record.cancel_reason.clone());
        }
        Ok(Json(record).into_response())
    })
    .await
}

pub async fn finish_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller) = authorize_command(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: FinishTaskRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (record, event, _) = state
            .store
            .finish_coordination_task(key, TaskId::new(task_id), request, caller, now_ms())
            .await?;
        state.publish_event(event);
        spawn_wakeup(&state);
        Ok(Json(record).into_response())
    })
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
    run_bounded(state.clone(), async move {
        // The body is an empty object; read it so a malformed body is rejected.
        let _: TakeOwnershipRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (record, event, _) = state
            .store
            .take_ownership(key, TaskId::new(task_id), caller, now_ms())
            .await?;
        state.publish_event(event);
        Ok(Json(record).into_response())
    })
    .await
}

/// Best-effort `task.cancel` for the live connection of a just-cancelled Task.
fn send_cancel(state: &HubState, task_id: &TaskId, worker_id: &WorkerId, reason: Option<Text>) {
    let payload = TaskCancelPayload {
        task_id: task_id.clone(),
        reason,
    };
    if let Some(frame) = build_hub_frame(WorkerWireKind::TaskCancel, worker_id, now_ms(), payload) {
        let _ = state.send_to_worker(worker_id, frame);
    }
}
