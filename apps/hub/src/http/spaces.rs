//! Space catalog routes and per-Space Worker grants (`spaces.md`).
//!
//! Owner/Admin read the whole catalog; a Worker credential discovers only Spaces it may
//! read. Admin manages catalog entries and grants.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{CreateSpaceRequest, PutSpaceGrantRequest, UpdateSpaceRequest};

use crate::auth::{authenticate, require_admin, require_global_reader};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::ids;
use crate::http::{run_bounded, run_command, run_command_response};
use crate::state::{now_ms, HubState};

/// `GET /v1/spaces`: the whole catalog for Owner/Admin, or only readable Spaces for a
/// Worker credential.
pub async fn list_spaces(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    run_command_response(&state, async {
        let list = if caller.is_global() {
            state.store.list_spaces().await?
        } else {
            state
                .store
                .list_spaces_for_worker(caller.worker_scope()?)
                .await?
        };
        Ok(Json(list).into_response())
    })
    .await
}

/// `GET /v1/spaces/{id}`: one catalog entry when readable by the caller.
pub async fn get_space(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let id = ids::space_id(id)?;
    run_command_response(&state, async {
        let space = if caller.is_global() {
            Some(state.store.get_space(id).await?)
        } else {
            state
                .store
                .worker_get_space(caller.worker_scope()?, id)
                .await?
        };
        space
            .map(|space| Json(space).into_response())
            .ok_or_else(ApiError::not_found)
    })
    .await
}

/// `POST /v1/spaces`: create one catalog entry (Admin only).
pub async fn create_space(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: CreateSpaceRequest| async move {
            let (space, event) = state.store.create_space(request, now_ms()).await?;
            state.publish_event(Some(event));
            Ok((StatusCode::CREATED, Json(space)).into_response())
        },
    )
    .await
}

/// `PATCH /v1/spaces/{id}`: update the display name (Admin only).
pub async fn update_space(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    let id = ids::space_id(id)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: UpdateSpaceRequest| async move {
            let (space, event) = state.store.update_space(id, request, now_ms()).await?;
            state.publish_event(Some(event));
            Ok(Json(space).into_response())
        },
    )
    .await
}

/// `DELETE /v1/spaces/{id}`: delete a Space that no Task references (Admin only).
pub async fn remove_space(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let id = ids::space_id(id)?;
        let (response, event) = state.store.remove_space(id, now_ms()).await?;
        state.publish_event(Some(event));
        Ok(Json(response).into_response())
    })
    .await
}

/// `GET /v1/spaces/{id}/grants`: inspect explicit Worker grants (Owner/Admin).
pub async fn list_space_grants(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(space_id): Path<String>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    let space_id = ids::space_id(space_id)?;
    run_command_response(&state, async {
        let grants = state.store.list_space_grants(space_id).await?;
        Ok(Json(grants).into_response())
    })
    .await
}

/// `PUT /v1/spaces/{id}/grants/{workerId}`: create or change one explicit grant (Admin).
pub async fn put_space_grant(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((space_id, worker_id)): Path<(String, String)>,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    let space_id = ids::space_id(space_id)?;
    let worker_id = ids::worker_id(worker_id)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: PutSpaceGrantRequest| async move {
            let (grant, event) = state
                .store
                .put_space_grant(space_id, worker_id, request, now_ms())
                .await?;
            state.publish_event(event);
            Ok(Json(grant).into_response())
        },
    )
    .await
}

/// `DELETE /v1/spaces/{id}/grants/{workerId}`: revoke one explicit grant (Admin).
pub async fn delete_space_grant(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((space_id, worker_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let space_id = ids::space_id(space_id)?;
        let worker_id = ids::worker_id(worker_id)?;
        let (response, event) = state
            .store
            .delete_space_grant(space_id, worker_id, now_ms())
            .await?;
        state.publish_event(Some(event));
        Ok(Json(response).into_response())
    })
    .await
}
