//! Workspace catalog routes: Owner/Admin reads and Admin management
//! (`workspaces.md`).

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{CreateWorkspaceRequest, UpdateWorkspaceRequest, WorkspaceId};

use crate::auth::{require_admin, require_global_reader};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};

/// `GET /v1/workspaces`: the whole catalog, readable by any global reader.
pub async fn list_workspaces(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    let list = state.store.list_workspaces().await?;
    Ok(Json(list).into_response())
}

/// `GET /v1/workspaces/{id}`: one catalog entry, readable by any global reader.
pub async fn get_workspace(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    let workspace = state.store.get_workspace(WorkspaceId::new(id)).await?;
    Ok(Json(workspace).into_response())
}

/// `POST /v1/workspaces`: create one catalog entry (Admin only).
pub async fn create_workspace(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: CreateWorkspaceRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (workspace, event) = state.store.create_workspace(request, now_ms()).await?;
        state.publish_event(Some(event));
        Ok((StatusCode::CREATED, Json(workspace)).into_response())
    })
    .await
}

/// `PATCH /v1/workspaces/{id}`: update the display name and/or prompt (Admin only).
pub async fn update_workspace(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: UpdateWorkspaceRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (workspace, event) = state
            .store
            .update_workspace(WorkspaceId::new(id), request, now_ms())
            .await?;
        state.publish_event(Some(event));
        Ok(Json(workspace).into_response())
    })
    .await
}

/// `DELETE /v1/workspaces/{id}`: delete a Workspace that no Task references (Admin only).
pub async fn remove_workspace(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let (response, event) = state
            .store
            .remove_workspace(WorkspaceId::new(id), now_ms())
            .await?;
        state.publish_event(Some(event));
        Ok(Json(response).into_response())
    })
    .await
}
