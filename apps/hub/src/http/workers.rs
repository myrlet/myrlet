//! Public health/pairing routes, Worker claims, and the Admin fleet routes.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    ClaimNextRequest, ClaimTaskRequest, CreateEnrollmentCodeRequest, ExecutorKind, HealthResponse,
    PairWorkerRequest, SlotId, WorkerDetailView, WorkerListResponse, WorkerUpdateRequest,
};
use serde::Deserialize;

use crate::auth::{self, require_global_reader};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::ids;
use crate::http::{read_bounded_json, reports::worker_write, run_bounded};
use crate::state::{now_ms, HubState};
use crate::wakeup::request_wakeup;
use store::StoreError;

/// Claimable Tasks considered per Worker detail read.
const CLAIMABLE_LIMIT: usize = 50;

/// `GET /v1/health`: unauthenticated liveness.
pub async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
    })
}

/// `POST /v1/worker/pair`: redeem a one-time pairing code (unauthenticated but bounded).
pub async fn pair_worker(State(state): State<HubState>, body: Body) -> Result<Response, ApiError> {
    run_bounded(state.clone(), async move {
        let request: PairWorkerRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (paired, event) = state.store.redeem_pairing_code(request, now_ms()).await?;
        state.publish_event(Some(event));
        Ok(Json(paired).into_response())
    })
    .await
}

/// `POST /v1/enrollment-codes`: issue a short-lived one-time pairing code.
pub async fn create_enrollment_code(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: CreateEnrollmentCodeRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let issued = state
            .store
            .create_enrollment_code(request.ttl_seconds, request.suggested_worker_id, now_ms())
            .await?;
        Ok(Json(issued).into_response())
    })
    .await
}

/// `GET /v1/workers`: enrolled Workers with connectivity and reported inventory.
pub async fn list_workers(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let workers = state
            .store
            .list_workers(state.online_map(), state.metrics.all())
            .await?;
        Ok(Json(WorkerListResponse { workers }).into_response())
    })
    .await
}

/// `GET /v1/workers/{id}`: one Worker's detail.
///
/// Admin additionally receives `createdAtMs` (always) and `rotatedAtMs` (omitted until a
/// rotation exists) plus a bounded `claimableTaskIds` list; an Owner receives
/// `claimableTaskIds` as an empty list and neither timestamp.
pub async fn get_worker(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(worker_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = require_global_reader(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let worker_id = ids::worker_id(worker_id)?;
        let detail: WorkerDetailView = state
            .store
            .worker_detail(
                worker_id,
                state.online_map(),
                state.metrics.all(),
                match caller {
                    auth::Caller::Admin(_) => store::access::WorkerView::Admin,
                    auth::Caller::Worker { .. } => store::access::WorkerView::Owner,
                },
                CLAIMABLE_LIMIT,
            )
            .await?;
        Ok(Json(detail).into_response())
    })
    .await
}

/// `PATCH /v1/workers/{id}`: update the present `permissionTier`, `name`, or `draining`.
pub async fn update_worker(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(worker_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let worker_id = ids::worker_id(worker_id)?;
        let request: WorkerUpdateRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (response, event) = state
            .store
            .update_worker_attributes(worker_id, request, now_ms())
            .await?;
        let draining_changed = event.as_ref().is_some_and(|event| {
            event.payload["changedFields"]
                .as_array()
                .is_some_and(|fields| {
                    fields
                        .iter()
                        .any(|field| field.as_str() == Some("draining"))
                })
        });
        state.publish_event(event);
        if draining_changed {
            // Clearing draining makes queued Tasks wakeable for this Worker again at once.
            request_wakeup(&state);
        }
        Ok(Json(response).into_response())
    })
    .await
}

/// `POST /v1/worker/claim`: explicitly claim one queued Task for one local Slot.
///
/// The Worker credential identifies the claimant and the current-connection token fences a
/// superseded process; the Hub rechecks eligibility and claim uniqueness atomically. The
/// body is read before the fence, and the token re-check plus the claim commit share the
/// per-Worker connection fence with connection replacement, so a request that passed the
/// early check but was superseded before its mutation cannot commit.
///
/// A refusal because the complete Context exceeds the budget tells the wakeup loop to stop
/// hinting the `(task, worker)` pair until a Context change (see [`crate::wakeup`]), so the
/// refusal and its diagnostic recur at most once per change. The Worker receives the size
/// and limit in the error.
pub async fn claim_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    claim_handler(state, headers, body, false).await
}

/// `POST /v1/worker/claim-next`: claim the highest-priority eligible queued Task.
pub async fn claim_next_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    claim_handler(state, headers, body, true).await
}

/// The claim body accepts the legacy explicit `taskId` request and the optional-taskId
/// claim-next form with optional claim-time pull-Worker capabilities.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClaimBody {
    #[serde(default)]
    task_id: Option<protocol::TaskId>,
    #[serde(default)]
    slot_id: Option<SlotId>,
    #[serde(default)]
    executor_kind: Option<ExecutorKind>,
    #[serde(default)]
    capabilities: Vec<String>,
}

async fn claim_handler(
    state: HubState,
    headers: HeaderMap,
    body: Body,
    next_only: bool,
) -> Result<Response, ApiError> {
    let wakeup = state.clone();
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request: ClaimBody, now_ms| async move {
            if next_only && request.task_id.is_some() {
                return Err(ApiError::invalid_field(
                    "taskId",
                    "claim-next does not accept taskId",
                    "omit taskId or POST /v1/worker/claim for an explicit Task",
                ));
            }
            let Some(task_id) = request.task_id else {
                let next = ClaimNextRequest {
                    slot_id: request.slot_id,
                    executor_kind: request.executor_kind,
                    capabilities: request.capabilities,
                };
                return match store.claim_next(worker_id.clone(), next, now_ms).await {
                    Ok(Some((response, event))) => {
                        request_wakeup(&wakeup);
                        Ok((
                            serde_json::to_value(response).map_err(|_| ApiError::internal())?,
                            event.into_iter().collect(),
                        ))
                    }
                    Ok(None) => Ok((serde_json::json!({ "claimed": null }), Vec::new())),
                    Err(error) => Err(error.into()),
                };
            };
            let slot_id = request.slot_id.unwrap_or_else(|| SlotId::new("slot-1"));
            let claim = ClaimTaskRequest {
                task_id: task_id.clone(),
                slot_id,
                executor_kind: request.executor_kind,
            };
            match store
                .claim_task_with_capabilities(
                    worker_id.clone(),
                    claim,
                    request.capabilities,
                    now_ms,
                )
                .await
            {
                Ok((response, event)) => {
                    // The claimed Task left the queue: offer the Worker its next head so
                    // remaining free Slots fill without waiting for the periodic pass.
                    request_wakeup(&wakeup);
                    Ok((
                        serde_json::to_value(response).map_err(|_| ApiError::internal())?,
                        event.into_iter().collect(),
                    ))
                }
                Err(error @ StoreError::ContextSnapshotTooLarge { size, limit }) => {
                    crate::wakeup::context_refused(&wakeup, &task_id, &worker_id);
                    tracing::warn!(
                        task = %task_id,
                        worker = %worker_id,
                        size,
                        limit,
                        "claim refused: the complete Context exceeds the budget; shorten \
                         a scoped Prompt or edit the Task"
                    );
                    Err(error.into())
                }
                Err(error) => Err(error.into()),
            }
        },
    )
    .await
}

/// `POST /v1/workers/{id}/rotate`: rotate the credential and fence the live session.
pub async fn rotate_worker(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(worker_id): Path<String>,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let worker_id = ids::worker_id(worker_id)?;
        // The credential commit and the disconnect share the per-Worker fence with
        // `register_connection`, so a hello already in flight cannot install a session the
        // rotation has just invalidated.
        let fence = state.fence(&worker_id).await;
        let (rotated, event) = state
            .store
            .rotate_worker_credential(worker_id.clone(), now_ms())
            .await?;
        state.publish_event(Some(event));
        state.disconnect_worker(&worker_id);
        drop(fence);
        request_wakeup(&state);
        Ok(Json(rotated).into_response())
    })
    .await
}

/// `POST /v1/workers/{id}/revoke`: revoke the credential and disconnect the Worker.
pub async fn revoke_worker(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(worker_id): Path<String>,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let worker_id = ids::worker_id(worker_id)?;
        // Revocation commits and drops the current session inside one fence, so no hello
        // can install itself after the trust decision without observing it.
        let fence = state.fence(&worker_id).await;
        let event = state
            .store
            .revoke_worker(worker_id.clone(), now_ms())
            .await?;
        state.publish_event(Some(event));
        state.disconnect_worker(&worker_id);
        drop(fence);
        request_wakeup(&state);
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// `POST /v1/workers/{id}/approve`: admit a pending Worker to scheduling.
pub async fn approve_worker(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(worker_id): Path<String>,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let worker_id = ids::worker_id(worker_id)?;
        let event = state.store.approve_worker(worker_id, now_ms()).await?;
        state.publish_event(Some(event));
        // Clearing the approval gate makes queued Tasks wakeable again.
        request_wakeup(&state);
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}
