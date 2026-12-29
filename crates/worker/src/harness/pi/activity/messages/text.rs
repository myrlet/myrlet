//! Pi streamed text and thinking block state and event emission.

use serde_json::Value;

use protocol as p;

use super::super::{BlockState, PiParser};
use crate::activity::{
    bounded, first_str, message_event, string_field, ActivityEvent, ActivityStatus,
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
        let Some(message) = self.message.as_mut() else {
            return;
        };
        if message.suppressed || message.role != p::MessageRole::Assistant {
            return;
        }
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
        let Some(message) = self.message.as_mut() else {
            return;
        };
        let role = message.role;
        let timestamp_ms = message.timestamp_ms;
        let msg_key = message.key.clone();
        if message.suppressed || message.tool_result {
            return;
        }
        let text = {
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
                return;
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
        if self.message.is_none() {
            return;
        }
        let (thinking, text) = match delta {
            Value::String(text) => (false, text.as_str()),
            Value::Object(obj) => (
                string_field(obj, "type")
                    .is_some_and(|kind| matches!(kind, "thinking" | "thinking_delta")),
                first_str(obj, &["text", "thinking", "delta"]).unwrap_or_default(),
            ),
            _ => return,
        };
        self.apply_delta_text(index, thinking, text, out);
    }

    pub(super) fn apply_text_delta(
        &mut self,
        index: usize,
        text: &str,
        out: &mut Vec<ActivityEvent>,
    ) {
        self.apply_delta_text(index, false, text, out);
    }

    fn apply_delta_text(
        &mut self,
        index: usize,
        thinking: bool,
        text: &str,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(message) = self.message.as_mut() else {
            return;
        };
        let role = message.role;
        let timestamp_ms = message.timestamp_ms;
        let msg_key = message.key.clone();
        if message.suppressed || message.tool_result {
            return;
        }
        let key = format!("pi-msg:{msg_key}:{index}");
        let mut snapshot = None;
        {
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
                    current.push_str(text);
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
                            snapshot = Some(text.to_owned());
                        }
                        *slot = BlockState::Text {
                            text: text.to_owned(),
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
