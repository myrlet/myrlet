//! Admin-managed capability list routes.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::CreateCapabilityRequest;

use crate::auth::{authenticate, require_admin};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{run_bounded, run_command, run_command_response};
use crate::state::{now_ms, HubState};

/// `GET /v1/capabilities`: the whole list, readable by any authenticated tier.
pub async fn list_capabilities(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    authenticate(&state, &headers).await?;
    run_command_response(&state, async {
        let list = state.store.list_capabilities().await?;
        Ok(Json(list).into_response())
    })
    .await
}

/// `POST /v1/capabilities`: add one capability; a duplicate name is a conflict.
pub async fn add_capability(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: CreateCapabilityRequest| async move {
            let (created, event) = state.store.add_capability(request, now_ms()).await?;
            state.publish_event(Some(event));
            Ok((StatusCode::CREATED, Json(created)).into_response())
        },
    )
    .await
}

/// `DELETE /v1/capabilities/{name}`: remove one capability.
pub async fn remove_capability(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let (removed, event) = state.store.remove_capability(name, now_ms()).await?;
        state.publish_event(Some(event));
        Ok(Json(removed).into_response())
    })
    .await
}
