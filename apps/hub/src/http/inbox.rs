//! Shared operator Inbox routes (`hub-api.md#operator-inbox`,
//! `authorization.md#inbox-authority`).
//!
//! The credential authenticates before any body is read. A Worker caller's identity always
//! comes from its authenticated credential; only Admin may manage the one shared read
//! marker, and only a Worker sender may write content.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{CreateMessageRequest, UpdateMessageRequest};
use store::inbox::InboxCaller;

use crate::auth;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::query;
use crate::http::{idempotency_key, ids, run_command};
use crate::state::{now_ms, HubState};

/// The Inbox principal of one request: the Admin principal, or a Worker bound to its bearer.
fn inbox_caller(caller: &auth::Caller, headers: &HeaderMap) -> Result<InboxCaller, ApiError> {
    match caller {
        auth::Caller::Admin(_) => Ok(InboxCaller::Admin),
        auth::Caller::Worker { worker_id, .. } => {
            let bearer = auth::extract_bearer(headers).ok_or_else(ApiError::unauthorized)?;
            Ok(InboxCaller::worker(worker_id.clone(), bearer))
        }
    }
}

/// Authenticate one Inbox caller before its body is read.
async fn authorize(state: &HubState, headers: &HeaderMap) -> Result<InboxCaller, ApiError> {
    let caller = auth::authenticate(state, headers).await?;
    inbox_caller(&caller, headers)
}

/// `GET /v1/inbox`: messages visible to the caller, newest first.
pub async fn list_messages(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authorize(&state, &headers).await?;
    let (limit, cursor) = query::inbox_list(query)?;
    crate::http::read_page(&state, async {
        let page = state.store.inbox_list(caller, limit, cursor).await?;
        Ok(Json(page).into_response())
    })
    .await
}

/// `GET /v1/inbox/{id}`: one message visible to the caller. Reads never mark it.
pub async fn get_message(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authorize(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let id = ids::message_id(id)?;
        let message = state.store.inbox_get(caller, id).await?;
        Ok(Json(message).into_response())
    })
    .await
}

/// `POST /v1/inbox`: create one message as the authenticated Worker sender.
pub async fn create_message(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let caller = authorize(&state, &headers).await?;
    let key = idempotency_key(&headers)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: CreateMessageRequest| async move {
            let (message, event, _) = state
                .store
                .inbox_create(key, caller, request, now_ms())
                .await?;
            state.publish_event(event);
            Ok((StatusCode::CREATED, Json(message)).into_response())
        },
    )
    .await
}

/// `PATCH /v1/inbox/{id}`: replace, append, or manage the Admin-only read marker.
pub async fn update_message(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let caller = authorize(&state, &headers).await?;
    let key = idempotency_key(&headers)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: UpdateMessageRequest| async move {
            let id = ids::message_id(id)?;
            let (message, event, _) = state
                .store
                .inbox_update(key, caller, id, request, now_ms())
                .await?;
            state.publish_event(event);
            Ok(Json(message).into_response())
        },
    )
    .await
}
