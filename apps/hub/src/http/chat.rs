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

fn provenance_header(sender: &SpaceMessageSender) -> Result<String, ApiError> {
    match sender.kind {
        MessageSenderKind::Task => {
            let id = sender.task_id.as_ref().ok_or_else(ApiError::internal)?;
            Ok(match &sender.handle {
                Some(handle) => format!("[from task:{id} (@{handle})]"),
                None => format!("[from task:{id}]"),
            })
        }
        MessageSenderKind::Owner => {
            let id = sender.worker_id.as_ref().ok_or_else(ApiError::internal)?;
            Ok(format!("[from owner worker:{id}]"))
        }
        MessageSenderKind::Admin => Ok("[from admin]".to_owned()),
    }
}

fn mention_request_id(message_id: &str, target_task_id: &protocol::TaskId) -> String {
    format!("chat_{message_id}_{target_task_id}")
}

async fn deliver_mention(
    state: &HubState,
    caller: &Coordinator,
    plan: &SpaceMessagePreflight,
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
            let request_id = mention_request_id(&plan.message_id, task_id);
            let append_text = format!("{provenance}\n\n{}", plan.markdown);
            if append_text.len() > MAX_CONTROL_MESSAGE_BYTES {
                return MessageDelivery {
                    target: target.clone(),
                    outcome: MessageDeliveryOutcome::Rejected,
                    request_id: None,
                };
            }
            if let (MessageSenderKind::Task, Some(sender_task)) =
                (&plan.sender.kind, &plan.sender.task_id)
            {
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

/// `POST /v1/spaces/{spaceId}/messages`: persist one message and route its mentions.
pub async fn create_message(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(space_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let caller = super::control_credential(&state, &headers).await?;
    let key = idempotency_key(&headers)?;
    let space_id = ids::space_id(space_id)?;
    let permit = super::acquire_ingress_permit(&state, &state.command_permits)?;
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
    let permit = match permit {
        Some(_) if state.is_shutting_down() => return Err(ApiError::service_unavailable()),
        Some(permit) => permit,
        None => super::acquire_ingress_permit(state, &state.command_permits)?,
    };
    let timeout = Duration::from_millis(REQUEST_TIMEOUT_MS);
    let (key_gate, preflight) = tokio::time::timeout(timeout, async {
        let key_gate = state
            .space_message_idempotency_gate(caller.idempotency_caller(), &key)
            .await;
        let preflight = state
            .store
            .space_message_preflight(key.clone(), caller.clone(), space_id, request)
            .await?;
        Ok::<_, ApiError>((key_gate, preflight))
    })
    .await
    .map_err(|_| ApiError::request_timeout())??;
    let plan = match preflight {
        store::chat::SpaceMessagePreparation::Replay(message) => return Ok(message),
        store::chat::SpaceMessagePreparation::Ready(plan) => plan,
    };
    let task_state = state.clone();
    let task = tokio::spawn(async move {
        let _permit = permit;
        let _key_gate = key_gate;
        let provenance = provenance_header(&plan.sender)?;
        let mut deliveries = Vec::with_capacity(plan.resolutions.len());
        for resolution in &plan.resolutions {
            deliveries
                .push(deliver_mention(&task_state, &caller, &plan, resolution, &provenance).await);
        }
        let now_ms = now_ms();
        let (message, event, replay) = task_state
            .store
            .space_message_record(key, caller, plan, deliveries, now_ms)
            .await?;
        let mut notifications = Vec::new();
        if !replay {
            if protocol::mentions_owner_or_admin(&message) {
                notifications.push(protocol::EventOccurrence::chat_owner_mentioned(
                    &message,
                    message.created_at_ms,
                ));
            }
            if message.in_inbox
                && protocol::is_inbox_attention_state(None, message.decision.as_ref(), false, None)
            {
                if let Some(occurrence) =
                    protocol::EventOccurrence::inbox_attention_from_space_message(
                        &message,
                        message.created_at_ms,
                    )
                {
                    notifications.push(occurrence);
                }
            }
        }
        task_state.publish_event(event);
        for occurrence in notifications {
            task_state.notify(occurrence);
        }
        Ok::<SpaceMessage, ApiError>(message)
    });
    tokio::time::timeout(timeout, task)
        .await
        .map_err(|_| ApiError::request_timeout())?
        .map_err(|_| ApiError::internal())?
}
