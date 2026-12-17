//! Shared operator Inbox routes (`hub-api.md#operator-inbox`,
//! `authorization.md#inbox-authority`).
//!
//! The credential authenticates before any body is read. Admin and Owner-tier Workers read
//! the shared Inbox; only Admin manages the shared read marker; an authenticated sending
//! Worker may withdraw its own unanswered decision request; and an Authorized Admin/Owner
//! may submit one answer that is forwarded through the existing Task Append control path.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    AnswerMessageRequest, CreateMessageRequest, InboxMessage, InboxResponder, UpdateMessageRequest,
};
use store::access::Coordinator;
use store::inbox::AnswerPreparation;

use crate::auth;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::query;
use crate::http::{idempotency_key, ids, run_command};
use crate::state::{now_ms, HubState};

async fn authorize(state: &HubState, headers: &HeaderMap) -> Result<Coordinator, ApiError> {
    super::caller_proof(auth::authenticate(state, headers).await?, headers)
}

/// Require Admin or Owner-tier Worker for shared Inbox access.
async fn authorize_shared(state: &HubState, headers: &HeaderMap) -> Result<Coordinator, ApiError> {
    let caller = auth::require_global_reader(state, headers).await?;
    super::caller_proof(caller, headers)
}

/// `GET /v1/inbox`: messages visible to the caller, newest first.
pub async fn list_messages(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authorize_shared(&state, &headers).await?;
    let (limit, cursor) = query::inbox_list(query)?;
    crate::http::read_page(&state, async {
        let page = state.store.inbox_list(caller, limit, cursor).await?;
        Ok(Json(page).into_response())
    })
    .await
}

/// `GET /v1/inbox/summary`: bounded per-Task pending-decision and unread-notice counts.
pub async fn summary(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authorize_shared(&state, &headers).await?;
    let (limit, cursor) = query::inbox_summary(query)?;
    crate::http::read_page(&state, async {
        let page = state.store.inbox_summary(caller, limit, cursor).await?;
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
    let caller = authorize_shared(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let id = ids::message_id(id)?;
        let message = state.store.inbox_get(caller, id).await?;
        Ok(Json(message).into_response())
    })
    .await
}

/// `POST /v1/inbox`: create one notice or decision request as the authenticated Worker.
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

/// `PATCH /v1/inbox/{id}`: Admin-only shared read marker or originating-sender withdrawal.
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
            let withdraw = matches!(&request, UpdateMessageRequest::Withdraw(_));
            let _gate = if withdraw {
                Some(state.inbox_gate(&id).await)
            } else {
                None
            };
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

/// The plain-text Append message for one validated Inbox answer.
fn answer_append_text(
    message: &InboxMessage,
    request: &AnswerMessageRequest,
    responder: &InboxResponder,
) -> String {
    let responder = match responder {
        InboxResponder::Admin => "Admin".to_owned(),
        InboxResponder::Worker { worker_id } => format!("Worker {worker_id}"),
    };
    let prefix = format!("Inbox response to {} from {responder}: ", message.id);
    match (&request.choice_id, &request.text) {
        (Some(choice_id), None) => {
            let label = message
                .decision
                .as_ref()
                .and_then(|decision| {
                    decision
                        .choices
                        .iter()
                        .find(|choice| &choice.id == choice_id)
                })
                .map(|choice| choice.label.as_str())
                .unwrap_or_default();
            format!("{prefix}choice {choice_id} ({label})")
        }
        (None, Some(text)) => format!("{prefix}{text}"),
        _ => unreachable!("answer shape is validated before forwarding"),
    }
}

/// `POST /v1/inbox/{id}/answer`: record one answer and forward it once to the originating
/// Task through the existing live Task Append control operation.
pub async fn answer_message(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let caller = authorize_shared(&state, &headers).await?;
    let key = idempotency_key(&headers)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: AnswerMessageRequest| async move {
            let id = ids::message_id(id)?;
            let _key_gate = state
                .inbox_idempotency_gate(caller.idempotency_caller(), &key)
                .await;
            let _gate = state.inbox_gate(&id).await;
            let ready = match state
                .store
                .inbox_answer_preflight(key.clone(), caller.clone(), id.clone(), request.clone())
                .await?
            {
                AnswerPreparation::Replay(message) => {
                    return Ok(Json(message).into_response());
                }
                AnswerPreparation::Ready(ready) => ready,
            };
            let append_text = answer_append_text(&ready.message, &request, &ready.responder);
            let task_id = ready.message.task_id.clone();
            let request_id = protocol::inbox_answer_request_id(&id);
            let append_result = crate::http::control::append_for_inbox(
                &state,
                task_id,
                caller.clone(),
                request_id,
                append_text,
            )
            .await?;
            let (message, event, _) = state
                .store
                .inbox_answer_record(key, ready.responder, id, request, append_result, now_ms())
                .await?;
            state.publish_event(event);
            Ok(Json(message).into_response())
        },
    )
    .await
}
