//! Public health/pairing routes, Worker claims, and the Admin fleet routes.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{
    ClaimTaskRequest, CreateEnrollmentCodeRequest, HealthResponse, PairWorkerRequest,
    WorkerDetailView, WorkerId, WorkerListResponse, WorkerUpdateRequest,
};

use crate::auth::{self, Caller};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{
    connection_id, fenced_write, read_bounded_json, require_global_reader, run_bounded,
};
use crate::state::{now_ms, HubState};
use crate::wakeup::spawn_wakeup;

/// Claimable Tasks considered per Worker detail read.
const CLAIMABLE_LIMIT: usize = 50;

/// `GET /health`, `GET /v1/health`: unauthenticated liveness probe.
pub async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

/// `POST /v1/pair`: redeem a one-time pairing code (unauthenticated but bounded).
pub async fn pair_worker(State(state): State<HubState>, body: Body) -> Result<Response, ApiError> {
    run_bounded(state.clone(), async move {
        let request: PairWorkerRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (paired, event) = state
            .store
            .redeem_pairing_code(state.hub_id.clone(), request, now_ms())
            .await?;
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
    let workers = state.store.list_workers(state.online_map()).await?;
    Ok(Json(WorkerListResponse { workers }).into_response())
}

/// `GET /v1/workers/{id}`: one Worker's detail. Admin sees administration-only fields;
/// an Owner sees the operational view with those fields absent.
pub async fn get_worker(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(worker_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = require_global_reader(&state, &headers).await?;
    let admin = matches!(caller, Caller::Admin);
    let detail: WorkerDetailView = state
        .store
        .worker_detail(
            WorkerId::new(worker_id),
            state.online_map(),
            admin,
            CLAIMABLE_LIMIT,
        )
        .await?;
    Ok(Json(detail).into_response())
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
        let request: WorkerUpdateRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (response, event) = state
            .store
            .update_worker_attributes(WorkerId::new(worker_id), request, now_ms())
            .await?;
        state.publish_event(event);
        Ok(Json(response).into_response())
    })
    .await
}

/// `POST /v1/workers/claim`: explicitly claim one queued Task for one local Slot.
///
/// The Worker credential identifies the claimant and the current-connection token fences a
/// superseded process; the Hub rechecks eligibility and claim uniqueness atomically. The
/// body is read before the fence, and the token re-check plus the claim commit share the
/// per-Worker connection fence with connection replacement, so a request that passed the
/// early check but was superseded before its mutation cannot commit.
pub async fn claim_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let worker = auth::require_worker(&state, &headers).await?;
    let presented = connection_id(&headers)?;
    if !state.is_current_connection(&worker.worker_id, &presented) {
        return Err(myrlet_store::StoreError::StaleWrite.into());
    }
    run_bounded(state.clone(), async move {
        let request: ClaimTaskRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let worker_id = worker.worker_id.clone();
        let (response, event) = fenced_write(&state, &worker_id, &presented, || {
            let state = state.clone();
            let worker_id = worker_id.clone();
            async move {
                state
                    .store
                    .claim_task(worker_id, request, now_ms())
                    .await
                    .map_err(ApiError::from)
            }
        })
        .await?;
        state.publish_event(event);
        Ok(Json(response).into_response())
    })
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
        let worker_id = WorkerId::new(worker_id);
        // The credential commit and the disconnect share the per-Worker fence with
        // `register_connection`, so a hello already in flight cannot install a session the
        // rotation has just invalidated.
        let fence = state.fence(&worker_id).await;
        let (rotated, event) = state
            .store
            .rotate_worker_credential(state.hub_id.clone(), worker_id.clone(), now_ms())
            .await?;
        state.publish_event(Some(event));
        state.disconnect_worker(&worker_id);
        drop(fence);
        spawn_wakeup(&state);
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
        let worker_id = WorkerId::new(worker_id);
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
        spawn_wakeup(&state);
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
        let event = state
            .store
            .approve_worker(WorkerId::new(worker_id), now_ms())
            .await?;
        state.publish_event(Some(event));
        // Clearing the approval gate makes queued Tasks wakeable again.
        spawn_wakeup(&state);
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}
