//! Space catalog routes: Owner/Admin reads and Admin management
//! (`spaces.md`).

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{CreateSpaceRequest, UpdateSpaceRequest};

use crate::auth::{require_admin, require_global_reader};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::ids;
use crate::http::{read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};

/// `GET /v1/spaces`: the whole catalog, readable by any global reader.
pub async fn list_spaces(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    let list = state.store.list_spaces().await?;
    Ok(Json(list).into_response())
}

/// `GET /v1/spaces/{id}`: one catalog entry, readable by any global reader.
pub async fn get_space(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    let id = ids::space_id(id)?;
    let space = state.store.get_space(id).await?;
    Ok(Json(space).into_response())
}

/// `POST /v1/spaces`: create one catalog entry (Admin only).
pub async fn create_space(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: CreateSpaceRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (space, event) = state.store.create_space(request, now_ms()).await?;
        state.publish_event(Some(event));
        Ok((StatusCode::CREATED, Json(space)).into_response())
    })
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
    run_bounded(state.clone(), async move {
        let id = ids::space_id(id)?;
        let request: UpdateSpaceRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (space, event) = state.store.update_space(id, request, now_ms()).await?;
        state.publish_event(Some(event));
        Ok(Json(space).into_response())
    })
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
