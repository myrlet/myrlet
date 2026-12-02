//! Hub-wide Security & Trust policy reads and Admin writes.

use axum::body::Body;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{SecurityTrustSettings, UpdateSecurityTrustRequest};

use crate::auth;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};

/// `GET /v1/settings/security-trust`: the stored Worker-approval policy. Admin only.
pub async fn read_settings(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    let settings: SecurityTrustSettings = state.store.load_settings().await?;
    Ok(Json(settings).into_response())
}

/// `PATCH /v1/settings/security-trust`: update the Worker-approval policy.
pub async fn update_settings(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    auth::require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: UpdateSecurityTrustRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (settings, event) = state.store.update_settings(request, now_ms()).await?;
        state.publish_event(Some(event));
        Ok(Json(settings).into_response())
    })
    .await
}
