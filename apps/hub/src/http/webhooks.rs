//! Admin outbound webhook operations: merged static/dynamic CRUD, explicit connectivity
//! test, and bounded recent delivery receipts (`webhooks.md`).

use std::collections::HashSet;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    CreateWebhookRequest, DeleteWebhookResponse, UpdateWebhookRequest, WebhookListResponse,
};
use store::{HeadersUpdate, NewWebhook, SecretUpdate, WebhookFilterUpdate, WebhookUpdate};

use crate::auth::require_admin;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{ids, run_bounded, run_command, run_command_response};
use crate::state::{now_ms, HubState};
use crate::webhooks::config::{
    parse_bearer_value, parse_events_for_webhook, parse_filter_parts, parse_secret_value,
    validate_dynamic_url,
};
use crate::webhooks::stored_webhook_record;

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "InvalidInput", message)
}

fn static_conflict(id: &str) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "WebhookStaticConflict",
        format!("webhook {id:?} is read-only from hub.yaml"),
    )
}

/// `GET /v1/webhooks`: merged static and dynamic entries, id-ordered.
pub async fn list_webhooks(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_command_response(&state, async {
        let mut records = state.webhooks.static_webhook_records();
        let static_ids: HashSet<String> = records.iter().map(|record| record.id.clone()).collect();
        let dynamic = state.store.list_webhooks().await?;
        records.extend(
            dynamic
                .iter()
                .filter(|webhook| !static_ids.contains(&webhook.id))
                .map(stored_webhook_record),
        );
        records.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(Json(WebhookListResponse { webhooks: records }).into_response())
    })
    .await
}

/// `GET /v1/webhooks/{id}`: one static or dynamic entry.
pub async fn get_webhook(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_command_response(&state, async {
        let id = ids::webhook_id(id)?;
        if let Some(record) = state
            .webhooks
            .static_webhook_records()
            .into_iter()
            .find(|record| record.id == id)
        {
            return Ok(Json(record).into_response());
        }
        let stored = state
            .store
            .get_webhook(id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        Ok(Json(stored_webhook_record(&stored)).into_response())
    })
    .await
}

/// `POST /v1/webhooks`: create one dynamic SQLite webhook.
pub async fn create_webhook(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: CreateWebhookRequest| async move {
            if !protocol::is_webhook_id(&request.id) {
                return Err(ApiError::invalid_field(
                    "id",
                    "id is not a valid webhook identifier",
                    "webhook ids match [a-z0-9][a-z0-9._-]* and are at most 64 characters",
                ));
            }
            if state.webhooks.has_static_webhook(&request.id) {
                return Err(static_conflict(&request.id));
            }
            validate_dynamic_url(&request.url).map_err(invalid)?;
            let events = parse_events_for_webhook(&request.events).map_err(invalid)?;
            let filter = parse_filter_parts(
                request.space_id.as_deref(),
                request.task_id.as_deref(),
                request.worker_id.as_deref(),
            )
            .map_err(invalid)?;
            let secret = parse_secret_value(request.secret.as_deref())
                .map_err(invalid)?
                .map(|secret| secret.bytes().to_vec());
            let bearer_token = parse_bearer_value(request.bearer_token.as_deref())
                .map_err(invalid)?
                .map(|token| token.bytes().to_vec());
            let headers = request.headers.unwrap_or_default();
            protocol::validate_webhook_headers(&headers).map_err(invalid)?;
            let stored = state
                .store
                .create_webhook(
                    NewWebhook {
                        id: request.id,
                        url: request.url,
                        events,
                        filter,
                        enabled: request.enabled,
                        secret,
                        bearer_token,
                        headers,
                    },
                    now_ms(),
                )
                .await?;
            Ok((StatusCode::CREATED, Json(stored_webhook_record(&stored))).into_response())
        },
    )
    .await
}

/// `PATCH /v1/webhooks/{id}`: update one dynamic SQLite webhook.
pub async fn update_webhook(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    let id = ids::webhook_id(id)?;
    if state.webhooks.has_static_webhook(&id) {
        return Err(static_conflict(&id));
    }
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: UpdateWebhookRequest| async move {
            if request.is_empty() {
                return Err(invalid("webhook update must change at least one field"));
            }
            let url = match request.url {
                Some(url) => {
                    validate_dynamic_url(&url).map_err(invalid)?;
                    Some(url)
                }
                None => None,
            };
            let events = match request.events {
                Some(events) => Some(parse_events_for_webhook(&events).map_err(invalid)?),
                None => None,
            };
            // The Store reads the current filter and validates/applies this patch inside the
            // same transaction, so concurrent partial PATCHes cannot overwrite each other.
            let filter = WebhookFilterUpdate {
                space_id: request.space_id,
                task_id: request.task_id,
                worker_id: request.worker_id,
            };
            let secret = secret_update(request.secret, false)?;
            let bearer_token = secret_update(request.bearer_token, true)?;
            let headers = headers_update(request.headers_patch, request.headers)?;
            let stored = state
                .store
                .update_webhook(
                    id,
                    WebhookUpdate {
                        url,
                        events,
                        filter,
                        enabled: request.enabled,
                        secret,
                        bearer_token,
                        headers,
                    },
                    now_ms(),
                )
                .await?;
            Ok(Json(stored_webhook_record(&stored)).into_response())
        },
    )
    .await
}

fn headers_update(
    patch: Option<protocol::WebhookHeadersPatch>,
    replace: Option<Option<std::collections::BTreeMap<String, String>>>,
) -> Result<HeadersUpdate, ApiError> {
    if let Some(patch) = patch {
        if patch.is_empty() {
            return Err(invalid(
                "webhook headers patch must set or clear at least one header",
            ));
        }
        if !patch.set.is_empty() {
            protocol::validate_webhook_headers(&patch.set).map_err(invalid)?;
        }
        for name in &patch.clear {
            if !protocol::is_webhook_header_name(name)
                || protocol::is_reserved_webhook_header_name(name)
            {
                return Err(invalid("headers contains an invalid header name"));
            }
        }
        return Ok(HeadersUpdate::Patch {
            set: patch.set,
            clear: patch.clear,
        });
    }
    match replace {
        None => Ok(HeadersUpdate::Keep),
        Some(None) => Ok(HeadersUpdate::Clear),
        Some(Some(headers)) => {
            protocol::validate_webhook_headers(&headers).map_err(invalid)?;
            Ok(HeadersUpdate::Replace(headers))
        }
    }
}

fn secret_update(value: Option<Option<String>>, bearer: bool) -> Result<SecretUpdate, ApiError> {
    match value {
        None => Ok(SecretUpdate::Keep),
        Some(None) => Ok(SecretUpdate::Clear),
        Some(Some(value)) => {
            let parsed = if bearer {
                parse_bearer_value(Some(&value))
            } else {
                parse_secret_value(Some(&value))
            };
            let secret = parsed.map_err(invalid)?.ok_or_else(ApiError::internal)?;
            Ok(SecretUpdate::Set(secret.bytes().to_vec()))
        }
    }
}

/// `DELETE /v1/webhooks/{id}`: delete one dynamic SQLite webhook.
pub async fn delete_webhook(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let id = ids::webhook_id(id)?;
        if state.webhooks.has_static_webhook(&id) {
            return Err(static_conflict(&id));
        }
        state.store.delete_webhook(id.clone()).await?;
        Ok(Json(DeleteWebhookResponse { id, removed: true }).into_response())
    })
    .await
}

/// `GET /v1/webhook-deliveries`: recent completed delivery receipts, newest first.
pub async fn list_deliveries(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_command_response(&state, async {
        Ok(Json(state.webhooks.recent_deliveries()).into_response())
    })
    .await
}

/// `POST /v1/webhooks/{id}/test`: send one `webhook.test` event to a static or dynamic entry.
pub async fn test_webhook(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    // Command admission covers only validation and the Store/static lookup. The outbound
    // attempt uses its own small pool so slow receivers cannot retain shared ingress slots.
    let lookup_state = state.clone();
    let webhook = run_bounded(state.clone(), async move {
        let id = ids::webhook_id(id)?;
        lookup_state
            .webhooks
            .test_target(&id)
            .await?
            .ok_or_else(ApiError::not_found)
    })
    .await?;
    let _test_permit = super::acquire_ingress_permit(&state, &state.webhook_test_permits)?;
    let response = state.webhooks.send_test(webhook).await?;
    Ok(Json(response).into_response())
}
