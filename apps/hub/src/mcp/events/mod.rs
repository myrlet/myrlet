//! Remote MCP Events methods and callback verification (`mcp-events.md`).
//!
//! The Store owns durable subscription rows and their sealed signing keys. Delivery uses the
//! Hub's one shared in-memory Standard Webhooks dispatcher in `crate::webhooks`.

pub(crate) mod callback;
#[cfg(test)]
mod tests;
mod verification;

use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use protocol::{
    clamp_event_subscription_ttl_ms, error_response, error_response_with_data, format_rfc3339_utc,
    subscription_id, success_response, EventDefinition, EventFilter, EventListResponse, EventName,
    EventPrincipalKind, EventSubscribeParams, EventSubscribeResponse, EventSubscriptionDelivery,
    EventUnsubscribeParams, McpMode, WebhookSigningKey, DEFAULT_EVENT_SUBSCRIPTION_TTL_MS,
    EVENT_ERROR_CALLBACK, EVENT_ERROR_FORBIDDEN, EVENT_ERROR_NOT_FOUND,
    EVENT_ERROR_RESOURCE_EXHAUSTED, EVENT_ERROR_UNSUPPORTED,
};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use store::NewSubscription;

use super::McpCaller;
use crate::state::HubState;
use callback::{CallbackError, CallbackSender};
use verification::{verification_cache_key, verify_callback, VerificationCache};

/// Per-attempt callback verification bound, matching the outbound delivery policy.
pub(crate) const EVENT_ATTEMPT_TIMEOUT_MS: u64 = 10_000;

/// Shared MCP Events runtime held by [`HubState`]: verification cache and callback transport.
pub(crate) struct McpEvents {
    callback: CallbackSender,
    verification: VerificationCache,
    attempt_timeout: Duration,
}

impl McpEvents {
    pub(crate) fn new() -> Self {
        Self {
            callback: CallbackSender::production(),
            verification: VerificationCache::new(),
            attempt_timeout: Duration::from_millis(EVENT_ATTEMPT_TIMEOUT_MS),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn for_test(attempt_timeout: Duration) -> Self {
        Self {
            callback: CallbackSender::local_http(),
            verification: VerificationCache::new(),
            attempt_timeout,
        }
    }
}

struct EventRpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl EventRpcError {
    fn invalid_params(message: impl Into<String>) -> Self {
        Self {
            code: -32602,
            message: message.into(),
            data: None,
        }
    }

    fn not_found() -> Self {
        Self {
            code: EVENT_ERROR_NOT_FOUND,
            message: "Event target not found".to_owned(),
            data: None,
        }
    }

    fn forbidden() -> Self {
        Self {
            code: EVENT_ERROR_FORBIDDEN,
            message: "MCP Events are not available to this principal".to_owned(),
            data: None,
        }
    }

    fn unsupported(message: impl Into<String>) -> Self {
        Self {
            code: EVENT_ERROR_UNSUPPORTED,
            message: message.into(),
            data: None,
        }
    }

    fn resource_exhausted(limit: &'static str, max: usize) -> Self {
        Self {
            code: EVENT_ERROR_RESOURCE_EXHAUSTED,
            message: "ResourceExhausted".to_owned(),
            data: Some(json!({ "limit": limit, "max": max })),
        }
    }

    fn verification_capacity() -> Self {
        Self::resource_exhausted(
            "event_verifications",
            crate::config::MAX_CONCURRENT_EVENT_VERIFICATIONS,
        )
    }

    fn callback(error: CallbackError) -> Self {
        Self {
            code: EVENT_ERROR_CALLBACK,
            message: "CallbackEndpointError".to_owned(),
            data: Some(json!({ "reason": error.reason() })),
        }
    }

    fn internal() -> Self {
        Self {
            code: -32603,
            message: "Internal error".to_owned(),
            data: None,
        }
    }

    fn revalidation(error: crate::error::ApiError) -> Self {
        Self {
            code: -32603,
            message: error.client_message().to_owned(),
            data: None,
        }
    }

    fn into_response(self, id: Value) -> Value {
        match self.data {
            Some(data) => error_response_with_data(id, self.code, self.message, data),
            None => error_response(id, self.code, self.message),
        }
    }
}

fn store_error(error: store::StoreError) -> EventRpcError {
    match error {
        store::StoreError::EventSubscriptionLimitExceeded { max } => {
            EventRpcError::resource_exhausted("subscriptions", max)
        }
        error => {
            tracing::warn!(%error, "MCP Events store operation failed");
            EventRpcError::internal()
        }
    }
}

/// Dispatch one JSON-RPC `events/*` method for an authenticated Remote MCP caller.
pub(crate) async fn handle(
    state: &HubState,
    headers: &HeaderMap,
    caller: &McpCaller,
    mode: McpMode,
    id: Value,
    method: &str,
    params: Option<&Value>,
) -> Result<Value, crate::error::ApiError> {
    if matches!(caller, McpCaller::AdminBearer { tier, .. } if tier.is_readonly())
        && matches!(method, "events/subscribe" | "events/unsubscribe")
    {
        return Ok(EventRpcError::forbidden().into_response(id));
    }
    let result = match method {
        "events/list" => list(caller, params),
        "events/subscribe" => match subscribe(state, headers, caller, mode, params).await {
            Ok(result) => Ok(result),
            Err(SubscribeError::Rpc(error)) => return Ok(error.into_response(id)),
            Err(SubscribeError::Api(error)) => return Err(error),
        },
        "events/unsubscribe" => unsubscribe(state, caller, params).await,
        _ => Err(EventRpcError {
            code: -32601,
            message: "Method not found".to_owned(),
            data: None,
        }),
    };
    Ok(match result {
        Ok(result) => success_response(id, result),
        Err(error) => error.into_response(id),
    })
}

fn principal_for(caller: &McpCaller) -> Result<(EventPrincipalKind, String), EventRpcError> {
    match caller {
        McpCaller::AdminBearer { credential_id, .. } => {
            Ok((EventPrincipalKind::Admin, credential_id.clone()))
        }
        McpCaller::OAuth(subject) => Ok((EventPrincipalKind::OAuth, subject.principal_id.clone())),
        McpCaller::Worker { .. } => Err(EventRpcError::forbidden()),
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EventListParams {
    #[serde(default)]
    cursor: Option<Value>,
}

fn parse_params<T: DeserializeOwned>(params: Option<&Value>) -> Result<T, EventRpcError> {
    let value = match params {
        None | Some(Value::Null) => Value::Object(Default::default()),
        Some(value) => value.clone(),
    };
    serde_json::from_value(value)
        .map_err(|error| EventRpcError::invalid_params(format!("invalid params: {error}")))
}

fn list(caller: &McpCaller, params: Option<&Value>) -> Result<Value, EventRpcError> {
    let _principal = principal_for(caller)?;
    let list: EventListParams = parse_params(params)?;
    if list.cursor.as_ref().is_some_and(|cursor| !cursor.is_null()) {
        return Err(EventRpcError::unsupported(
            "events/list cursors are not supported",
        ));
    }
    let response = EventListResponse {
        events: EventDefinition::catalog(),
    };
    serde_json::to_value(response).map_err(|_| EventRpcError::internal())
}

struct SubscriptionPreflight {
    principal_kind: EventPrincipalKind,
    principal_id: String,
    name: EventName,
    filter: EventFilter,
    callback_url: String,
    signing_key: WebhookSigningKey,
    ttl_ms: i64,
    id: String,
    now_ms: i64,
    existing_active: bool,
    same_key: bool,
}

enum SubscribeError {
    Rpc(EventRpcError),
    Api(crate::error::ApiError),
}

async fn subscribe(
    state: &HubState,
    headers: &HeaderMap,
    caller: &McpCaller,
    mode: McpMode,
    params: Option<&Value>,
) -> Result<Value, SubscribeError> {
    let preflight = crate::http::run_bounded(state.clone(), async {
        Ok::<_, crate::error::ApiError>(subscription_preflight(state, caller, params).await)
    })
    .await
    .map_err(SubscribeError::Api)?
    .map_err(SubscribeError::Rpc)?;
    let cache_key = verification_cache_key(&preflight.id, &preflight.signing_key);
    let needs_verification = !preflight.same_key
        && !(preflight.existing_active
            && state
                .mcp_events
                .verification
                .is_verified(&cache_key, Instant::now()));
    if needs_verification {
        let _verification_permit = state
            .event_verification_permits
            .clone()
            .try_acquire_owned()
            .map_err(|_| SubscribeError::Rpc(EventRpcError::verification_capacity()))?;
        verify_callback(
            &state.mcp_events,
            &preflight.callback_url,
            &preflight.id,
            &preflight.signing_key,
        )
        .await
        .map_err(|error| SubscribeError::Rpc(EventRpcError::callback(error)))?;
        state
            .mcp_events
            .verification
            .remember(cache_key, Instant::now());
    }
    let subscription = NewSubscription {
        id: preflight.id,
        principal_kind: preflight.principal_kind,
        principal_id: preflight.principal_id,
        event_name: preflight.name,
        filter: preflight.filter,
        callback_url: preflight.callback_url,
        signing_key: preflight.signing_key,
        expires_at_ms: preflight.now_ms.saturating_add(preflight.ttl_ms),
    };
    let now_ms = preflight.now_ms;
    let write_state = state.clone();
    let stored = crate::http::run_bounded(state.clone(), async move {
        if let Err(error) = crate::mcp::revalidate_mode(&write_state, headers, caller, mode).await {
            return Ok::<_, crate::error::ApiError>(Err(EventRpcError::revalidation(error)));
        }
        Ok::<_, crate::error::ApiError>(
            write_state
                .store
                .put_mcp_event_subscription(subscription, now_ms)
                .await
                .map_err(store_error),
        )
    })
    .await
    .map_err(SubscribeError::Api)?
    .map_err(SubscribeError::Rpc)?;
    let response = EventSubscribeResponse {
        id: stored.id,
        refresh_before: format_rfc3339_utc(stored.expires_at_ms),
        cursor: None,
        truncated: false,
    };
    serde_json::to_value(response).map_err(|_| SubscribeError::Rpc(EventRpcError::internal()))
}

async fn subscription_preflight(
    state: &HubState,
    caller: &McpCaller,
    params: Option<&Value>,
) -> Result<SubscriptionPreflight, EventRpcError> {
    let (principal_kind, principal_id) = principal_for(caller)?;
    let parsed: EventSubscribeParams = parse_params(params)?;
    let name = EventName::parse(&parsed.name).ok_or_else(EventRpcError::not_found)?;
    if !name.is_supported() {
        return Err(EventRpcError::unsupported(format!(
            "{} is deferred in this release",
            name.as_str()
        )));
    }
    let filter =
        EventFilter::parse(name, &parsed.arguments).map_err(EventRpcError::invalid_params)?;
    if parsed
        .cursor
        .as_ref()
        .is_some_and(|cursor| !cursor.is_null())
    {
        return Err(EventRpcError::unsupported(
            "replay cursors are not supported",
        ));
    }
    if parsed
        .max_age_ms
        .as_ref()
        .is_some_and(|value| !value.is_null())
    {
        return Err(EventRpcError::unsupported(
            "maxAgeMs replay is not supported",
        ));
    }
    let EventSubscriptionDelivery {
        mode: delivery_mode,
        url: callback_url,
        secret,
    } = parsed.delivery;
    if delivery_mode != "webhook" {
        return Err(EventRpcError::invalid_params(
            "delivery.mode must be webhook",
        ));
    }
    let raw_secret = secret
        .as_deref()
        .ok_or_else(|| EventRpcError::invalid_params("delivery.secret is required"))?;
    let signing_key = WebhookSigningKey::parse(raw_secret).map_err(|_| {
        EventRpcError::invalid_params(
            "delivery.secret must be whsec_ followed by Base64 decoding to 24-64 bytes",
        )
    })?;
    let callback_url = state
        .mcp_events
        .callback
        .validate_url(&callback_url)
        .map_err(EventRpcError::callback)?
        .to_string();
    // `ttlMs` omitted uses the server default. `ttlMs: null` requests an unbounded
    // subscription; this first release grants a finite default instead and returns a
    // finite `refreshBefore`, as the MCP Events guide permits when it does not grant an
    // unbounded lifetime.
    let ttl_ms = match parsed.ttl_ms {
        None | Some(Value::Null) => DEFAULT_EVENT_SUBSCRIPTION_TTL_MS,
        Some(value) => value.as_i64().ok_or_else(|| {
            EventRpcError::invalid_params("ttlMs must be an integer number of milliseconds")
        })?,
    };
    if ttl_ms < 0 {
        return Err(EventRpcError::invalid_params("ttlMs must not be negative"));
    }
    let ttl_ms = clamp_event_subscription_ttl_ms(ttl_ms);
    let visible = state
        .store
        .mcp_event_filter_targets_visible(filter.clone())
        .await
        .map_err(store_error)?;
    if !visible {
        return Err(EventRpcError::not_found());
    }
    let id = subscription_id(principal_kind, &principal_id, name, &filter, &callback_url);
    let now_ms = protocol::now_ms();
    let existing = state
        .store
        .mcp_event_subscription(id.clone())
        .await
        .map_err(store_error)?;
    let existing_active = existing
        .as_ref()
        .is_some_and(|subscription| subscription.is_active(now_ms));
    if !existing_active {
        state
            .store
            .check_mcp_event_subscription_capacity(principal_kind, principal_id.clone(), now_ms)
            .await
            .map_err(store_error)?;
    }
    let same_key = if existing_active {
        state
            .store
            .mcp_event_subscription_secret_matches(id.clone(), signing_key.clone(), now_ms)
            .await
            .map_err(store_error)?
    } else {
        false
    };
    Ok(SubscriptionPreflight {
        principal_kind,
        principal_id,
        name,
        filter,
        callback_url,
        signing_key,
        ttl_ms,
        id,
        now_ms,
        existing_active,
        same_key,
    })
}

async fn unsubscribe(
    state: &HubState,
    caller: &McpCaller,
    params: Option<&Value>,
) -> Result<Value, EventRpcError> {
    let (principal_kind, principal_id) = principal_for(caller)?;
    let parsed: EventUnsubscribeParams = parse_params(params)?;
    let name = EventName::parse(&parsed.name).ok_or_else(EventRpcError::not_found)?;
    let filter =
        EventFilter::parse(name, &parsed.arguments).map_err(EventRpcError::invalid_params)?;
    if parsed
        .delivery
        .mode
        .as_deref()
        .is_some_and(|mode| mode != "webhook")
    {
        return Err(EventRpcError::invalid_params(
            "delivery.mode must be webhook",
        ));
    }
    let callback_url = state
        .mcp_events
        .callback
        .validate_url(&parsed.delivery.url)
        .map_err(|error| {
            EventRpcError::invalid_params(format!("invalid callback URL: {}", error.reason()))
        })?
        .to_string();
    let id = subscription_id(principal_kind, &principal_id, name, &filter, &callback_url);
    let _ = state
        .store
        .revoke_mcp_event_subscription(principal_kind, principal_id, id, protocol::now_ms())
        .await
        .map_err(store_error)?;
    Ok(json!({}))
}
