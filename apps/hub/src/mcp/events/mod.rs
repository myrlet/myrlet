//! Remote MCP Events methods, callback verification, and durable delivery (`mcp-events.md`).
//!
//! The Store owns subscription rows, occurrence emission, and delivery leases. This module
//! owns the authenticated Remote MCP surface, problem-details error mapping, callback
//! verification cache, and the background delivery loop.

mod callback;
mod dispatcher;
#[cfg(test)]
mod tests;
mod verification;

use std::time::{Duration, Instant};

use protocol::{
    clamp_event_subscription_ttl_ms, error_response, error_response_with_data, format_rfc3339_utc,
    subscription_id, success_response, EventDefinition, EventFilter, EventListResponse, EventName,
    EventPrincipalKind, EventSubscribeParams, EventSubscribeResponse, EventSubscriptionDelivery,
    EventUnsubscribeParams, WebhookSigningKey, DEFAULT_EVENT_SUBSCRIPTION_TTL_MS,
    EVENT_ERROR_CALLBACK, EVENT_ERROR_FORBIDDEN, EVENT_ERROR_NOT_FOUND, EVENT_ERROR_UNSUPPORTED,
};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use store::NewSubscription;

use super::McpCaller;
use crate::state::HubState;
use callback::{CallbackError, CallbackSender};
use verification::{verification_cache_key, verify_callback, VerificationCache};

/// Four total delivery attempts: the initial attempt plus delays of 1 s, 5 s, and 15 s.
pub(crate) const EVENT_RETRY_DELAYS_MS: [u64; 3] = [1_000, 5_000, 15_000];
/// Per-attempt callback bound, matching the existing outbound webhook policy.
pub(crate) const EVENT_ATTEMPT_TIMEOUT_MS: u64 = 10_000;
/// Delivery lease must outlast one attempt so a live dispatcher is never double-claimed.
pub(crate) const EVENT_LEASE_MS: i64 = 30_000;
/// Periodic recovery scan interval; startup scan runs immediately.
pub(crate) const EVENT_POLL_INTERVAL_MS: u64 = 500;
/// Maximum due deliveries leased per scan.
pub(crate) const EVENT_BATCH_LIMIT: usize = 16;
/// Maximum concurrent delivery attempts in one dispatcher.
const EVENT_MAX_IN_FLIGHT: usize = 8;

/// Delivery timing. Production uses the fixed constants; unit tests shrink them.
#[derive(Clone)]
pub(crate) struct EventTiming {
    pub(crate) attempt_timeout: Duration,
    pub(crate) retry_delays_ms: Vec<u64>,
    pub(crate) lease_ms: i64,
    pub(crate) poll_interval: Duration,
    pub(crate) batch_limit: usize,
}

impl Default for EventTiming {
    fn default() -> Self {
        Self {
            attempt_timeout: Duration::from_millis(EVENT_ATTEMPT_TIMEOUT_MS),
            retry_delays_ms: EVENT_RETRY_DELAYS_MS.to_vec(),
            lease_ms: EVENT_LEASE_MS,
            poll_interval: Duration::from_millis(EVENT_POLL_INTERVAL_MS),
            batch_limit: EVENT_BATCH_LIMIT,
        }
    }
}

/// Shared MCP Events runtime held by [`HubState`]: verification cache, callback transport,
/// and delivery timing.
pub(crate) struct McpEvents {
    callback: CallbackSender,
    verification: VerificationCache,
    timing: EventTiming,
}

/// Spawn the single background delivery dispatcher for one Hub state.
pub(crate) fn spawn_loop(state: &HubState) -> tokio::task::JoinHandle<()> {
    McpEvents::spawn_loop(state)
}

impl McpEvents {
    pub(crate) fn new() -> Self {
        Self {
            callback: CallbackSender::production(),
            verification: VerificationCache::new(),
            timing: EventTiming::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(timing: EventTiming) -> Self {
        Self {
            callback: CallbackSender::local_http(),
            verification: VerificationCache::new(),
            timing,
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
}

fn store_error(error: store::StoreError) -> EventRpcError {
    tracing::warn!(%error, "MCP Events store operation failed");
    EventRpcError::internal()
}

/// Dispatch one JSON-RPC `events/*` method for an authenticated Remote MCP caller.
pub(crate) async fn handle(
    state: &HubState,
    caller: &McpCaller,
    id: Value,
    method: &str,
    params: Option<&Value>,
) -> Value {
    let result = match method {
        "events/list" => list(caller, params),
        "events/subscribe" => subscribe(state, caller, params).await,
        "events/unsubscribe" => unsubscribe(state, caller, params).await,
        _ => Err(EventRpcError {
            code: -32601,
            message: "Method not found".to_owned(),
            data: None,
        }),
    };
    match result {
        Ok(result) => success_response(id, result),
        Err(error) => match error.data {
            Some(data) => error_response_with_data(id, error.code, error.message, data),
            None => error_response(id, error.code, error.message),
        },
    }
}

fn principal_for(caller: &McpCaller) -> Result<(EventPrincipalKind, String), EventRpcError> {
    match caller {
        McpCaller::AdminBearer { credential_id } => {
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

async fn subscribe(
    state: &HubState,
    caller: &McpCaller,
    params: Option<&Value>,
) -> Result<Value, EventRpcError> {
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
        mode,
        url: callback_url,
        secret,
    } = parsed.delivery;
    if mode != "webhook" {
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
    state
        .mcp_events
        .callback
        .validate_url(&callback_url)
        .map_err(EventRpcError::callback)?;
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
    let same_key = match existing.as_ref() {
        Some(subscription) if subscription.is_active(now_ms) => state
            .store
            .mcp_event_subscription_secret_matches(id.clone(), signing_key.clone(), now_ms)
            .await
            .map_err(store_error)?,
        _ => false,
    };
    let cache_key =
        verification_cache_key(principal_kind, &principal_id, &callback_url, &signing_key);
    let cache_allowed = existing
        .as_ref()
        .is_none_or(|subscription| subscription.is_active(now_ms));
    if !same_key
        && !(cache_allowed
            && state
                .mcp_events
                .verification
                .is_verified(&cache_key, Instant::now()))
    {
        verify_callback(&state.mcp_events, &callback_url, &id, &signing_key)
            .await
            .map_err(EventRpcError::callback)?;
        state
            .mcp_events
            .verification
            .remember(cache_key, Instant::now());
    }
    let stored = state
        .store
        .put_mcp_event_subscription(
            NewSubscription {
                id,
                principal_kind,
                principal_id,
                event_name: name,
                filter,
                callback_url,
                signing_key,
                expires_at_ms: now_ms.saturating_add(ttl_ms),
            },
            now_ms,
        )
        .await
        .map_err(store_error)?;
    let response = EventSubscribeResponse {
        id: stored.id,
        refresh_before: format_rfc3339_utc(stored.expires_at_ms),
        cursor: None,
        truncated: false,
    };
    serde_json::to_value(response).map_err(|_| EventRpcError::internal())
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
    state
        .mcp_events
        .callback
        .validate_url(&parsed.delivery.url)
        .map_err(|error| {
            EventRpcError::invalid_params(format!("invalid callback URL: {}", error.reason()))
        })?;
    let id = subscription_id(
        principal_kind,
        &principal_id,
        name,
        &filter,
        &parsed.delivery.url,
    );
    let _ = state
        .store
        .revoke_mcp_event_subscription(principal_kind, principal_id, id, protocol::now_ms())
        .await
        .map_err(store_error)?;
    Ok(json!({}))
}
