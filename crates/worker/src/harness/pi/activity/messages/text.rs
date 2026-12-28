//! Pi streamed text and thinking block state and event emission.

use serde_json::Value;

use protocol as p;

use super::super::{BlockState, PiParser};
use crate::activity::{
    bounded, first_string, message_event, string_field, ActivityEvent, ActivityStatus,
};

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
                    current.push_str(&text);
                    snapshot = Some(current.clone());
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
                        *slot = BlockState::Text {
                            text: text.clone(),
                            completed: false,
                        };
                        snapshot = Some(text.clone());
                    }
                }
            }
        }
        if let Some(text) = snapshot.filter(|text| has_display_text(text)) {
            emit_text_block(
                key,
                role,
                bounded(text, 64 * 1024),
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
