//! Remote MCP Events protocol: catalog metadata, subscription filters, internal occurrences,
//! and the OpenAI webhook body adapter (`docs/architecture/mcp-events.md`).
//!
//! The internal occurrence is a typed domain value produced inside authoritative Store
//! transactions. The external body and signing headers are a separate wire adapter so the
//! Hub's occurrence model never depends on the webhook serialization.

use std::fmt;

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Value};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::attention::is_inbox_attention;
use crate::chat::SpaceMessage;
use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::{InboxDecision, InboxMessage};
use crate::{format_rfc3339_utc, hex_lower, random_mcp_id, sha256_hex};

/// Maximum encoded webhook body size accepted for one delivery.
pub const MAX_EVENT_WEBHOOK_BODY_BYTES: usize = 256 * 1024;
/// Maximum callback URL length in UTF-8 bytes.
pub const MAX_EVENT_CALLBACK_URL_BYTES: usize = 2048;
/// Default subscription lifetime when `ttlMs` is omitted.
pub const DEFAULT_EVENT_SUBSCRIPTION_TTL_MS: i64 = 24 * 60 * 60 * 1_000;
/// Shortest subscription lifetime a caller may request.
pub const MIN_EVENT_SUBSCRIPTION_TTL_MS: i64 = 60 * 1_000;
/// Longest subscription lifetime a caller may request.
pub const MAX_EVENT_SUBSCRIPTION_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

/// JSON-RPC error: event, subscription, or filter target not found.
pub const EVENT_ERROR_NOT_FOUND: i64 = -32011;
/// JSON-RPC error: the authenticated principal may not use Events.
pub const EVENT_ERROR_FORBIDDEN: i64 = -32012;
/// JSON-RPC error: unsupported feature such as replay, cursor, or a deferred event.
pub const EVENT_ERROR_UNSUPPORTED: i64 = -32014;
/// JSON-RPC error: callback verification or delivery endpoint failure.
pub const EVENT_ERROR_CALLBACK: i64 = -32015;

/// Standard Webhooks signing-secret prefix.
pub const WEBHOOK_SECRET_PREFIX: &str = "whsec_";
/// Minimum decoded Standard Webhooks signing-key bytes.
pub const MIN_WEBHOOK_SECRET_BYTES: usize = 24;
/// Maximum decoded Standard Webhooks signing-key bytes.
pub const MAX_WEBHOOK_SECRET_BYTES: usize = 64;

/// Header carrying the event id (or verification message id).
pub const WEBHOOK_ID_HEADER: &str = "webhook-id";
/// Header carrying the Unix-seconds signing timestamp.
pub const WEBHOOK_TIMESTAMP_HEADER: &str = "webhook-timestamp";
/// Header carrying the Standard Webhooks `v1,<base64>` signature.
pub const WEBHOOK_SIGNATURE_HEADER: &str = "webhook-signature";
/// Header identifying the MCP Events subscription.
pub const MCP_SUBSCRIPTION_ID_HEADER: &str = "X-MCP-Subscription-Id";

/// One catalog event name. `worker.offline` stays recognized but unsupported until the Hub
/// can persist a connection-end transition without a loss window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventName {
    InboxAttentionRequired,
    ChatOwnerMentioned,
    TaskFailed,
    TaskFinished,
    WorkerPendingApproval,
    WorkerOffline,
}

impl EventName {
    /// Every name in the approved catalog, including a deferred one.
    pub const ALL: [Self; 6] = [
        Self::InboxAttentionRequired,
        Self::ChatOwnerMentioned,
        Self::TaskFailed,
        Self::TaskFinished,
        Self::WorkerPendingApproval,
        Self::WorkerOffline,
    ];

    /// Canonical wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InboxAttentionRequired => "inbox.attention_required",
            Self::ChatOwnerMentioned => "chat.owner_mentioned",
            Self::TaskFailed => "task.failed",
            Self::TaskFinished => "task.finished",
            Self::WorkerPendingApproval => "worker.pending_approval",
            Self::WorkerOffline => "worker.offline",
        }
    }

    /// Parse one canonical event name.
    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|name| name.as_str() == raw)
    }

    /// Whether this first release can durably produce and deliver the event.
    pub fn is_supported(self) -> bool {
        !matches!(self, Self::WorkerOffline)
    }

    /// Fixed delivery modes the event supports.
    pub fn delivery(self) -> &'static [&'static str] {
        &["webhook"]
    }

    /// Stable human description exposed by `events/list`.
    pub fn description(self) -> &'static str {
        match self {
            Self::InboxAttentionRequired => {
                "A new unread Inbox notice or pending decision request appeared."
            }
            Self::ChatOwnerMentioned => {
                "A Space Chat message explicitly mentioned @owner or @admin."
            }
            Self::TaskFailed => "A Task reached its authoritative terminal failed state.",
            Self::TaskFinished => "A Task reached terminal finished through its authoritative Finish transition.",
            Self::WorkerPendingApproval => "A newly paired Worker is waiting for Admin approval.",
            Self::WorkerOffline => {
                "A Worker current connection ended without a replacement (deferred)."
            }
        }
    }

    /// Filter JSON Schema advertised for `events/subscribe` `arguments`.
    pub fn input_schema(self) -> Value {
        match self {
            Self::InboxAttentionRequired | Self::TaskFailed | Self::TaskFinished => json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "task_id": { "type": "string", "minLength": 16, "maxLength": 16 },
                },
                "additionalProperties": false,
                "anyOf": [
                    { "required": ["space_id"] },
                    { "required": ["task_id"] },
                ],
            }),
            Self::ChatOwnerMentioned => json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "task_id": { "type": "string", "minLength": 16, "maxLength": 16 },
                },
                "required": ["space_id"],
                "additionalProperties": false,
            }),
            Self::WorkerPendingApproval | Self::WorkerOffline => json!({
                "type": "object",
                "properties": {
                    "worker_id": { "type": "string", "minLength": 16, "maxLength": 16 },
                },
                "additionalProperties": false,
            }),
        }
    }

    /// Delivered `data` JSON Schema advertised by `events/list`.
    pub fn payload_schema(self) -> Value {
        match self {
            Self::InboxAttentionRequired => json!({
                "type": "object",
                "required": ["message_id", "space_id", "task_id", "attention_kind"],
                "properties": {
                    "message_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "attention_kind": {
                        "type": "string",
                        "enum": ["unread_message", "decision_request"],
                    },
                },
                "additionalProperties": false,
            }),
            Self::ChatOwnerMentioned => json!({
                "type": "object",
                "required": ["message_id", "space_id", "task_id", "mentions"],
                "properties": {
                    "message_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "task_id": { "type": ["string", "null"] },
                    "mentions": {
                        "type": "array",
                        "items": { "type": "string" },
                        "maxItems": crate::chat::MAX_SPACE_MESSAGE_MENTIONS,
                    },
                },
                "additionalProperties": false,
            }),
            Self::TaskFailed => json!({
                "type": "object",
                "required": ["space_id", "task_id", "failed_at", "failure_category"],
                "properties": {
                    "space_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "failed_at": { "type": "string", "format": "date-time" },
                    "failure_category": { "type": "string", "enum": ["terminated"] },
                },
                "additionalProperties": false,
            }),
            Self::TaskFinished => json!({
                "type": "object",
                "required": ["space_id", "task_id", "finished_at"],
                "properties": {
                    "space_id": { "type": "string" },
                    "task_id": { "type": "string" },
                    "finished_at": { "type": "string", "format": "date-time" },
                },
                "additionalProperties": false,
            }),
            Self::WorkerPendingApproval => json!({
                "type": "object",
                "required": ["worker_id"],
                "properties": {
                    "worker_id": { "type": "string" },
                },
                "additionalProperties": false,
            }),
            Self::WorkerOffline => json!({
                "type": "object",
                "required": ["worker_id", "offline_at"],
                "properties": {
                    "worker_id": { "type": "string" },
                    "offline_at": { "type": "string", "format": "date-time" },
                },
                "additionalProperties": false,
            }),
        }
    }
}

impl Serialize for EventName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for EventName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| serde::de::Error::custom("unknown event name"))
    }
}

/// One `events/list` catalog entry.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventDefinition {
    pub name: EventName,
    pub description: &'static str,
    pub delivery: &'static [&'static str],
    pub input_schema: Value,
    pub payload_schema: Value,
}

impl EventDefinition {
    /// One definition for `name`.
    pub fn new(name: EventName) -> Self {
        Self {
            name,
            description: name.description(),
            delivery: name.delivery(),
            input_schema: name.input_schema(),
            payload_schema: name.payload_schema(),
        }
    }

    /// The discoverable first-release catalog (deferred events are omitted).
    pub fn catalog() -> Vec<Self> {
        EventName::ALL
            .into_iter()
            .filter(|name| name.is_supported())
            .map(Self::new)
            .collect()
    }
}

/// Canonical `events/subscribe` filter arguments. Only the fields the event permits are
/// accepted; serialization order makes the deterministic subscription identity stable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<SpaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<WorkerId>,
}

impl EventFilter {
    /// Parse and event-specifically validate one `arguments` object.
    pub fn parse(event: EventName, arguments: &Value) -> Result<Self, String> {
        let filter: Self = serde_json::from_value(arguments.clone())
            .map_err(|error| format!("invalid event arguments: {error}"))?;
        filter.validate_for(event)?;
        Ok(filter)
    }

    /// Enforce required and forbidden filter fields for one event.
    pub fn validate_for(&self, event: EventName) -> Result<(), String> {
        if self
            .space_id
            .as_ref()
            .is_some_and(|space_id| !space_id.is_canonical())
        {
            return Err("space_id is not a valid Space identifier".to_owned());
        }
        match event {
            EventName::InboxAttentionRequired | EventName::TaskFailed | EventName::TaskFinished => {
                if self.worker_id.is_some() {
                    return Err(format!(
                        "worker_id does not apply to {}",
                        event.as_str()
                    ));
                }
                if self.space_id.is_none() && self.task_id.is_none() {
                    return Err("at least one of space_id or task_id is required".to_owned());
                }
            }
            EventName::ChatOwnerMentioned => {
                if self.worker_id.is_some() {
                    return Err("worker_id does not apply to chat.owner_mentioned".to_owned());
                }
                if self.space_id.is_none() {
                    return Err("space_id is required for chat.owner_mentioned".to_owned());
                }
            }
            EventName::WorkerPendingApproval | EventName::WorkerOffline => {
                if self.space_id.is_some() || self.task_id.is_some() {
                    return Err(format!(
                        "only worker_id applies to {}",
                        event.as_str()
                    ));
                }
            }
        }
        Ok(())
    }

    /// Canonical JSON used for deterministic subscription identity and storage.
    pub fn canonical_json(&self) -> String {
        serde_json::to_string(self).expect("event filter serializes")
    }

    /// Whether an occurrence scope satisfies every filter constraint.
    pub fn matches_scope(&self, scope: &EventScope) -> bool {
        self.space_id
            .as_ref()
            .is_none_or(|space_id| Some(space_id) == scope.space_id.as_ref())
            && self
                .task_id
                .as_ref()
                .is_none_or(|task_id| Some(task_id) == scope.task_id.as_ref())
            && self
                .worker_id
                .as_ref()
                .is_none_or(|worker_id| Some(worker_id) == scope.worker_id.as_ref())
    }
}

/// The resource references one occurrence or rendered body exposes for filter matching and
/// delivery-time visibility rechecks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventScope {
    pub space_id: Option<SpaceId>,
    pub task_id: Option<TaskId>,
    pub worker_id: Option<WorkerId>,
}

/// Broad category of an Inbox attention signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InboxAttentionKind {
    UnreadMessage,
    DecisionRequest,
}

impl InboxAttentionKind {
    /// The kind derived from one unified message's decision payload.
    pub fn for_decision(decision: Option<&InboxDecision>) -> Self {
        if decision.is_some() {
            Self::DecisionRequest
        } else {
            Self::UnreadMessage
        }
    }
}

/// Which principal family owns one subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventPrincipalKind {
    Admin,
    OAuth,
}

impl EventPrincipalKind {
    /// Canonical stored token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::OAuth => "oauth",
        }
    }

    /// Parse one stored token.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "admin" => Some(Self::Admin),
            "oauth" => Some(Self::OAuth),
            _ => None,
        }
    }
}

/// Typed internal occurrence data. `task.*` variants require a non-null [`TaskId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventData {
    InboxAttentionRequired {
        message_id: String,
        space_id: SpaceId,
        task_id: TaskId,
        attention_kind: InboxAttentionKind,
    },
    ChatOwnerMentioned {
        message_id: String,
        space_id: SpaceId,
        task_id: Option<TaskId>,
        mentions: Vec<String>,
    },
    TaskFailed {
        space_id: SpaceId,
        task_id: TaskId,
        failure_category: &'static str,
    },
    TaskFinished {
        space_id: SpaceId,
        task_id: TaskId,
    },
    WorkerPendingApproval {
        worker_id: WorkerId,
    },
}

impl EventData {
    /// Canonical event name for this data variant.
    pub fn event_name(&self) -> EventName {
        match self {
            Self::InboxAttentionRequired { .. } => EventName::InboxAttentionRequired,
            Self::ChatOwnerMentioned { .. } => EventName::ChatOwnerMentioned,
            Self::TaskFailed { .. } => EventName::TaskFailed,
            Self::TaskFinished { .. } => EventName::TaskFinished,
            Self::WorkerPendingApproval { .. } => EventName::WorkerPendingApproval,
        }
    }

    /// Resource references used for filter matching and delivery rechecks.
    pub fn scope(&self) -> EventScope {
        match self {
            Self::InboxAttentionRequired {
                space_id, task_id, ..
            } => EventScope {
                space_id: Some(space_id.clone()),
                task_id: Some(task_id.clone()),
                worker_id: None,
            },
            Self::ChatOwnerMentioned {
                space_id, task_id, ..
            } => EventScope {
                space_id: Some(space_id.clone()),
                task_id: task_id.clone(),
                worker_id: None,
            },
            Self::TaskFailed {
                space_id, task_id, ..
            }
            | Self::TaskFinished { space_id, task_id } => EventScope {
                space_id: Some(space_id.clone()),
                task_id: Some(task_id.clone()),
                worker_id: None,
            },
            Self::WorkerPendingApproval { worker_id } => EventScope {
                space_id: None,
                task_id: None,
                worker_id: Some(worker_id.clone()),
            },
        }
    }

    /// Whether this occurrence satisfies a subscription filter.
    pub fn matches(&self, filter: &EventFilter) -> bool {
        filter.matches_scope(&self.scope())
    }
}

/// One immutable, stable logical occurrence produced inside an authoritative transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventOccurrence {
    pub event_id: String,
    pub occurred_at_ms: i64,
    pub data: EventData,
}

impl EventOccurrence {
    /// Build the Inbox attention occurrence for one committed Inbox message.
    pub fn inbox_attention(message: &InboxMessage, space_id: SpaceId, now_ms: i64) -> Self {
        debug_assert!(is_inbox_attention(message));
        Self {
            event_id: occurrence_id(EventName::InboxAttentionRequired, &[message.id.as_str()]),
            occurred_at_ms: now_ms,
            data: EventData::InboxAttentionRequired {
                message_id: message.id.clone(),
                space_id,
                task_id: message.task_id.clone(),
                attention_kind: InboxAttentionKind::for_decision(message.decision.as_ref()),
            },
        }
    }

    /// Build the Inbox attention occurrence for one Space Chat row that enters the Inbox.
    ///
    /// The caller has already applied the shared `is_inbox_attention_state` predicate. A
    /// row without a Task sender is not an Inbox row and returns `None`.
    pub fn inbox_attention_from_space_message(message: &SpaceMessage, now_ms: i64) -> Option<Self> {
        let task_id = message.task_id.clone()?;
        Some(Self {
            event_id: occurrence_id(EventName::InboxAttentionRequired, &[message.id.as_str()]),
            occurred_at_ms: now_ms,
            data: EventData::InboxAttentionRequired {
                message_id: message.id.clone(),
                space_id: message.space_id.clone(),
                task_id,
                attention_kind: InboxAttentionKind::for_decision(message.decision.as_ref()),
            },
        })
    }

    /// Build the Chat Owner/Admin mention occurrence for one committed Space Chat message.
    pub fn chat_owner_mentioned(message: &SpaceMessage, now_ms: i64) -> Self {
        Self {
            event_id: occurrence_id(EventName::ChatOwnerMentioned, &[message.id.as_str()]),
            occurred_at_ms: now_ms,
            data: EventData::ChatOwnerMentioned {
                message_id: message.id.clone(),
                space_id: message.space_id.clone(),
                task_id: message.task_id.clone(),
                mentions: message.mentions.clone(),
            },
        }
    }

    /// Build the one `task.failed` occurrence for a Task's terminal transition.
    pub fn task_failed(space_id: SpaceId, task_id: TaskId, now_ms: i64) -> Self {
        Self {
            event_id: occurrence_id(EventName::TaskFailed, &[task_id.as_str()]),
            occurred_at_ms: now_ms,
            data: EventData::TaskFailed {
                space_id,
                task_id,
                failure_category: "terminated",
            },
        }
    }

    /// Build the one `task.finished` occurrence for a Finish transition into `finished`.
    pub fn task_finished(space_id: SpaceId, task_id: TaskId, now_ms: i64) -> Self {
        Self {
            event_id: occurrence_id(EventName::TaskFinished, &[task_id.as_str()]),
            occurred_at_ms: now_ms,
            data: EventData::TaskFinished { space_id, task_id },
        }
    }

    /// Build the one `worker.pending_approval` occurrence for one pairing commit.
    ///
    /// `pairing_ref` is the consumed one-time code's stored hash, so a later re-pairing
    /// produces a distinct deterministic event id.
    pub fn worker_pending_approval(
        worker_id: WorkerId,
        pairing_ref: &str,
        now_ms: i64,
    ) -> Self {
        Self {
            event_id: occurrence_id(
                EventName::WorkerPendingApproval,
                &[worker_id.as_str(), pairing_ref],
            ),
            occurred_at_ms: now_ms,
            data: EventData::WorkerPendingApproval { worker_id },
        }
    }

    /// Serialize the exact OpenAI webhook body bytes for this occurrence.
    pub fn encode_webhook_body(&self) -> Result<Vec<u8>, String> {
        let body = EventWebhookBody::from_occurrence(self);
        let bytes = serde_json::to_vec(&body)
            .map_err(|_| "the event webhook body could not be encoded".to_owned())?;
        if bytes.len() > MAX_EVENT_WEBHOOK_BODY_BYTES {
            return Err("the event webhook body exceeds the 256 KiB bound".to_owned());
        }
        Ok(bytes)
    }
}

/// The exact external OpenAI Events webhook body. `cursor` is always `null` because the
/// first release has no occurrence replay.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventWebhookBody {
    pub event_id: String,
    pub name: EventName,
    pub timestamp: String,
    pub data: EventWebhookData,
    pub cursor: Option<Value>,
}

impl EventWebhookBody {
    /// Adapt one internal occurrence to the external body model.
    pub fn from_occurrence(occurrence: &EventOccurrence) -> Self {
        let timestamp = format_rfc3339_utc(occurrence.occurred_at_ms);
        Self {
            event_id: occurrence.event_id.clone(),
            name: occurrence.data.event_name(),
            timestamp: timestamp.clone(),
            data: EventWebhookData::from_data(&occurrence.data, &timestamp),
            cursor: None,
        }
    }
}

/// Payload `data` shapes. Field names are the documented snake_case wire keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EventWebhookData {
    InboxAttentionRequired {
        message_id: String,
        space_id: SpaceId,
        task_id: TaskId,
        attention_kind: InboxAttentionKind,
    },
    ChatOwnerMentioned {
        message_id: String,
        space_id: SpaceId,
        task_id: Option<TaskId>,
        mentions: Vec<String>,
    },
    TaskFailed {
        space_id: SpaceId,
        task_id: TaskId,
        failed_at: String,
        failure_category: String,
    },
    TaskFinished {
        space_id: SpaceId,
        task_id: TaskId,
        finished_at: String,
    },
    WorkerPendingApproval {
        worker_id: WorkerId,
    },
}

impl EventWebhookData {
    fn from_data(data: &EventData, timestamp: &str) -> Self {
        match data {
            EventData::InboxAttentionRequired {
                message_id,
                space_id,
                task_id,
                attention_kind,
            } => Self::InboxAttentionRequired {
                message_id: message_id.clone(),
                space_id: space_id.clone(),
                task_id: task_id.clone(),
                attention_kind: *attention_kind,
            },
            EventData::ChatOwnerMentioned {
                message_id,
                space_id,
                task_id,
                mentions,
            } => Self::ChatOwnerMentioned {
                message_id: message_id.clone(),
                space_id: space_id.clone(),
                task_id: task_id.clone(),
                mentions: mentions.clone(),
            },
            EventData::TaskFailed {
                space_id,
                task_id,
                failure_category,
            } => Self::TaskFailed {
                space_id: space_id.clone(),
                task_id: task_id.clone(),
                failed_at: timestamp.to_owned(),
                failure_category: (*failure_category).to_owned(),
            },
            EventData::TaskFinished { space_id, task_id } => Self::TaskFinished {
                space_id: space_id.clone(),
                task_id: task_id.clone(),
                finished_at: timestamp.to_owned(),
            },
            EventData::WorkerPendingApproval { worker_id } => Self::WorkerPendingApproval {
                worker_id: worker_id.clone(),
            },
        }
    }
}

/// Extract the resource scope from one stored external body for delivery-time rechecks.
pub fn event_scope_from_webhook_body(body: &[u8]) -> Result<(EventName, EventScope), String> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| "stored event body is not valid JSON".to_owned())?;
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .and_then(EventName::parse)
        .ok_or_else(|| "stored event body has no supported name".to_owned())?;
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| "stored event body has no data object".to_owned())?;
    let space_id = parse_optional_id::<SpaceId>(data.get("space_id"), "space_id", SpaceId::is_canonical)?;
    let task_id = parse_optional_id::<TaskId>(data.get("task_id"), "task_id", |id| {
        TaskId::new(id.as_str()).is_ok()
    })?;
    let worker_id = parse_optional_id::<WorkerId>(data.get("worker_id"), "worker_id", |id| {
        WorkerId::new(id.as_str()).is_ok()
    })?;
    let scope = EventScope {
        space_id,
        task_id,
        worker_id,
    };
    let required = match name {
        EventName::InboxAttentionRequired | EventName::TaskFailed | EventName::TaskFinished => {
            scope.space_id.is_some() && scope.task_id.is_some()
        }
        EventName::ChatOwnerMentioned => scope.space_id.is_some(),
        EventName::WorkerPendingApproval | EventName::WorkerOffline => scope.worker_id.is_some(),
    };
    if !required {
        return Err(format!(
            "stored {} body lacks its required scope",
            name.as_str()
        ));
    }
    Ok((name, scope))
}

fn parse_optional_id<T>(
    value: Option<&Value>,
    field: &'static str,
    canonical: impl Fn(&T) -> bool,
) -> Result<Option<T>, String>
where
    T: DeserializeOwned,
{
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let raw = value
        .as_str()
        .ok_or_else(|| format!("stored {field} must be a string"))?;
    let parsed: T = serde_json::from_value(Value::String(raw.to_owned()))
        .map_err(|_| format!("stored {field} is not a canonical identifier"))?;
    if !canonical(&parsed) {
        return Err(format!("stored {field} is not a canonical identifier"));
    }
    Ok(Some(parsed))
}

/// Deterministic occurrence identity: one stable `evt_` id per logical transition parts.
pub fn occurrence_id(name: EventName, parts: &[&str]) -> String {
    let mut input = String::from("myrlet.mcp-events.occurrence.v1");
    input.push('\0');
    input.push_str(name.as_str());
    for part in parts {
        input.push('\0');
        input.push_str(part);
    }
    format!("evt_{}", &sha256_hex(input.as_bytes())[..32])
}

/// Deterministic subscription identity derived from principal, callback URL, event name, and
/// canonical filter arguments. Secret and expiry are excluded.
pub fn subscription_id(
    principal_kind: EventPrincipalKind,
    principal_id: &str,
    name: EventName,
    filter: &EventFilter,
    callback_url: &str,
) -> String {
    let mut input = String::from("myrlet.mcp-events.subscription.v1");
    for part in [
        principal_kind.as_str(),
        principal_id,
        name.as_str(),
        filter.canonical_json().as_str(),
        callback_url,
    ] {
        input.push('\0');
        input.push_str(part);
    }
    format!("sub_{}", &sha256_hex(input.as_bytes())[..32])
}

/// Clamp a requested subscription TTL to the documented 60-second to 7-day window.
pub fn clamp_event_subscription_ttl_ms(requested_ms: i64) -> i64 {
    requested_ms.clamp(
        MIN_EVENT_SUBSCRIPTION_TTL_MS,
        MAX_EVENT_SUBSCRIPTION_TTL_MS,
    )
}

/// Decoded Standard Webhooks signing key. `Debug` never prints key bytes.
#[derive(Clone)]
pub struct WebhookSigningKey(Vec<u8>);

impl fmt::Debug for WebhookSigningKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

impl WebhookSigningKey {
    /// Validate already-decoded key bytes.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        if !(MIN_WEBHOOK_SECRET_BYTES..=MAX_WEBHOOK_SECRET_BYTES).contains(&bytes.len()) {
            return Err(format!(
                "the signing key must decode to {MIN_WEBHOOK_SECRET_BYTES}..={MAX_WEBHOOK_SECRET_BYTES} bytes"
            ));
        }
        Ok(Self(bytes))
    }

    /// Parse one `whsec_<Base64>` subscription signing secret.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let encoded = raw
            .strip_prefix(WEBHOOK_SECRET_PREFIX)
            .ok_or_else(|| "the signing secret must start with whsec_".to_owned())?;
        if encoded.is_empty() {
            return Err("the signing secret has no Base64 key".to_owned());
        }
        let bytes = STANDARD
            .decode(encoded)
            .or_else(|_| STANDARD_NO_PAD.decode(encoded))
            .map_err(|_| "the signing secret is not valid Base64".to_owned())?;
        Self::from_bytes(bytes)
    }

    /// Raw decoded key bytes, used only for at-rest encryption and comparisons.
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    /// Constant-time equality over the decoded key bytes.
    pub fn matches(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && bool::from(self.0.as_slice().ct_eq(other.0.as_slice()))
    }

    /// Standard Webhooks `webhook-signature` value over exact body bytes.
    pub fn signature_header(&self, webhook_id: &str, timestamp_secs: i64, body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.0)
            .expect("HMAC-SHA256 accepts a key of any length");
        mac.update(webhook_id.as_bytes());
        mac.update(b".");
        mac.update(timestamp_secs.to_string().as_bytes());
        mac.update(b".");
        mac.update(body);
        format!("v1,{}", STANDARD.encode(mac.finalize().into_bytes()))
    }
}

/// One-time message id for the subscriber verification challenge.
pub fn verification_webhook_id() -> String {
    random_mcp_id("msg_verification_")
}

/// One fresh, unguessable subscriber verification challenge value.
pub fn verification_challenge() -> String {
    hex_lower(rand::random::<[u8; 32]>())
}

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

#[cfg(test)]
mod tests;
