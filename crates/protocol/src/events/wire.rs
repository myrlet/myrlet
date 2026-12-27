//! JSON-RPC wire DTOs for `events/list`, `events/subscribe`, and `events/unsubscribe`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{EventDefinition, EventFilter, EventName, EventPrincipalKind};

/// `events/list` response.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventListResponse {
    pub events: Vec<EventDefinition>,
}

/// `events/subscribe` request as documented by the OpenAI MCP Events extension.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventSubscribeParams {
    pub name: String,
    pub arguments: Value,
    pub delivery: EventSubscriptionDelivery,
    #[serde(default)]
    pub cursor: Option<Value>,
    #[serde(default)]
    pub max_age_ms: Option<Value>,
    #[serde(default)]
    pub ttl_ms: Option<Value>,
}

/// `delivery` object of `events/subscribe`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventSubscriptionDelivery {
    pub mode: String,
    pub url: String,
    #[serde(default)]
    pub secret: Option<String>,
}

impl std::fmt::Debug for EventSubscriptionDelivery {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EventSubscriptionDelivery")
            .field("mode", &self.mode)
            .field("url", &"<redacted>")
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// `events/subscribe` response.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSubscribeResponse {
    pub id: String,
    pub refresh_before: String,
    pub cursor: Option<()>,
    pub truncated: bool,
}

/// `events/unsubscribe` request. Secret is neither required nor used.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventUnsubscribeParams {
    pub name: String,
    pub arguments: Value,
    pub delivery: EventUnsubscribeDelivery,
}

/// `delivery` object of `events/unsubscribe`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventUnsubscribeDelivery {
    #[serde(default)]
    pub mode: Option<String>,
    pub url: String,
}

/// Camel-case HTTP projection of one stored [`EventFilter`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSubscriptionFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<crate::SpaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<crate::TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<crate::WorkerId>,
}

impl From<&EventFilter> for EventSubscriptionFilter {
    fn from(filter: &EventFilter) -> Self {
        Self {
            space_id: filter.space_id.clone(),
            task_id: filter.task_id.clone(),
            worker_id: filter.worker_id.clone(),
        }
    }
}

/// Sanitized Admin projection of one dynamic Remote MCP Events subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSubscriptionRecord {
    pub id: String,
    pub principal_kind: EventPrincipalKind,
    pub principal_id: String,
    pub event_name: EventName,
    pub filter: EventSubscriptionFilter,
    pub callback_url: String,
    pub expires_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
}

/// `GET /v1/event-subscriptions` response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSubscriptionListResponse {
    pub subscriptions: Vec<EventSubscriptionRecord>,
}

/// `DELETE /v1/event-subscriptions/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteEventSubscriptionResponse {
    pub id: String,
    pub removed: bool,
}
