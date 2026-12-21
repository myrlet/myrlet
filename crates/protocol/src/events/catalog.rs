//! Event catalog, filter arguments, and principal kinds.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Value};

use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::InboxDecision;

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
            Self::TaskFinished => {
                "A Task reached terminal finished through its authoritative Finish transition."
            }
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
                    return Err(format!("worker_id does not apply to {}", event.as_str()));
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
                    return Err(format!("only worker_id applies to {}", event.as_str()));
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
