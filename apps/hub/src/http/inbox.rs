//! Shared operator Inbox routes (`hub-api.md#operator-inbox`,
//! `authorization.md#inbox-authority`).
//!
//! The credential authenticates before any body is read. Admin and Owner-tier Workers read
//! the shared Inbox; only Admin manages the shared read marker; an authenticated sending
//! Worker may withdraw its own unanswered decision request; and an Authorized Admin/Owner
//! may submit one answer that is forwarded through the existing Task Append control path.

use std::time::Duration;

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
use crate::config::{MAX_BODY_BYTES, REQUEST_TIMEOUT_MS};
use crate::error::ApiError;
use crate::http::query;
use crate::http::{idempotency_key, ids, read_bounded_json, run_command};
use crate::state::{now_ms, HubState};
use crate::webhooks::WebhookEvent;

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
            // Only a fresh commit notifies: an idempotent replay returns no event.
            if event.is_some() {
                notify_inbox_created(
                    &state,
                    &message,
                    &message.task_id,
                    &message.sender_worker_id,
                );
            }
            state.publish_event(event);
            Ok((StatusCode::CREATED, Json(message)).into_response())
        },
    )
    .await
}

/// Notify the high-signal Inbox webhooks for one freshly committed Inbox-visible message.
pub(crate) fn notify_inbox_created(
    state: &HubState,
    message: &InboxMessage,
    task_id: &protocol::TaskId,
    sender_worker_id: &protocol::WorkerId,
) {
    let data = serde_json::json!({
        "messageId": message.id,
        "taskId": task_id,
        "senderWorkerId": sender_worker_id,
        "intent": if message.decision.is_some() { "decision" } else { "notice" },
    });
    state.notify_webhook(WebhookEvent::InboxMessageCreated, data.clone());
    if message.decision.is_some() {
        state.notify_webhook(WebhookEvent::InboxDecisionCreated, data);
    }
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
    let id = ids::message_id(id)?;

    // Keep command concurrency bounded while giving body reading and the post-body answer
    // phase separate request-timeout budgets. A slow body can no longer consume the budget
    // needed to relay the Append and persist its accepted/rejected/uncertain outcome.
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    let permit = state
        .command_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::service_unavailable())?;
    let timeout = Duration::from_millis(REQUEST_TIMEOUT_MS);
    let request: AnswerMessageRequest =
        tokio::time::timeout(timeout, read_bounded_json(body, MAX_BODY_BYTES))
            .await
            .map_err(|_| ApiError::request_timeout())??;
    let message = answer_message_in_process(&state, caller, key, id, request, Some(permit)).await?;
    Ok(Json(message).into_response())
}

/// Record one Inbox answer and forward it to the originating Task with an already-authorized
/// coordinator.
pub(crate) async fn answer_message_in_process(
    state: &HubState,
    caller: Coordinator,
    key: String,
    id: String,
    request: AnswerMessageRequest,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
) -> Result<InboxMessage, ApiError> {
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    let permit = match permit {
        Some(permit) => permit,
        None => state
            .command_permits
            .clone()
            .try_acquire_owned()
            .map_err(|_| ApiError::service_unavailable())?,
    };
    let timeout = Duration::from_millis(REQUEST_TIMEOUT_MS);
    // Gates and preflight happen before any Append; a timeout here can safely cancel with
    // no side effect. Acquisition order is fixed (idempotency gate before message gate).
    let (key_gate, gate, preflight) = tokio::time::timeout(timeout, async {
        let key_gate = state
            .inbox_idempotency_gate(caller.idempotency_caller(), &key)
            .await;
        let gate = state.inbox_gate(&id).await;
        let preflight = state
            .store
            .inbox_answer_preflight(key.clone(), caller.clone(), id.clone(), request.clone())
            .await?;
        Ok::<_, ApiError>((key_gate, gate, preflight))
    })
    .await
    .map_err(|_| ApiError::request_timeout())??;
    let ready = match preflight {
        AnswerPreparation::Replay(message) => return Ok(message),
        AnswerPreparation::Ready(ready) => ready,
    };

    // From here on the Append frame may be written. Run relay + durable record in a
    // detached task owning the gates and command permit: dropping this HTTP future on
    // timeout or client disconnect cannot discard the relay's outcome, and the gates are
    // not released until the answer and idempotency row are committed. The outer timeout
    // still bounds the HTTP response; a retry with the same key waits on the held gate and
    // then replays the committed response.
    let task_state = state.clone();
    let task_key = key;
    let task_caller = caller;
    let task_id = id;
    let task_request = request;
    let task = tokio::spawn(async move {
        let _permit = permit;
        let _key_gate = key_gate;
        let _gate = gate;
        let append_text = answer_append_text(&ready.message, &task_request, &ready.responder);
        let originating_task = ready.message.task_id.clone();
        let request_id = protocol::inbox_answer_request_id(&task_id);
        let append_result = crate::http::control::append_for_inbox(
            &task_state,
            originating_task,
            task_caller,
            request_id,
            append_text,
        )
        .await?;
        let (message, event, _) = task_state
            .store
            .inbox_answer_record(
                task_key,
                ready.responder,
                task_id,
                task_request,
                append_result,
                now_ms(),
            )
            .await?;
        task_state.publish_event(event);
        Ok::<InboxMessage, ApiError>(message)
    });
    match tokio::time::timeout(timeout, task).await {
        Ok(Ok(Ok(message))) => Ok(message),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::internal()),
        Err(_) => Err(ApiError::request_timeout()),
    }
}
