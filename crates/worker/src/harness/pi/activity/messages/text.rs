//! Pi streamed text and thinking block state and event emission.

use serde_json::Value;

use protocol as p;

use super::super::{BlockState, PiParser};
use crate::activity::{
    bounded, first_string, message_event, string_field, ActivityEvent, ActivityStatus,
};

/// Activity text bound for one emitted message snapshot.
const MAX_TEXT_BYTES: usize = 64 * 1024;
/// Accumulated text up to this many bytes emits a running snapshot on every update: small
/// messages stay responsive and the copy is cheap.
const STREAM_SNAPSHOT_SMALL_BYTES: usize = 4 * 1024;
/// Past the small-message bound, a running snapshot is emitted only when the accumulated
/// text crosses a multiple of this step, instead of cloning the growing string on every
/// delta. Sequence assignment collapses updates onto one item anyway.
const STREAM_SNAPSHOT_STEP_BYTES: usize = 4 * 1024;

/// Whether a running text snapshot should be emitted when accumulated text grows from
/// `before` to `after` bytes. Once the text is past [`MAX_TEXT_BYTES`] every running snapshot
/// would be truncated, so only the completion carries further content.
pub(super) fn should_emit_snapshot(before: usize, after: usize) -> bool {
    after <= STREAM_SNAPSHOT_SMALL_BYTES
        || (before <= MAX_TEXT_BYTES
            && (after > MAX_TEXT_BYTES
                || before / STREAM_SNAPSHOT_STEP_BYTES != after / STREAM_SNAPSHOT_STEP_BYTES))
}

impl PiParser {
    pub(super) fn ensure_text_block(&mut self, index: usize) {
        let Some(message) = self.message.as_mut() else {
            return;
        };
        if let Some(slot @ BlockState::Other) = message.block_slot(index) {
            *slot = BlockState::Text {
                text: String::new(),
                completed: false,
            };
        }
    }

    pub(super) fn ensure_thinking_block(&mut self, index: usize) {
        let Some((suppressed, role)) = self
            .message
            .as_ref()
            .map(|message| (message.suppressed, message.role))
        else {
            return;
        };
        if suppressed || role != p::MessageRole::Assistant {
            return;
        }
        let message = self.message.as_mut().expect("message");
        if let Some(slot @ BlockState::Other) = message.block_slot(index) {
            *slot = BlockState::Thinking {
                display: None,
                duration_ms: None,
                completed: false,
            };
        }
    }

    pub(super) fn replace_text_block(
        &mut self,
        index: usize,
        text: &str,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some((msg_key, role, suppressed, tool_result, timestamp_ms)) =
            self.message.as_ref().map(|message| {
                (
                    message.key.clone(),
                    message.role,
                    message.suppressed,
                    message.tool_result,
                    message.timestamp_ms,
                )
            })
        else {
            return;
        };
        if suppressed || tool_result {
            return;
        }
        let text = {
            let message = self.message.as_mut().expect("message");
            let Some(slot) = message.block_slot(index) else {
                return;
            };
            if !matches!(slot, BlockState::Text { .. }) {
                *slot = BlockState::Text {
                    text: String::new(),
                    completed: false,
                };
            }
            let BlockState::Text {
                text: current,
                completed,
            } = slot
            else {
                unreachable!();
            };
            if has_display_text(text) {
                current.clear();
                current.push_str(text);
            }
            *completed = true;
            current.clone()
        };
        if !has_display_text(&text) {
            return;
        }
        let key = format!("pi-msg:{msg_key}:{index}");
        emit_text_block(
            key,
            role,
            text,
            ActivityStatus::Completed,
            timestamp_ms,
            out,
        );
    }

    pub(super) fn apply_delta(
        &mut self,
        index: usize,
        delta: &Value,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some((msg_key, role, suppressed, tool_result, timestamp_ms)) =
            self.message.as_ref().map(|message| {
                (
                    message.key.clone(),
                    message.role,
                    message.suppressed,
                    message.tool_result,
                    message.timestamp_ms,
                )
            })
        else {
            return;
        };
        let (kind, text) = match delta {
            Value::String(text) => (None, text.clone()),
            Value::Object(obj) => (
                string_field(obj, "type").map(str::to_owned),
                first_string(obj, &["text", "thinking", "delta"]).unwrap_or_default(),
            ),
            _ => return,
        };
        let thinking =
            kind.as_deref() == Some("thinking") || kind.as_deref() == Some("thinking_delta");
        if suppressed || tool_result {
            return;
        }
        let key = format!("pi-msg:{msg_key}:{index}");
        let mut snapshot = None;
        {
            let message = self.message.as_mut().expect("message");
            let Some(slot) = message.block_slot(index) else {
                return;
            };
            match slot {
                BlockState::Text {
                    text: current,
                    completed,
                } => {
                    if *completed {
                        return;
                    }
                    let before = current.len();
                    current.push_str(&text);
                    if should_emit_snapshot(before, current.len()) {
                        snapshot = Some(current.clone());
                    }
                }
                BlockState::Thinking { .. } => {}
                BlockState::ToolCall => {}
                BlockState::Other => {
                    if thinking {
                        *slot = BlockState::Thinking {
                            display: None,
                            duration_ms: None,
                            completed: false,
                        };
                    } else if role == p::MessageRole::Assistant {
                        if should_emit_snapshot(0, text.len()) {
                            snapshot = Some(text.clone());
                        }
                        *slot = BlockState::Text {
                            text,
                            completed: false,
                        };
                    }
                }
            }
        }
        if let Some(text) = snapshot.filter(|text| has_display_text(text)) {
            emit_text_block(
                key,
                role,
                bounded(text, MAX_TEXT_BYTES),
                ActivityStatus::Running,
                timestamp_ms,
                out,
            );
        }
    }
}

pub(super) fn has_display_text(text: &str) -> bool {
    !text.trim().is_empty()
}

pub(super) fn emit_text_block(
    key: String,
    role: p::MessageRole,
    text: String,
    status: ActivityStatus,
    timestamp_ms: Option<i64>,
    out: &mut Vec<ActivityEvent>,
) {
    let mut event = message_event(Some(key), role, text);
    if let p::ActivityData::Message(data) = &mut event.data {
        data.status = status;
    }
    event.status = Some(status);
    event.timestamp_ms = timestamp_ms;
    out.push(event);
}
