//! Admin credential management routes (device requests, credentials, Web token rotation).

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{
    AdminCredentialListResponse, AdminDeviceRequestListResponse, RotateWebAdminTokenResponse,
};

use crate::auth::{self, AdminCredential};
use crate::error::ApiError;
use crate::http::run_bounded;
use crate::state::{now_ms, HubState};

/// `GET /v1/admin/device-requests`: pending requests, never device codes.
pub async fn list_device_requests(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    let requests = state.store.list_pending_device_requests(now_ms()).await?;
    Ok(Json(AdminDeviceRequestListResponse { requests }).into_response())
}

/// `POST /v1/admin/device-requests/{requestId}/approve`.
pub async fn approve_device_request(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        state
            .store
            .decide_device_request(request_id, true, now_ms())
            .await?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// `POST /v1/admin/device-requests/{requestId}/deny`.
pub async fn deny_device_request(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(request_id): Path<String>,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        state
            .store
            .decide_device_request(request_id, false, now_ms())
            .await?;
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// `GET /v1/admin/credentials`: issued CLI credentials, never token material.
pub async fn list_credentials(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    let credentials = state.store.list_admin_credentials().await?;
    Ok(Json(AdminCredentialListResponse { credentials }).into_response())
}

/// `DELETE /v1/admin/credentials/{credentialId}`: revoke another CLI credential.
pub async fn revoke_credential(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(credential_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = auth::require_admin(&state, &headers).await?;
    let own = caller
        .admin_credential()
        .and_then(AdminCredential::credential_id)
        .map(str::to_owned);
    run_bounded(state.clone(), async move {
        let event = state
            .store
            .revoke_admin_credential(credential_id, own, now_ms())
            .await?;
        state.publish_event(Some(event));
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}

/// `POST /v1/admin/web-token/rotate`: Admin CLI only; returns the new token once.
pub async fn rotate_web_token(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_admin_cli(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let (token, event) = state.store.rotate_web_admin_token(now_ms()).await?;
        state.publish_event(Some(event));
        Ok(Json(RotateWebAdminTokenResponse {
            web_admin_token: token,
        })
        .into_response())
    })
    .await
}
