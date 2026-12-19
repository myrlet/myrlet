//! Task control-plane handlers: submission, reads, pending edits, cancel, ownership,
//! Round and Activity reads.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    CancelTaskRequest, PendingTaskUpdate, SubmitTaskResponse, TakeOwnershipRequest,
    TaskBundleImportRequest, TaskCancelPayload, TaskDefinition, TaskEligibility, TaskId,
    TaskReadResponse, TaskStatus, TriggerTaskRequest, WorkerId, WorkerWireKind, MAX_WS_FRAME_BYTES,
};
use serde::Serialize;

use crate::auth::authenticate;
use crate::config::{MAX_BODY_BYTES, MAX_BUNDLE_BYTES};
use crate::error::ApiError;
use crate::http::freshness::TaskFreshness;
use crate::http::ids;
use crate::http::query;
use crate::http::{authorize_command, run_command};
use crate::state::{now_ms, HubState};
use crate::wakeup::{context_changed, request_wakeup};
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
            let eligible = record.status == Some(TaskStatus::Queued);
            if eligible {
                request_wakeup(&state);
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
            Ok((StatusCode::CREATED, Json(response)).into_response())
        },
    )
    .await
}

/// `GET /v1/tasks`: bounded, filtered, keyset-paginated Task summaries.
///
/// Owner/Admin see every Task; a Worker credential sees only Tasks in Spaces it may read.
/// Filters and `cursor` combine with `AND`; the page stays newest-first by `(createdAtMs, id)`
/// and `nextCursor` continues strictly after the last returned Task.
pub async fn list_tasks(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let request = query::task_list(query)?;
        let mut page = if caller.is_global() {
            state.store.list_tasks(request).await?
        } else {
            let worker_id = caller.worker_scope()?;
            state
                .store
                .list_tasks_for_worker(worker_id, request)
                .await?
        };
        let freshness = TaskFreshness::capture(&state);
        for task in &mut page.tasks {
            freshness.apply_summary(task);
        }
        Ok(Json(page).into_response())
    })
    .await
}

/// `GET /v1/tasks/{id}`: a global reader gets the full Task; a `worker`-tier credential
/// gets its own claimed Task or a one-hop related summary, never anything else.
pub async fn get_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let task_id = ids::task_id(task_id)?;
        let read = if caller.is_global() {
            Some(TaskReadResponse::Full {
                task: state.store.get_task(task_id).await?,
                related: Vec::new(),
                related_truncated: false,
            })
        } else {
            state
                .store
                .worker_task_read(caller.worker_scope()?, task_id)
                .await?
        };
        // Connectivity and control availability are live freshness observations, so the Hub
        // overlays them *after* the Store read. A superseded or removed connection never
        // shows a stale actionable idle.
        let freshness = TaskFreshness::capture(&state);
        concealed(read.map(|read| freshness.apply_read(read)))
    })
    .await
}

/// `GET /v1/tasks/{id}/activity`: a `seq`-ordered Task Activity page.
/// Owner/Admin for any Task; a Worker only for its own claimed Task.
pub async fn task_activity(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    crate::http::read_page(&state, async {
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
    })
    .await
}

/// `GET /v1/tasks/{id}/rounds`: an ascending, bounded page of Round summaries.
///
/// Full read authorization: Owner/Admin for any Task; a Worker only for its own claimed
/// Task. Rounds are never exposed to a related-only projection.
pub async fn task_rounds(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let (after, limit) = query::round_page(query)?;
        let task_id = ids::task_id(task_id)?;
        if caller.is_global() {
            let page = state.store.task_rounds(task_id, after, limit).await?;
            return Ok(Json(page).into_response());
        }
        let worker_id = caller.worker_scope()?;
        concealed(
            state
                .store
                .worker_task_rounds(worker_id, task_id, after, limit)
                .await?,
        )
    })
    .await
}

/// `GET /v1/tasks/{id}/rounds/{number}`: one Round with its Progress and Result text.
pub async fn task_round(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, number)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let number = query::round_number(&number)?;
        let task_id = ids::task_id(task_id)?;
        if caller.is_global() {
            // A missing Round is a `404`; the Store's `NotFound` already maps through.
            let detail = state.store.task_round(task_id, number).await?;
            return Ok(Json(detail).into_response());
        }
        let worker_id = caller.worker_scope()?;
        concealed(
            state
                .store
                .worker_task_round(worker_id, task_id, number)
                .await?,
        )
    })
    .await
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
    crate::http::read_page(&state, async {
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
    })
    .await
}

pub async fn get_task_tree(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let task_id = ids::task_id(task_id)?;
        if caller.is_global() {
            let query::TreeQuery {
                direction,
                max_depth,
                limit,
            } = query::task_tree(query)?;
            let mut tree = state
                .store
                .get_task_tree(task_id, direction, max_depth, limit)
                .await?;
            let freshness = TaskFreshness::capture(&state);
            for task in &mut tree.tasks {
                freshness.apply_record(task);
            }
            return Ok(Json(tree).into_response());
        }
        // Worker-scoped tree reads are always the anchor Task plus the fixed one-hop related
        // page. Traversal bounds apply only to the global bounded walk, so reject them rather
        // than accept parameters that have no effect.
        query::worker_task_tree(query)?;
        let worker_id = caller.worker_scope()?;
        concealed(
            state
                .store
                .worker_task_tree(worker_id, task_id)
                .await?
                .map(|mut tree| {
                    let freshness = TaskFreshness::capture(&state);
                    for task in &mut tree.tasks {
                        freshness.apply_record(task);
                    }
                    tree
                }),
        )
    })
    .await
}

/// Map an optional Worker-scoped read to JSON, concealing an out-of-scope Task as `404`.
fn concealed<T: Serialize>(value: Option<T>) -> Result<Response, ApiError> {
    value
        .map(|value| Json(value).into_response())
        .ok_or_else(ApiError::not_found)
}

/// `PATCH /v1/tasks/{id}`: edits to an unclaimed Task the caller has authority over.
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
    let (key, caller) = authorize_command(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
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
    task_id: protocol::TaskId,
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
