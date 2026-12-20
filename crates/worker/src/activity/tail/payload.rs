//! Payload finalization and merge helpers for the Activity tailer.

use protocol::{ActivityData, ActivityItem, ActivityStatus};

use crate::activity::{message_event, ActivityEvent};

/// Mark a restored or interrupted item incomplete without changing its retained payload.
pub(super) fn mark_incomplete(item: &mut ActivityItem) {
    match &mut item.data {
        ActivityData::Message(data) => data.status = ActivityStatus::Incomplete,
        ActivityData::Reasoning(data) => data.status = ActivityStatus::Incomplete,
        ActivityData::ToolCall(data) => data.status = ActivityStatus::Incomplete,
        ActivityData::BackgroundTask(data) => data.status = ActivityStatus::Incomplete,
        _ => {}
    }
}

/// Keep prior observed display-safe payload fields when a later observation (for example a
/// completion after restart, whose parser state was not persisted) omits them.
pub(super) fn merge_missing_payload(previous: &ActivityData, current: &mut ActivityData) {
    match (previous, current) {
        (ActivityData::Message(previous), ActivityData::Message(current)) => {
            if current.text.trim().is_empty() && !previous.text.trim().is_empty() {
                current.text = previous.text.clone();
            }
            if current.is_synthetic.is_none() {
                current.is_synthetic = previous.is_synthetic;
            }
        }
        (ActivityData::Reasoning(previous), ActivityData::Reasoning(current)) => {
            if current.text.is_none() {
                current.text = previous.text.clone();
            }
            if current.display_summary.is_none() {
                current.display_summary = previous.display_summary.clone();
            }
            if current.duration_ms.is_none() {
                current.duration_ms = previous.duration_ms;
            }
            if current.estimated_tokens.is_none() {
                current.estimated_tokens = previous.estimated_tokens;
            }
        }
        (ActivityData::ToolCall(previous), ActivityData::ToolCall(current)) => {
            if placeholder_tool_name(&current.name) {
                current.name = previous.name.clone();
            }
            if current.category.is_none()
                || (current.category == Some(protocol::ToolCallCategory::Other)
                    && previous
                        .category
                        .is_some_and(|category| category != protocol::ToolCallCategory::Other))
            {
                current.category = previous.category;
            }
            if current.input.is_none() {
                current.input = previous.input.clone();
            }
            if current.output.is_none() {
                current.output = previous.output.clone();
                current.truncated = previous.truncated;
                current.original_bytes = previous.original_bytes;
            }
            if current.progress.is_none() {
                current.progress = previous.progress.clone();
            }
            if current.duration_ms.is_none() {
                current.duration_ms = previous.duration_ms;
            }
            if current.is_error.is_none() {
                current.is_error = previous.is_error;
            }
        }
        (ActivityData::BackgroundTask(previous), ActivityData::BackgroundTask(current)) => {
            if current.task_id.is_empty() || current.task_id == "unknown" {
                current.task_id = previous.task_id.clone();
            }
            if current.description.is_none() {
                current.description = previous.description.clone();
            }
            if current.reported_status.is_none() {
                current.reported_status = previous.reported_status.clone();
            }
            if current.summary.is_none() {
                current.summary = previous.summary.clone();
            }
            if current.duration_ms.is_none() {
                current.duration_ms = previous.duration_ms;
            }
        }
        _ => {}
    }
}

fn placeholder_tool_name(name: &str) -> bool {
    matches!(
        name,
        "" | "unknown" | "tool" | "mcp_tool_call" | "web_search"
    )
}

/// The explicit, diagnosable item replacing a stream record larger than the read chunk.
pub(super) fn omitted_record_event() -> ActivityEvent {
    let mut event = message_event(
        None,
        protocol::MessageRole::System,
        "[record omitted by Worker: exceeds the 4 MiB event read limit]".to_owned(),
    );
    event.source_type = Some("worker".to_owned());
    event.source_subtype = Some("oversized_record".to_owned());
    event
}
