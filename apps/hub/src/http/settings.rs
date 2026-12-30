//! Hub-wide Security & Trust policy and runtime settings reads and Admin writes.

use axum::body::Body;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    RuntimeSettings, SecurityTrustSettings, UpdateRuntimeSettingsRequest,
    UpdateSecurityTrustRequest,
};

use crate::auth;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{run_command, run_command_response};
use crate::state::{now_ms, HubState};

/// `GET /v1/settings/security-trust`: the stored Worker-approval policy. Admin only.
pub async fn read_settings(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_command_response(&state, async {
        let settings: SecurityTrustSettings = state.store.load_settings().await?;
        Ok(Json(settings).into_response())
    })
    .await
}

/// `PATCH /v1/settings/security-trust`: update the Worker-approval policy.
pub async fn update_settings(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: UpdateSecurityTrustRequest| async move {
            let (settings, event) = state.store.update_settings(request, now_ms()).await?;
            state.publish_event(Some(event));
            Ok(Json(settings).into_response())
        },
    )
    .await
}

/// `GET /v1/settings/runtime`: current effective runtime settings with source and default.
/// Admin only.
pub async fn read_runtime_settings(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_command_response(&state, async {
        let settings: RuntimeSettings = state
            .store
            .load_runtime_settings(state.runtime_defaults())
            .await?;
        Ok(Json(settings).into_response())
    })
    .await
}

/// `PATCH /v1/settings/runtime`: update one or more runtime overrides or reset a field to
/// its `hub.yaml` startup default with `null`. Emits a settings invalidation so live
/// SSE/MCP streams revalidate authority immediately.
pub async fn update_runtime_settings(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: UpdateRuntimeSettingsRequest| async move {
            let (settings, event) = state
                .store
                .update_runtime_settings(request, state.runtime_defaults(), now_ms())
                .await?;
            state.publish_event(Some(event));
            Ok(Json(settings).into_response())
        },
    )
    .await
}
