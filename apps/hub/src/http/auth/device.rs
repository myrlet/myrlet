//! Device Authorization routes: creation and one-time redemption.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::DeviceTokenResponse;

use crate::auth;
use crate::error::ApiError;
use crate::http::run_bounded;
use crate::state::{now_ms, HubState};

use super::origin::request_origin;

/// `POST /v1/auth/device-requests`: start one pending Device Authorization request.
pub async fn create_device_request(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let verification_url = format!("{}/", request_origin(&state, &headers));
    run_bounded(state.clone(), async move {
        let response = state
            .store
            .create_device_request(verification_url, now_ms())
            .await?;
        Ok((StatusCode::CREATED, Json(response)).into_response())
    })
    .await
}

/// `POST /v1/auth/device-token`: poll for approval and redeem exactly once.
pub async fn device_token(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let device_code = auth::extract_device(&headers)?.to_owned();
    run_bounded(state.clone(), async move {
        match state
            .store
            .redeem_device_code(state.hub_id.clone(), device_code, now_ms())
            .await?
        {
            DeviceTokenResponse::Pending {
                poll_interval_seconds,
            } => Ok((
                StatusCode::ACCEPTED,
                Json(DeviceTokenResponse::Pending {
                    poll_interval_seconds,
                }),
            )
                .into_response()),
            approved => Ok(Json(approved).into_response()),
        }
    })
    .await
}
