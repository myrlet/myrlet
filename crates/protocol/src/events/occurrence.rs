//! Typed internal occurrences, webhook body adaptation, and deterministic identities.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::attention::is_inbox_attention;
use crate::chat::SpaceMessage;
use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::InboxMessage;
use crate::{format_rfc3339_utc, sha256_hex};

use super::{
    EventFilter, EventName, EventPrincipalKind, EventScope, InboxAttentionKind,
    MAX_EVENT_WEBHOOK_BODY_BYTES,
};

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
    WorkerOffline {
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
            Self::WorkerOffline { .. } => EventName::WorkerOffline,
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
            Self::WorkerPendingApproval { worker_id } | Self::WorkerOffline { worker_id } => {
                EventScope {
                    space_id: None,
                    task_id: None,
                    worker_id: Some(worker_id.clone()),
                }
            }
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
    pub fn worker_pending_approval(worker_id: WorkerId, pairing_ref: &str, now_ms: i64) -> Self {
        Self {
            event_id: occurrence_id(
                EventName::WorkerPendingApproval,
                &[worker_id.as_str(), pairing_ref],
            ),
            occurred_at_ms: now_ms,
            data: EventData::WorkerPendingApproval { worker_id },
        }
    }

    /// Build one `worker.offline` occurrence for a Worker connection that ended without
    /// a replacement connection.
    pub fn worker_offline(worker_id: WorkerId, now_ms: i64) -> Self {
        let offline_at = now_ms.to_string();
        Self {
            event_id: occurrence_id(
                EventName::WorkerOffline,
                &[worker_id.as_str(), offline_at.as_str()],
            ),
            occurred_at_ms: now_ms,
            data: EventData::WorkerOffline { worker_id },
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
    WorkerOffline {
        worker_id: WorkerId,
        offline_at: String,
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
            EventData::WorkerOffline { worker_id } => Self::WorkerOffline {
                worker_id: worker_id.clone(),
                offline_at: timestamp.to_owned(),
            },
        }
    }
}

/// Extract the resource scope from one stored external body for delivery-time rechecks.
pub fn event_scope_from_webhook_body(body: &[u8]) -> Result<(EventName, EventScope), String> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| "stored event body is not valid JSON".to_owned())?;
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .and_then(EventName::parse)
        .ok_or_else(|| "stored event body has no supported name".to_owned())?;
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| "stored event body has no data object".to_owned())?;
    let space_id =
        parse_optional_id::<SpaceId>(data.get("space_id"), "space_id", SpaceId::is_canonical)?;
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

/// Whether `raw` is a canonical deterministic MCP Events subscription id (`sub_` + 32
/// lowercase hex characters).
pub fn is_event_subscription_id(raw: &str) -> bool {
    raw.strip_prefix("sub_").is_some_and(|rest| {
        rest.len() == 32
            && rest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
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
