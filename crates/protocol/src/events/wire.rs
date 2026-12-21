//! JSON-RPC wire DTOs for `events/list`, `events/subscribe`, and `events/unsubscribe`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::EventDefinition;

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
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventSubscriptionDelivery {
    pub mode: String,
    pub url: String,
    #[serde(default)]
    pub secret: Option<String>,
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
