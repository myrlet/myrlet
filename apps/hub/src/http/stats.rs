//! `GET /v1/stats`: a read-only Hub operations overview for Owner/Admin.

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::auth::require_global_reader;
use crate::error::ApiError;
use crate::state::{now_ms, HubState};

/// `GET /v1/stats`: Worker/task/queue counts computed from current store state.
///
/// Nothing is cached or counter-maintained, so the overview always reflects the
/// authoritative rows and the live-connection map. It is an observation, not a scheduler.
pub async fn stats(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let overview = state.store.stats(state.online_map(), now_ms()).await?;
        Ok(Json(overview).into_response())
    })
    .await
}
