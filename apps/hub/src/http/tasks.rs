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
        for task in &mut page.tasks {
            decorate_summary(&state, task);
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
        concealed(read.map(|read| decorate_read(&state, read)))
    })
    .await
}

/// Decorate one authorized Task read with live connectivity and control availability.
fn decorate_read(state: &HubState, read: TaskReadResponse) -> TaskReadResponse {
    match read {
        TaskReadResponse::Full {
            mut task,
            related,
            related_truncated,
        } => {
            decorate_record(state, &mut task);
            TaskReadResponse::Full {
                task,
                related,
                related_truncated,
            }
        }
        related => related,
    }
}

/// Project `workerOnline` and `controlAvailable` onto a full Task record.
///
/// `controlAvailable` is true only when the Task's own claiming Worker's *current* connection
/// proves a live interactive execution for exactly this Task, the claim is not released, and
/// the Task is not terminal. A live ID reported only for another Worker never enables it.
fn decorate_record(state: &HubState, task: &mut protocol::TaskRecord) {
    let (worker_online, control_available) = presence(
        state,
        task.claimed_worker_id.as_ref(),
        &task.id,
        task.claim_released_at_ms,
        Some(task.state),
    );
    task.worker_online = worker_online;
    task.control_available = control_available;
}

pub(crate) fn decorate_summary(state: &HubState, summary: &mut protocol::SnapshotTaskSummary) {
    let (worker_online, control_available) = presence(
        state,
        summary.claimed_worker_id.as_ref(),
        &summary.id,
        summary.claim_released_at_ms,
        Some(summary.state),
    );
    summary.worker_online = worker_online;
    summary.control_available = control_available;
}

/// The live connectivity and control facts of one claimed Task.
fn presence(
    state: &HubState,
    claimed_worker: Option<&WorkerId>,
    task_id: &TaskId,
    claim_released_at_ms: Option<i64>,
    state_kind: Option<protocol::TaskState>,
) -> (bool, bool) {
    let Some(worker) = claimed_worker else {
        return (false, false);
    };
    let online = state.is_online(worker);
    // A released claim, or a terminal Task, can never expose a live control channel.
    let actionable =
        claim_released_at_ms.is_none() && state_kind.is_some_and(|kind| !kind.is_terminal());
    let control = actionable && state.proves_live_control(worker, task_id);
    (online, control)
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
            for task in &mut tree.tasks {
                decorate_record(&state, task);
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
                    for task in &mut tree.tasks {
                        decorate_record(&state, task);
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
            let reason = request.reason.clone();
            let (record, claimed_worker, event, replay) = state
                .store
                .cancel_task(key, task_id, request, caller, now_ms())
                .await?;
            state.publish_event(event);
            if let (Some(worker_id), false) = (claimed_worker, replay) {
                send_cancel(&state, &record.id, &worker_id, reason);
            }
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
