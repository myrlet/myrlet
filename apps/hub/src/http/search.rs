//! Read-only full-text search over Tasks, Space Chat messages, and Coordinator Documents.

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::SearchKind;
use store::search::SearchRequest;

use crate::auth::authenticate;
use crate::error::ApiError;
use crate::http::query;
use crate::state::HubState;

/// `GET /v1/search`: FTS5 results filtered by the caller's existing read visibility.
pub async fn search(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let request = query::search(query)?;
    if request.kind == Some(SearchKind::Doc) && !caller.is_global() {
        return Err(ApiError::forbidden(
            "the owner or admin tier is required for Document search",
            caller.tier_label(),
            "owner",
        ));
    }
    let proof = super::caller_proof(caller, &headers)?;
    let response = state
        .store
        .search(
            proof,
            SearchRequest {
                query: request.query,
                space_id: request.space_id,
                kind: request.kind,
                limit: request.limit,
            },
        )
        .await?;
    Ok(Json(response).into_response())
}
