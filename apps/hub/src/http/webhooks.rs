//! Admin outbound webhook operations: explicit connectivity test and bounded recent
//! delivery receipts (`webhooks.md`).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::auth::require_admin;
use crate::error::ApiError;
use crate::http::ids;
use crate::http::run_bounded;
use crate::state::HubState;

/// `GET /v1/webhook-deliveries`: recent completed delivery receipts, newest first.
pub async fn list_deliveries(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    Ok(Json(state.webhooks.recent_deliveries()).into_response())
}

/// `POST /v1/webhooks/{id}/test`: send one `webhook.test` event to a configured webhook.
pub async fn test_webhook(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let id = ids::webhook_id(id)?;
        let response = state
            .webhooks
            .test(&id)
            .await
            .ok_or_else(ApiError::not_found)?;
        Ok(Json(response).into_response())
    })
    .await
}
