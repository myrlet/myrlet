//! Public health/pairing routes, Worker claims, and the Admin fleet routes.

use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    ClaimNextRequest, ClaimRequest, ClaimTaskRequest, ClaimTaskResponse,
    CreateEnrollmentCodeRequest, HealthResponse, PairWorkerRequest, WorkerDetailView,
    WorkerListResponse, WorkerUpdateRequest,
};

use crate::auth::{self, require_global_reader};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::ids;
use crate::http::{reports::worker_write, run_bounded, run_command};
use crate::state::{now_ms, HubState};
use crate::wakeup::request_wakeup;
use store::StoreError;

/// Claimable Tasks considered per Worker detail read.
const CLAIMABLE_LIMIT: usize = 50;

/// `GET /v1/health`: unauthenticated liveness plus the Hub build identity.
pub async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        version: Some(env!("CARGO_PKG_VERSION").to_string()),
        revision: option_env!("MYRLET_GIT_REVISION").map(str::to_owned),
    })
}

/// `POST /v1/worker/pair`: redeem a one-time pairing code (unauthenticated but bounded).
///
/// The body is read and validated outside the global command pool. A slow or invalid
/// unauthenticated body must not occupy a `command_permits` slot; only the redemption
/// write enters [`run_bounded`].
pub async fn pair_worker(State(state): State<HubState>, body: Body) -> Result<Response, ApiError> {
    let timeout = Duration::from_millis(crate::config::REQUEST_TIMEOUT_MS);
    let bytes = tokio::time::timeout(timeout, super::read_bounded(body, MAX_BODY_BYTES))
        .await
        .map_err(|_| ApiError::request_timeout())??;
    let request: PairWorkerRequest = super::decode_json(&bytes)?;
    run_bounded(state.clone(), async move {
        let (paired, event, notification) = state
            .store
            .redeem_pairing_code_notified(request, now_ms())
            .await?;
        state.publish_event(Some(event));
        if let Some(occurrence) = notification {
            state.notify(occurrence);
        }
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
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: CreateEnrollmentCodeRequest| async move {
            let issued = state
                .store
                .create_enrollment_code(
                    request.ttl_seconds,
                    request.suggested_worker_id,
                    request.auto_approve,
                    now_ms(),
                )
                .await?;
            Ok(Json(issued).into_response())
        },
    )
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
                if caller.is_admin() {
                    store::access::WorkerView::Admin
                } else {
                    store::access::WorkerView::Owner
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
    let worker_id = ids::worker_id(worker_id)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: WorkerUpdateRequest| async move {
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
        },
    )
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

/// Shared explicit-Task claim used by HTTP and Remote MCP.
pub(crate) async fn claim_explicit(
    state: &HubState,
    worker_id: protocol::WorkerId,
    request: ClaimTaskRequest,
    now_ms: i64,
) -> Result<(ClaimTaskResponse, Option<protocol::HubEventEnvelope>), StoreError> {
    let task_id = request.task_id.clone();
    let generation = crate::wakeup::context_generation(state);
    state
        .store
        .claim_task_with_capabilities(worker_id.clone(), request, now_ms)
        .await
        .inspect_err(|error| {
            if let StoreError::ContextSnapshotTooLarge { size, limit } = error {
                crate::wakeup::context_refused(state, &task_id, &worker_id, generation);
                tracing::warn!(
                    task = %task_id,
                    worker = %worker_id,
                    size,
                    limit,
                    "claim refused: the complete Context exceeds the budget; shorten \
                     a scoped Prompt or edit the Task"
                );
            }
        })
}

/// Shared claim-next used by HTTP and Remote MCP.
pub(crate) async fn claim_next(
    state: &HubState,
    worker_id: protocol::WorkerId,
    request: ClaimNextRequest,
    now_ms: i64,
) -> Result<Option<(ClaimTaskResponse, Option<protocol::HubEventEnvelope>)>, ApiError> {
    let refusal = match state
        .store
        .claim_next(worker_id.clone(), request.clone(), now_ms)
        .await
    {
        Err(error @ StoreError::ContextSnapshotTooLarge { .. }) => error,
        result => return Ok(result?),
    };
    let mut after = None;
    loop {
        let page = state.store.list_queued_tasks(after, 100).await?;
        for (task_id, _) in page.tasks {
            let candidate = ClaimTaskRequest {
                task_id,
                slot_id: request.slot_id.clone().unwrap_or_else(|| "slot-1".into()),
                executor_kind: request.executor_kind,
                capabilities: request.capabilities.clone(),
            };
            match claim_explicit(state, worker_id.clone(), candidate, now_ms).await {
                Ok(claim) => return Ok(Some(claim)),
                Err(
                    StoreError::ContextSnapshotTooLarge { .. }
                    | StoreError::InvalidTransition
                    | StoreError::AlreadyClaimed
                    | StoreError::NotFound
                    | StoreError::SpaceAccessDenied,
                ) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        let Some(next) = page.next else {
            return Err(refusal.into());
        };
        after = Some(next);
    }
}

async fn claim_handler(
    state: HubState,
    headers: HeaderMap,
    body: Body,
    next_only: bool,
) -> Result<Response, ApiError> {
    let claim_state = state.clone();
    worker_write(
        state,
        headers,
        body,
        move |_store, worker_id, request: ClaimRequest, now_ms| {
            let claim_state = claim_state.clone();
            async move {
                if next_only && request.task_id.is_some() {
                    return Err(ApiError::invalid_field(
                        "taskId",
                        "claim-next does not accept taskId",
                        "omit taskId or POST /v1/worker/claim for an explicit Task",
                    ));
                }
                let Some(claim) = request.explicit() else {
                    return match claim_next(&claim_state, worker_id, request.next(), now_ms).await {
                        Ok(Some((response, event))) => {
                            request_wakeup(&claim_state);
                            Ok((
                                serde_json::to_value(response).map_err(|_| ApiError::internal())?,
                                event.into_iter().collect(),
                                Vec::new(),
                            ))
                        }
                        Ok(None) => Ok((
                            serde_json::json!({ "claimed": null }),
                            Vec::new(),
                            Vec::new(),
                        )),
                        Err(error) => Err(error),
                    };
                };
                let (response, event) =
                    claim_explicit(&claim_state, worker_id, claim, now_ms).await?;
                request_wakeup(&claim_state);
                Ok((
                    serde_json::to_value(response).map_err(|_| ApiError::internal())?,
                    event.into_iter().collect(),
                    Vec::new(),
                ))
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::Body;
    use axum::extract::State;
    use axum::http::StatusCode;
    use axum::Json;
    use protocol::MyrletHome;

    use super::{health, pair_worker};
    use crate::config::HubConfig;
    use crate::state::HubState;

    fn state() -> (HubState, tempfile::TempDir) {
        let home = tempfile::tempdir().unwrap();
        let config = HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
            archive_retention_days: None,
            webhooks: Vec::new(),
            mcp: Default::default(),
        };
        let state = HubState::new(config, Arc::new(store::HubStore::open_in_memory().unwrap()));
        (state, home)
    }

    #[tokio::test]
    async fn health_reports_the_package_version_and_optional_revision() {
        let Json(body) = health().await;
        assert_eq!(body.status, "ok");
        assert_eq!(body.version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(body.revision.as_deref(), option_env!("MYRLET_GIT_REVISION"));
    }

    #[tokio::test]
    async fn an_invalid_pair_body_does_not_take_a_command_permit() {
        let (state, _home) = state();
        let capacity = state.command_permits.available_permits();
        let _held = state
            .command_permits
            .try_acquire_many(capacity as u32)
            .unwrap();
        let error = pair_worker(State(state.clone()), Body::from("not-json"))
            .await
            .expect_err("invalid JSON is rejected before redemption");
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        drop(_held);
        assert_eq!(state.command_permits.available_permits(), capacity);
    }

    #[tokio::test]
    async fn a_slow_pair_body_does_not_take_a_command_permit() {
        let (state, _home) = state();
        let capacity = state.command_permits.available_permits();
        let _held = state
            .command_permits
            .try_acquire_many(capacity as u32)
            .unwrap();
        let body = Body::from_stream(futures::stream::pending::<Result<String, std::io::Error>>());
        let mut request = Box::pin(pair_worker(State(state.clone()), body));
        assert!(
            futures::poll!(&mut request).is_pending(),
            "a slow body must wait instead of failing the saturated command pool"
        );
        assert_eq!(state.command_permits.available_permits(), 0);
        drop(request);
        drop(_held);
        assert_eq!(state.command_permits.available_permits(), capacity);
    }

    #[tokio::test]
    async fn a_validated_pair_body_reaches_redemption_only_inside_the_command_pool() {
        let (state, _home) = state();
        let capacity = state.command_permits.available_permits();
        let _held = state
            .command_permits
            .try_acquire_many(capacity as u32)
            .unwrap();
        let error = pair_worker(
            State(state.clone()),
            Body::from(r#"{"enrollmentCode":"not-a-real-code"}"#),
        )
        .await
        .expect_err("redemption needs a free command permit");
        assert_eq!(error.status(), StatusCode::SERVICE_UNAVAILABLE);
        drop(_held);
        assert_eq!(state.command_permits.available_permits(), capacity);
    }
}
