//! Webhook administration wire types: the explicit connectivity test response and the
//! bounded in-memory recent delivery receipt projection (`webhooks.md`).
//!
//! A receipt carries delivery metadata and a coarse error reason only. It never contains a
//! webhook secret, request body, target URL, or response body.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{EventName, SpaceId, TaskId, WorkerId};

/// Maximum webhook identifier length in characters (`[a-z0-9][a-z0-9._-]*`).
pub const MAX_WEBHOOK_ID_CHARS: usize = 64;
/// Maximum outbound webhooks in one static configuration or dynamic `webhooks` table.
pub const MAX_WEBHOOKS: usize = 64;
/// Synthetic event name sent only by the explicit Admin connectivity test.
pub const WEBHOOK_TEST_EVENT: &str = "webhook.test";
/// Maximum custom static headers accepted on one webhook.
pub const MAX_WEBHOOK_HEADERS: usize = 2;
/// Maximum custom header name length in UTF-8 bytes.
pub const MAX_WEBHOOK_HEADER_NAME_BYTES: usize = 64;
/// Maximum custom header value length in UTF-8 bytes.
pub const MAX_WEBHOOK_HEADER_VALUE_BYTES: usize = 512;

const RESERVED_WEBHOOK_HEADERS: &[&str] = &[
    "host",
    "content-type",
    "content-length",
    "authorization",
    "webhook-id",
    "webhook-timestamp",
    "webhook-signature",
    "x-mcp-subscription-id",
];

/// Whether `raw` is a syntactically valid custom webhook header name
/// (`[A-Za-z0-9-]+`, 1..=64 bytes).
pub fn is_webhook_header_name(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_WEBHOOK_HEADER_NAME_BYTES
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

/// Whether `raw` collides case-insensitively with a header the dispatcher reserves.
pub fn is_reserved_webhook_header_name(raw: &str) -> bool {
    RESERVED_WEBHOOK_HEADERS
        .iter()
        .any(|reserved| raw.eq_ignore_ascii_case(reserved))
}

/// Whether `value` is a valid custom webhook header value: 1..=512 UTF-8 bytes with no
/// control characters (so CR/LF injection is rejected).
pub fn is_webhook_header_value(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_WEBHOOK_HEADER_VALUE_BYTES
        && !value.chars().any(char::is_control)
}

/// Validate one complete custom webhook header map using the shared static/dynamic rule.
pub fn validate_webhook_headers(headers: &BTreeMap<String, String>) -> Result<(), String> {
    if headers.len() > MAX_WEBHOOK_HEADERS {
        return Err(format!(
            "headers may contain at most {MAX_WEBHOOK_HEADERS} entries"
        ));
    }
    let mut seen = HashSet::new();
    for (name, value) in headers {
        if !is_webhook_header_name(name) {
            return Err(format!(
                "headers contains an invalid header name: names match [A-Za-z0-9-]+ and are 1..={MAX_WEBHOOK_HEADER_NAME_BYTES} bytes"
            ));
        }
        if is_reserved_webhook_header_name(name) {
            return Err(format!("headers contains a reserved header name: {name}"));
        }
        let lower = name.to_ascii_lowercase();
        if !seen.insert(lower) {
            return Err("headers contains a duplicate header name".to_owned());
        }
        if !is_webhook_header_value(value) {
            return Err(format!(
                "headers contains an invalid value for {name}: values are 1..={MAX_WEBHOOK_HEADER_VALUE_BYTES} UTF-8 bytes without control characters"
            ));
        }
    }
    Ok(())
}

/// Whether `raw` is a valid `hub.yaml` webhook identifier.
pub fn is_webhook_id(raw: &str) -> bool {
    let mut chars = raw.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return false;
    }
    raw.chars().count() <= MAX_WEBHOOK_ID_CHARS
        && chars.all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-')
        })
}

/// Where one outbound webhook entry comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookSource {
    Static,
    Dynamic,
}

wire_tokens! {
    WebhookSource {
        Static => "static",
        Dynamic => "dynamic",
    }
}

/// One sanitized outbound webhook record. Secret and bearer token material never appears;
/// only presence booleans are exposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookRecord {
    pub id: String,
    pub url: String,
    pub events: Vec<EventName>,
    pub space_id: Option<SpaceId>,
    pub task_id: Option<TaskId>,
    pub worker_id: Option<WorkerId>,
    pub enabled: bool,
    pub has_secret: bool,
    pub has_bearer_token: bool,
    /// Sorted custom static header names; values are never returned.
    #[serde(default)]
    pub header_names: Vec<String>,
    pub source: WebhookSource,
    /// Creation time for a SQLite dynamic entry; `null` for a static `hub.yaml` entry.
    pub created_at_ms: Option<i64>,
    /// Update time for a SQLite dynamic entry; `null` for a static `hub.yaml` entry.
    pub updated_at_ms: Option<i64>,
}

/// `GET /v1/webhooks` response: static and dynamic entries merged by id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookListResponse {
    pub webhooks: Vec<WebhookRecord>,
}

fn default_enabled() -> bool {
    true
}

/// `POST /v1/webhooks` request. Optional secret and bearer token values are accepted once
/// and never returned or logged; at least one remains absent unless configured.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateWebhookRequest {
    pub id: String,
    pub url: String,
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
}

fn redacted_header_map(headers: &BTreeMap<String, String>) -> BTreeMap<&str, &str> {
    headers
        .keys()
        .map(|name| (name.as_str(), "<redacted>"))
        .collect()
}

/// Hide userinfo in a webhook URL so a `Debug` log cannot echo embedded credentials.
fn redact_webhook_url(url: &str) -> std::borrow::Cow<'_, str> {
    let Some(scheme) = url.find("://") else {
        return std::borrow::Cow::Borrowed(url);
    };
    let rest = &url[scheme + 3..];
    let Some(at) = rest.find('@') else {
        return std::borrow::Cow::Borrowed(url);
    };
    if rest[..at].is_empty() {
        return std::borrow::Cow::Borrowed(url);
    }
    let mut redacted = String::with_capacity(url.len());
    redacted.push_str(&url[..scheme + 3]);
    redacted.push_str("<redacted>@");
    redacted.push_str(&rest[at + 1..]);
    std::borrow::Cow::Owned(redacted)
}

impl fmt::Debug for CreateWebhookRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CreateWebhookRequest")
            .field("id", &self.id)
            .field("url", &redact_webhook_url(&self.url))
            .field("events", &self.events)
            .field("space_id", &self.space_id)
            .field("task_id", &self.task_id)
            .field("worker_id", &self.worker_id)
            .field("enabled", &self.enabled)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "<redacted>"),
            )
            .field("headers", &self.headers.as_ref().map(redacted_header_map))
            .finish()
    }
}

/// Incremental header change used by the CLI for `--header-stdin` and `--clear-header`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebhookHeadersPatch {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clear: Vec<String>,
}

impl fmt::Debug for WebhookHeadersPatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WebhookHeadersPatch")
            .field("set", &redacted_header_map(&self.set))
            .field("clear", &self.clear)
            .finish()
    }
}

impl WebhookHeadersPatch {
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.clear.is_empty()
    }
}

/// `PATCH /v1/webhooks/{id}` request. An absent field is unchanged; an explicit `null`
/// clears an optional filter or secret field.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateWebhookRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "crate::api::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub space_id: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::api::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub task_id: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::api::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub worker_id: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "crate::api::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub secret: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::api::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub bearer_token: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::api::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub headers: Option<Option<BTreeMap<String, String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers_patch: Option<WebhookHeadersPatch>,
}

impl fmt::Debug for UpdateWebhookRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted = |value: &Option<Option<String>>| {
            value
                .as_ref()
                .map(|inner| inner.as_ref().map(|_| "<redacted>"))
        };
        let redacted_headers = self
            .headers
            .as_ref()
            .map(|inner| inner.as_ref().map(redacted_header_map));
        formatter
            .debug_struct("UpdateWebhookRequest")
            .field("url", &self.url.as_deref().map(redact_webhook_url))
            .field("events", &self.events)
            .field("space_id", &self.space_id)
            .field("task_id", &self.task_id)
            .field("worker_id", &self.worker_id)
            .field("enabled", &self.enabled)
            .field("secret", &redacted(&self.secret))
            .field("bearer_token", &redacted(&self.bearer_token))
            .field("headers", &redacted_headers)
            .field("headers_patch", &self.headers_patch)
            .finish()
    }
}

impl UpdateWebhookRequest {
    /// Whether any field is present.
    pub fn is_empty(&self) -> bool {
        self.url.is_none()
            && self.events.is_none()
            && self.space_id.is_none()
            && self.task_id.is_none()
            && self.worker_id.is_none()
            && self.enabled.is_none()
            && self.secret.is_none()
            && self.bearer_token.is_none()
            && self.headers.is_none()
            && self.headers_patch.is_none()
    }
}

/// `DELETE /v1/webhooks/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteWebhookResponse {
    pub id: String,
    pub removed: bool,
}

/// `POST /v1/webhooks/{id}/test` response.
///
/// A target non-2xx, redirect, timeout, or transport failure is reported in this body with
/// `error` set; `statusCode` is `null` when no HTTP response was received.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookTestResponse {
    pub webhook_id: String,
    pub event_id: String,
    pub status_code: Option<u16>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// One completed webhook delivery outcome kept in the bounded in-memory recent-delivery
/// ring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDeliveryReceipt {
    pub event_id: String,
    pub webhook_id: String,
    pub event_type: String,
    /// HTTP status of the final attempt, or `null` when no response was received.
    pub status_code: Option<u16>,
    /// Attempts made for this delivery (1..=4; an explicit test makes 1).
    pub attempts: u32,
    /// Wall-clock milliseconds from the first attempt start through the recorded outcome,
    /// including retry delays.
    pub latency_ms: u64,
    /// Completion time when the outcome was recorded, in Unix milliseconds.
    pub timestamp_ms: i64,
    /// Coarse failure reason, or `null` on a 2xx outcome.
    pub error: Option<String>,
}

/// `GET /v1/webhook-deliveries` response, newest first, at most 50 receipts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookDeliveryListResponse {
    pub deliveries: Vec<WebhookDeliveryReceipt>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn webhook_ids_follow_the_hub_yaml_rule() {
        for valid in ["ops", "ops-alerts", "local_test", "a.b-c", "0"] {
            assert!(is_webhook_id(valid), "{valid}");
        }
        for invalid in [
            "", "Ops", "-ops", ".ops", "ops/name", "ops name", "ops\n", "é",
        ] {
            assert!(!is_webhook_id(invalid), "{invalid:?}");
        }
        assert!(is_webhook_id(&"a".repeat(MAX_WEBHOOK_ID_CHARS)));
        assert!(!is_webhook_id(&"a".repeat(MAX_WEBHOOK_ID_CHARS + 1)));
    }

    #[test]
    fn responses_use_camel_case_and_explicit_nulls() {
        let test = WebhookTestResponse {
            webhook_id: "ops-alerts".into(),
            event_id: "evt_abc".into(),
            status_code: None,
            latency_ms: 12,
            error: Some("timed out".into()),
        };
        assert_eq!(
            serde_json::to_value(&test).unwrap(),
            serde_json::json!({
                "webhookId": "ops-alerts",
                "eventId": "evt_abc",
                "statusCode": null,
                "latencyMs": 12,
                "error": "timed out"
            })
        );

        let receipt = WebhookDeliveryReceipt {
            event_id: "evt_abc".into(),
            webhook_id: "ops-alerts".into(),
            event_type: WEBHOOK_TEST_EVENT.into(),
            status_code: Some(200),
            attempts: 1,
            latency_ms: 9,
            timestamp_ms: 1_700_000_000_000,
            error: None,
        };
        let list = WebhookDeliveryListResponse {
            deliveries: vec![receipt],
        };
        assert_eq!(
            serde_json::to_value(&list).unwrap()["deliveries"][0],
            serde_json::json!({
                "eventId": "evt_abc",
                "webhookId": "ops-alerts",
                "eventType": "webhook.test",
                "statusCode": 200,
                "attempts": 1,
                "latencyMs": 9,
                "timestampMs": 1_700_000_000_000_i64,
                "error": null
            })
        );
    }
    #[test]
    fn admin_webhook_dtos_use_camel_case_and_never_include_secrets_in_records() {
        let record = WebhookRecord {
            id: "ops".into(),
            url: "https://example.com/h".into(),
            events: vec![EventName::TaskFailed],
            space_id: Some(SpaceId::new("general")),
            task_id: None,
            worker_id: None,
            enabled: true,
            has_secret: true,
            has_bearer_token: true,
            header_names: vec!["X-API-Key".into()],
            source: WebhookSource::Dynamic,
            created_at_ms: Some(10),
            updated_at_ms: Some(20),
        };
        let value = serde_json::to_value(&record).unwrap();
        assert_eq!(value["hasSecret"], true);
        assert_eq!(value["hasBearerToken"], true);
        assert_eq!(value["source"], "dynamic");
        assert_eq!(value["events"], serde_json::json!(["task.failed"]));
        assert!(value.get("secret").is_none());
        assert!(value.get("bearerToken").is_none());

        let filter = serde_json::from_value::<UpdateWebhookRequest>(serde_json::json!({
            "spaceId": null,
            "secret": null,
            "events": ["task.failed"],
        }))
        .unwrap();
        assert_eq!(filter.space_id, Some(None));
        assert_eq!(filter.secret, Some(None));
        assert_eq!(filter.task_id, None);
        assert!(!filter.is_empty());
        let encoded = serde_json::to_value(&filter).unwrap();
        assert!(encoded.get("spaceId").is_some_and(Value::is_null));
        assert!(encoded.get("secret").is_some_and(Value::is_null));
        assert!(encoded.get("taskId").is_none());
        let create = CreateWebhookRequest {
            id: "ops".into(),
            url: "https://example.com/h".into(),
            events: vec!["task.failed".into()],
            space_id: None,
            task_id: None,
            worker_id: None,
            enabled: true,
            secret: Some("secret-value".into()),
            bearer_token: Some("bearer-value".into()),
            headers: Some(BTreeMap::from([(
                "X-API-Key".into(),
                "header-value".into(),
            )])),
        };
        let rendered = format!("{create:?}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
        assert!(!rendered.contains("secret-value"), "{rendered}");
        assert!(!rendered.contains("bearer-value"), "{rendered}");
        assert!(!rendered.contains("header-value"), "{rendered}");
        let update = UpdateWebhookRequest {
            secret: Some(Some("secret-value".into())),
            bearer_token: Some(Some("bearer-value".into())),
            headers: Some(Some(BTreeMap::from([(
                "X-API-Key".into(),
                "header-value".into(),
            )]))),
            ..UpdateWebhookRequest::default()
        };
        let rendered = format!("{update:?}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
        assert!(!rendered.contains("secret-value"), "{rendered}");
        assert!(!rendered.contains("bearer-value"), "{rendered}");
        assert!(!rendered.contains("header-value"), "{rendered}");
        let patch = WebhookHeadersPatch {
            set: BTreeMap::from([("X-API-Key".into(), "header-value".into())]),
            clear: vec!["X-Old".into()],
        };
        let rendered = format!("{patch:?}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
        assert!(!rendered.contains("header-value"), "{rendered}");
        assert!(rendered.contains("X-Old"), "{rendered}");
        let with_userinfo = CreateWebhookRequest {
            url: "https://user:top-secret-token@example.com/h".into(),
            secret: None,
            bearer_token: None,
            headers: None,
            ..create
        };
        let rendered = format!("{with_userinfo:?}");
        assert!(rendered.contains("<redacted>@"), "{rendered}");
        assert!(!rendered.contains("top-secret-token"), "{rendered}");
        assert!(!rendered.contains("user:"), "{rendered}");
        assert!(
            serde_json::from_value::<CreateWebhookRequest>(serde_json::json!({
                "id": "ops",
                "url": "https://example.com/h",
                "events": ["task.failed"],
                "unexpected": true,
            }))
            .is_err()
        );
    }

    #[test]
    fn custom_header_validation_enforces_bounds_and_reserved_names() {
        assert!(is_webhook_header_name("X-API-Key"));
        assert!(!is_webhook_header_name("Bad Name"));
        assert!(!is_webhook_header_name(
            &"a".repeat(MAX_WEBHOOK_HEADER_NAME_BYTES + 1)
        ));
        assert!(is_reserved_webhook_header_name("content-type"));
        assert!(is_reserved_webhook_header_name("Authorization"));
        assert!(is_reserved_webhook_header_name("WEBHOOK-ID"));
        assert!(is_reserved_webhook_header_name("X-MCP-Subscription-Id"));
        let valid = BTreeMap::from([("X-API-Key".into(), "value".into())]);
        assert!(validate_webhook_headers(&valid).is_ok());
        let too_many = BTreeMap::from([
            ("X-A".into(), "1".into()),
            ("X-B".into(), "2".into()),
            ("X-C".into(), "3".into()),
        ]);
        assert!(validate_webhook_headers(&too_many).is_err());
        let duplicate = BTreeMap::from([("X-A".into(), "1".into()), ("x-a".into(), "2".into())]);
        assert!(validate_webhook_headers(&duplicate).is_err());
        let reserved = BTreeMap::from([("Host".into(), "example.com".into())]);
        assert!(validate_webhook_headers(&reserved).is_err());
        let inject = BTreeMap::from([("X-A".into(), "a\r\nb".into())]);
        assert!(validate_webhook_headers(&inject).is_err());
        let empty = BTreeMap::from([("X-A".into(), "".into())]);
        assert!(validate_webhook_headers(&empty).is_err());
        let long = BTreeMap::from([("X-A".into(), "v".repeat(MAX_WEBHOOK_HEADER_VALUE_BYTES + 1))]);
        assert!(validate_webhook_headers(&long).is_err());
    }
}
