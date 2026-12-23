//! Space Chat routes over the unified `messages` table
//! (`collaboration.md#space-chat-and-unified-messages`).

use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    ControlOutcome, CreateSpaceMessageRequest, MessageDelivery, MessageDeliveryOutcome,
    MessageSenderKind, SpaceId, SpaceMessage, MAX_CONTROL_MESSAGE_BYTES,
};
use store::access::Coordinator;
use store::chat::{MentionResolution, SpaceMessagePreflight, SpaceMessageSender};

use crate::auth;
use crate::config::{MAX_BODY_BYTES, REQUEST_TIMEOUT_MS};
use crate::error::ApiError;
use crate::http::query;
use crate::http::{idempotency_key, ids, read_bounded_json};
use crate::state::{now_ms, HubState};
use crate::webhooks::WebhookEvent;

async fn authorize(state: &HubState, headers: &HeaderMap) -> Result<Coordinator, ApiError> {
    super::caller_proof(auth::authenticate(state, headers).await?, headers)
}

/// `GET /v1/spaces/{spaceId}/messages`: bounded newest-first Space timeline.
pub async fn list_messages(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(space_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = authorize(&state, &headers).await?;
    let space_id = ids::space_id(space_id)?;
    let (limit, before) = query::space_messages(query)?;
    crate::http::read_page(&state, async {
        let page = state
            .store
            .space_message_list(caller, space_id, limit, before)
            .await?;
        Ok(Json(page).into_response())
    })
    .await
}

fn provenance_header(sender: &SpaceMessageSender) -> String {
    match sender.kind {
        MessageSenderKind::Task => match &sender.handle {
            Some(handle) => format!(
                "[from task:{} (@{})]",
                sender.task_id.as_ref().expect("task sender has a task id"),
                handle
            ),
            None => format!(
                "[from task:{}]",
                sender.task_id.as_ref().expect("task sender has a task id")
            ),
        },
        MessageSenderKind::Owner => format!(
            "[from owner worker:{}]",
            sender
                .worker_id
                .as_ref()
                .expect("owner sender has a worker id")
        ),
        MessageSenderKind::Admin => "[from admin]".to_owned(),
    }
}

fn mention_request_id(message_id: &str, target_task_id: &protocol::TaskId) -> String {
    format!("chat_{message_id}_{target_task_id}")
}

/// Stable opaque message ID for one Space Chat create operation.
///
/// Deriving it from the caller-scoped idempotency scope keeps the message ID and every
/// mention's deterministic `chat_<message_id>_<target_id>` request ID stable across a timeout
/// retry, even after a Hub restart or a detached task that never committed its idempotency
/// row. The caller-scoped idempotency record still owns the committed response replay.
fn deterministic_message_id(caller: &str, key: &str) -> String {
    let seed = format!("space_message.create:{}:{caller}:{key}", caller.len());
    let digest = protocol::sha256_hex(seed.as_bytes());
    format!("msg_{}", &digest[..32])
}

async fn deliver_mention(
    state: &HubState,
    caller: &Coordinator,
    plan: &SpaceMessagePreflight,
    message_id: &str,
    resolution: &MentionResolution,
    provenance: &str,
) -> MessageDelivery {
    match resolution {
        MentionResolution::Immediate { target, outcome } => MessageDelivery {
            target: target.clone(),
            outcome: *outcome,
            request_id: None,
        },
        MentionResolution::LiveTask { target, task_id } => {
            let request_id = mention_request_id(message_id, task_id);
            let append_text = format!("{provenance}\n\n{}", plan.markdown);
            if append_text.len() > MAX_CONTROL_MESSAGE_BYTES {
                return MessageDelivery {
                    target: target.clone(),
                    outcome: MessageDeliveryOutcome::Rejected,
                    request_id: None,
                };
            }
            if plan.sender.kind == MessageSenderKind::Task {
                let sender_task = plan
                    .sender
                    .task_id
                    .as_ref()
                    .expect("task sender has a task id");
                if !state
                    .chat_rate
                    .allow_task_mention(sender_task, task_id, now_ms())
                {
                    return MessageDelivery {
                        target: target.clone(),
                        outcome: MessageDeliveryOutcome::RateLimited,
                        request_id: None,
                    };
                }
            }
            let outcome = match crate::http::control::append_for_chat(
                state,
                task_id.clone(),
                caller.clone(),
                request_id.clone(),
                append_text,
            )
            .await
            {
                Ok(reply) if reply.outcome == ControlOutcome::Accepted => {
                    MessageDeliveryOutcome::Appended
                }
                Ok(_) | Err(_) => MessageDeliveryOutcome::Rejected,
            };
            MessageDelivery {
                target: target.clone(),
                outcome,
                request_id: Some(request_id),
            }
        }
    }
}

/// Notify high-signal webhooks for one freshly committed Space Chat message whose
/// `@owner`/`@admin` mention also raises `chat.owner_mentioned`.
fn notify_space_message_created(state: &HubState, message: &SpaceMessage) {
    let data = serde_json::json!({
        "messageId": message.id,
        "spaceId": message.space_id,
        "senderKind": message.sender_kind,
        "senderWorkerId": message.sender_worker_id,
        "taskId": message.task_id,
        "intent": if message.decision.is_some() { "decision" } else { "notice" },
    });
    if message.in_inbox {
        state.notify_webhook(WebhookEvent::InboxMessageCreated, data.clone());
        if message.decision.is_some() {
            state.notify_webhook(WebhookEvent::InboxDecisionCreated, data.clone());
        }
    }
    if message
        .mentions
        .iter()
        .any(|mention| mention == "owner" || mention == "admin")
    {
        state.notify_webhook(WebhookEvent::ChatOwnerMentioned, data);
    }
}

/// `POST /v1/spaces/{spaceId}/messages`: persist one message and route its mentions.
pub async fn create_message(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(space_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let caller = authorize(&state, &headers).await?;
    let key = idempotency_key(&headers)?;
    let space_id = ids::space_id(space_id)?;
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    let permit = state
        .command_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::service_unavailable())?;
    let timeout = Duration::from_millis(REQUEST_TIMEOUT_MS);
    let request: CreateSpaceMessageRequest =
        tokio::time::timeout(timeout, read_bounded_json(body, MAX_BODY_BYTES))
            .await
            .map_err(|_| ApiError::request_timeout())??;
    let message =
        create_space_message(&state, caller, key, space_id, request, Some(permit)).await?;
    Ok((StatusCode::CREATED, Json(message)).into_response())
}

/// Persist one Space Chat message with an already-authorized coordinator.
pub(crate) async fn create_space_message(
    state: &HubState,
    caller: Coordinator,
    key: String,
    space_id: SpaceId,
    request: CreateSpaceMessageRequest,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
) -> Result<SpaceMessage, ApiError> {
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
    let (key_gate, preflight) = tokio::time::timeout(timeout, async {
        let key_gate = state
            .space_message_idempotency_gate(caller.idempotency_caller(), &key)
            .await;
        let preflight = state
            .store
            .space_message_preflight(key.clone(), caller.clone(), space_id, request.clone())
            .await?;
        Ok::<_, ApiError>((key_gate, preflight))
    })
    .await
    .map_err(|_| ApiError::request_timeout())??;
    let plan = match preflight {
        store::chat::SpaceMessagePreparation::Replay(message) => return Ok(message),
        store::chat::SpaceMessagePreparation::Ready(plan) => plan,
    };
    let message_id = deterministic_message_id(caller.idempotency_caller(), &key);
    let task_state = state.clone();
    let task_key = key;
    let task_caller = caller;
    let task = tokio::spawn(async move {
        let _permit = permit;
        let _key_gate = key_gate;
        let provenance = provenance_header(&plan.sender);
        let mut deliveries = Vec::with_capacity(plan.resolutions.len());
        for resolution in &plan.resolutions {
            deliveries.push(
                deliver_mention(
                    &task_state,
                    &task_caller,
                    &plan,
                    &message_id,
                    resolution,
                    &provenance,
                )
                .await,
            );
        }
        let (message, event, _) = task_state
            .store
            .space_message_record(
                task_key,
                task_caller,
                message_id,
                plan,
                deliveries,
                now_ms(),
            )
            .await?;
        if event.is_some() {
            notify_space_message_created(&task_state, &message);
        }
        task_state.publish_event(event);
        Ok::<SpaceMessage, ApiError>(message)
    });
    match tokio::time::timeout(timeout, task).await {
        Ok(Ok(Ok(message))) => Ok(message),
        Ok(Ok(Err(error))) => Err(error),
        Ok(Err(_)) => Err(ApiError::internal()),
        Err(_) => Err(ApiError::request_timeout()),
    }
}

#[cfg(test)]
mod tests {
    use super::deterministic_message_id;

    #[test]
    fn chat_message_id_is_scoped_to_caller_and_idempotency_key() {
        let id = deterministic_message_id("admin", "retry-key");
        assert!(protocol::is_message_id(&id), "{id}");
        assert_eq!(id, deterministic_message_id("admin", "retry-key"));
        assert_ne!(id, deterministic_message_id("admin", "other-key"));
        assert_ne!(
            id,
            deterministic_message_id("0000000000000000", "retry-key")
        );
    }
}
