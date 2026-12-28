//! Event classification and identifier extraction for the resumed Hub event stream.

use protocol::{HubStreamEvent, TaskId, WorkerId};

/// Which resumed stream frames can wake a wait. Everything else is acknowledged in
/// sequence without interrupting the ordinary polling cadence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResumeInterest {
    Settled,
    Any,
    Attention,
}

impl ResumeInterest {
    pub(crate) fn accepts(self, event: &HubStreamEvent) -> bool {
        match self {
            Self::Settled => is_settlement(event),
            Self::Any => is_settlement(event) || event.kind == "inbox.changed",
            Self::Attention => {
                is_failed_entry(event)
                    || event.kind == "task.failed"
                    || event.kind == "inbox.changed"
                    || event.kind == "inbox.attention_required"
                    || event.kind == "chat.owner_mentioned"
                    || is_worker_offline(event)
                    || event.kind == "worker.offline"
                    || is_worker_pending(event)
                    || event.kind == "worker.pending_approval"
            }
        }
    }
}

/// Whether one stream frame is a Round-settlement invalidation.
pub(crate) fn is_settlement(event: &HubStreamEvent) -> bool {
    event.kind == "task.lifecycle"
        && event
            .payload
            .get("kind")
            .and_then(serde_json::Value::as_str)
            == Some("settle")
}

fn is_worker_offline(event: &HubStreamEvent) -> bool {
    event.kind == "worker.presence"
        && event
            .payload
            .get("online")
            .and_then(serde_json::Value::as_bool)
            == Some(false)
}

fn is_worker_pending(event: &HubStreamEvent) -> bool {
    event.kind == "worker.paired"
        && event
            .payload
            .get("approval")
            .and_then(serde_json::Value::as_str)
            == Some("pending")
}

/// Whether a lifecycle hint is the report that actually entered the terminal `failed` state.
pub(crate) fn is_failed_entry(event: &HubStreamEvent) -> bool {
    if event.kind != "task.lifecycle" && event.kind != "task.finished" {
        return false;
    }
    if event
        .payload
        .get("status")
        .and_then(serde_json::Value::as_str)
        != Some("failed")
    {
        return false;
    }
    match event
        .payload
        .get("enteredFailed")
        .and_then(serde_json::Value::as_bool)
    {
        Some(entered) => entered,
        // Older events without the flag: only a settle could have entered failed directly.
        None => {
            event
                .payload
                .get("kind")
                .and_then(serde_json::Value::as_str)
                != Some("finish")
        }
    }
}

/// Extract the Task ID from a failed Task hint, accepting both the legacy lifecycle
/// invalidation payload and the unified `task.failed` notification body.
pub(crate) fn failed_event_task_id(event: &HubStreamEvent) -> Option<TaskId> {
    if event.kind == "task.failed" {
        return notification_field(event, "task_id", "taskId")
            .and_then(|raw| TaskId::new(raw).ok());
    }
    if !is_failed_entry(event) {
        return None;
    }
    event
        .payload
        .get("taskId")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| TaskId::new(raw).ok())
}

/// Extract the Worker ID from a Worker-offline hint, accepting either event shape.
pub(crate) fn worker_offline_id(event: &HubStreamEvent) -> Option<WorkerId> {
    if event.kind == "worker.offline" {
        return notification_field(event, "worker_id", "workerId")
            .and_then(|raw| WorkerId::new(raw).ok());
    }
    if !is_worker_offline(event) {
        return None;
    }
    event
        .payload
        .get("workerId")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| WorkerId::new(raw).ok())
}

/// Extract the Worker ID from a pending-approval hint, accepting either event shape.
pub(crate) fn worker_pending_id(event: &HubStreamEvent) -> Option<WorkerId> {
    if event.kind == "worker.pending_approval" {
        return notification_field(event, "worker_id", "workerId")
            .and_then(|raw| WorkerId::new(raw).ok());
    }
    if !is_worker_pending(event) {
        return None;
    }
    event
        .payload
        .get("workerId")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| WorkerId::new(raw).ok())
}

/// Read one unified notification data field, tolerating tests that flatten `data` and the
/// legacy camelCase spelling.
pub(crate) fn notification_field<'a>(
    event: &'a HubStreamEvent,
    snake: &str,
    camel: &str,
) -> Option<&'a str> {
    let data = event.payload.get("data").unwrap_or(&event.payload);
    data.get(snake)
        .or_else(|| data.get(camel))
        .and_then(serde_json::Value::as_str)
}
