//! Public health/pairing routes, Worker claims, and the Admin fleet routes.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    ClaimTaskRequest, CreateEnrollmentCodeRequest, HealthResponse, PairWorkerRequest,
    WorkerDetailView, WorkerListResponse, WorkerMetricsReportRequest, WorkerUpdateRequest,
};

use crate::auth::{self, require_global_reader};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::ids;
use crate::http::query;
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
        let workers = state.store.list_workers(state.online_map()).await?;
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

/// `POST /v1/worker/metrics`: append a bounded batch of resource samples.
///
/// The Worker credential and `Myrlet-Connection-Id` fence a superseded process; the Hub
/// deduplicates identical retries and rejects a reused sequence with different content.
pub async fn report_metrics(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request: WorkerMetricsReportRequest, now_ms| async move {
            Ok(store
                .record_metric_samples(worker_id, request, now_ms)
                .await
                .map(|(receipt, event)| (receipt, event.into_iter().collect()))?)
        },
    )
    .await
}

/// `GET /v1/workers/{id}/metrics/history`: a bounded, sequence-ordered raw history page.
///
/// Owner/Admin only; the Hub answers entirely from stored rows and never contacts the Worker.
pub async fn worker_metrics_history(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(worker_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let worker_id = ids::worker_id(worker_id)?;
        let query = query::metric_history(query, now_ms())?;
        let history = state
            .store
            .worker_metric_history(
                worker_id,
                query.from_ms,
                query.to_ms,
                query.after_seq,
                query.limit,
            )
            .await?;
        Ok(Json(history).into_response())
    })
    .await
}

/// `PATCH /v1/workers/{id}`: update the present `permissionTier`, `name`, or `roles`.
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
        state.publish_event(event);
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
    let wakeup = state.clone();
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request: ClaimTaskRequest, now_ms| async move {
            let task_id = request.task_id.clone();
            match store.claim_task(worker_id.clone(), request, now_ms).await {
                Ok((response, event)) => Ok((response, event.into_iter().collect())),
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
