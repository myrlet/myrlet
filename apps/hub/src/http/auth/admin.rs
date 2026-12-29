//! Admin credential management routes (credentials, Web token rotation).

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    AdminCredentialListResponse, IssueAdminCredentialRequest, IssueAdminCredentialResponse,
    RotateWebAdminTokenResponse,
};

use crate::auth::{self, AdminCredential};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{read_optional_bounded_json, run_bounded, run_command_response};
use crate::state::{now_ms, HubState};

/// `POST /v1/admin/credentials`: issue one new per-device Admin CLI credential.
///
/// The secret is generated once, returned once, and stored only as its verifier.
pub async fn issue_credential(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: IssueAdminCredentialRequest =
            read_optional_bounded_json(body, MAX_BODY_BYTES).await?;
        let (tier, label) = request.into_parts().map_err(|message| {
            ApiError::invalid_field(
                "label",
                message,
                "shorten the label to at most 64 UTF-8 bytes",
            )
        })?;
        let (issued, event) = state
            .store
            .issue_admin_credential_with(tier, label, now_ms())
            .await?;
        state.publish_event(Some(event));
        Ok((
            StatusCode::CREATED,
            Json::<IssueAdminCredentialResponse>(issued),
        )
            .into_response())
    })
    .await
}

/// `GET /v1/admin/credentials`: issued CLI credentials, never token material.
pub async fn list_credentials(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let caller = auth::require_admin(&state, &headers).await?;
    let current_credential_id = caller
        .admin_credential()
        .and_then(AdminCredential::credential_id)
        .map(str::to_owned);
    run_command_response(&state, async {
        let credentials = state.store.list_admin_credentials().await?;
        Ok(Json(AdminCredentialListResponse {
            credentials,
            current_credential_id,
        })
        .into_response())
    })
    .await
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
