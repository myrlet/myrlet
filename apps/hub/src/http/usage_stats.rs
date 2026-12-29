//! `GET /v1/stats/usage`: read-only usage and latency aggregation for Owner/Admin.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::auth::require_global_reader;
use crate::error::ApiError;
use crate::state::{now_ms, HubState};

/// `GET /v1/stats/usage?spaceId=<id>&since=<duration|rfc3339>`.
///
/// The `since` bound selects Tasks by `createdAtMs`; Rounds, tokens, durations, and the
/// per-Worker breakdown are computed over that same Task cohort. Nothing is cached.
pub async fn usage_stats(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let now = now_ms();
        let request = crate::http::query::usage_stats(query, now)?;
        let response = state
            .store
            .usage_stats_timed(request, now, |wait, hold| {
                tracing::debug!(
                    wait_ms = wait.as_secs_f64() * 1000.0,
                    hold_ms = hold.as_secs_f64() * 1000.0,
                    "usage stats SQLite permit"
                );
            })
            .await?;
        Ok(Json(response).into_response())
    })
    .await
}
