//! Role (Task Blueprint) management routes (`collaboration.md#roles-and-readable-handles`).
//!
//! Admin manages writes; Admin and Owner-tier Workers read. Authentication and tier checks
//! run before path validation or store lookup so existence is never probed unauthorized.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;

use protocol::PutRoleRequest;

use crate::auth::{require_admin, require_global_reader};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::ids;
use crate::http::{run_bounded, run_command, run_command_response};
use crate::state::{now_ms, HubState};

pub async fn list_roles(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    run_command_response(&state, async {
        Ok(Json(state.store.list_roles().await?).into_response())
    })
    .await
}

pub async fn get_role(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    let name = ids::role_name(name)?;
    run_command_response(&state, async {
        Ok(Json(state.store.get_role(name).await?).into_response())
    })
    .await
}

pub async fn put_role(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    let name = ids::role_name(name)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: PutRoleRequest| async move {
            let role = state.store.put_role(name, request, now_ms()).await?;
            Ok(Json(role).into_response())
        },
    )
    .await
}

pub async fn delete_role(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let name = ids::role_name(name)?;
        let response = state.store.delete_role(name).await?;
        Ok(Json(response).into_response())
    })
    .await
}
