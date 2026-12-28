//! Pi message lifecycle: `message_start`, `message_update` and `message_end`.
//!
//! A message keeps one positional or native-id key across its streamed updates and final
//! snapshot. Content-block projection lives in [`blocks`]; final snapshot completion lives in
//! [`end`].

use serde_json::{Map, Value};

use protocol as p;

use super::{BlockState, FinalStop, MessageState, PiParser};
use crate::activity::{error_event, string_field, ActivityEvent, RunFacts};

mod blocks;
mod end;
#[cfg(test)]
mod tests;
mod text;

/// Maximum native content blocks retained for one message. Pi `contentIndex` values are dense
/// positions in the native content array; a larger or non-integer index is malformed and must
/// not grow the block vector.
pub(super) const MAX_CONTENT_BLOCKS: usize = 1024;

/// Validate a native `contentIndex` before it can index or grow the block vector. An absent
/// index means the default first block; an invalid or out-of-range index is logged and ignored.
pub(super) fn content_index(obj: &Map<String, Value>) -> Option<usize> {
    let Some(value) = obj.get("contentIndex") else {
        return Some(0);
    };
    match value.as_u64() {
        Some(index) if index < MAX_CONTENT_BLOCKS as u64 => Some(index as usize),
        Some(index) => {
            tracing::warn!(
                content_index = index,
                limit = MAX_CONTENT_BLOCKS,
                "skipping Pi content block with an out-of-range contentIndex"
            );
            None
        }
        None => {
            tracing::warn!("skipping Pi content block with a negative or non-integer contentIndex");
            None
        }
    }
}

impl MessageState {
    /// Bounded block slot: grow the sparse vector only while the index is within the bound.
    fn block_slot(&mut self, index: usize) -> Option<&mut BlockState> {
        if index >= MAX_CONTENT_BLOCKS {
            return None;
        }
        while self.blocks.len() <= index {
            self.blocks.push(BlockState::Other);
        }
        Some(&mut self.blocks[index])
    }
}

impl PiParser {
    pub(super) fn start_message(&mut self, obj: &Map<String, Value>) {
        let message = obj.get("message").and_then(Value::as_object);
        let native_role = message.and_then(|message| string_field(message, "role"));
        let tool_result = matches!(native_role, Some("toolResult") | Some("tool_result"));
        let role = match message {
            Some(_) => message_role(message),
            // A resumed stream can begin at a `message_update` whose RPC record carries no
            // `message` snapshot (only `assistantMessageEvent`). It still belongs to the
            // assistant message being streamed, never to the suppressed startup prompt.
            None if string_field(obj, "type") == Some("message_update") => {
                p::MessageRole::Assistant
            }
            None => message_role(message),
        };
        let suppressed = role == p::MessageRole::User && !tool_result && {
            self.user_messages += 1;
            self.user_messages == 1
        };
        self.message_index += 1;
        let key = message_key(obj, self.turn_index, self.message_index);
        self.message = Some(MessageState {
            key,
            role,
            tool_result,
            suppressed,
            blocks: Vec::new(),
            timestamp_ms: message_timestamp(obj),
        });
    }

    fn note_message_timestamp(&mut self, timestamp_ms: Option<i64>) {
        if let (Some(timestamp_ms), Some(message)) = (timestamp_ms, self.message.as_mut()) {
            if message.timestamp_ms.is_none() {
                message.timestamp_ms = Some(timestamp_ms);
            }
        }
    }

    pub(super) fn update_message(
        &mut self,
        obj: &Map<String, Value>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if self.message.is_none() {
            self.start_message(obj);
        }
        self.note_message_timestamp(message_timestamp(obj));
        if let Some(event) = obj.get("assistantMessageEvent").and_then(Value::as_object) {
            self.apply_assistant_event(event, out);
            return;
        }
        let Some(msg) = obj.get("message").and_then(Value::as_object) else {
            if let Some(delta) = obj.get("delta") {
                if let Some(index) = content_index(obj) {
                    self.apply_delta(index, delta, out);
                }
            }
            return;
        };
        if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
            self.apply_content_blocks(blocks, false, out);
        } else if let Some(delta) = msg.get("delta") {
            if let Some(index) = content_index(msg) {
                self.apply_delta(index, delta, out);
            }
        } else if let Some(delta) = obj.get("delta") {
            if let Some(index) = content_index(obj) {
                self.apply_delta(index, delta, out);
            }
        }
    }

    pub(super) fn end_message(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        self.note_message_timestamp(message_timestamp(obj));
        let Some(msg) = obj.get("message").and_then(Value::as_object) else {
            return;
        };
        if self.message.is_none() {
            self.start_message(obj);
        }
        if self
            .message
            .as_ref()
            .is_some_and(|message| message.tool_result)
        {
            self.reconcile_tool_result(msg, out);
            self.message = None;
            return;
        }
        let suppressed = self
            .message
            .as_ref()
            .is_some_and(|message| message.suppressed);
        if let Some(model) = string_field(msg, "model") {
            facts.model = Some(model.to_owned());
        }
        if string_field(msg, "stopReason") == Some("error") {
            // `errorMessage` carries the native failure text; `rawStopReason` may be absent.
            let detail = string_field(msg, "errorMessage")
                .or_else(|| string_field(msg, "rawStopReason"))
                .unwrap_or("the Harness reported an error");
            let mut event = error_event(detail);
            event.timestamp_ms = self
                .message
                .as_ref()
                .and_then(|message| message.timestamp_ms);
            out.push(event);
        }
        // The final assistant `stopReason` is this turn's terminal evidence; only a recognized
        // terminal value is conclusive, and only `agent_settled` settles the run.
        if self.message.as_ref().map(|message| message.role) == Some(p::MessageRole::Assistant) {
            self.final_stop = string_field(msg, "stopReason").and_then(FinalStop::classify);
        }
        if !suppressed {
            if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
                self.apply_content_blocks(blocks, true, out);
            }
            self.complete_open_blocks(out);
        }
        self.message = None;
    }
}

pub(super) fn timestamp_of(obj: &Map<String, Value>) -> Option<i64> {
    PiParser::native_timestamp_ms(obj)
}

fn message_timestamp(obj: &Map<String, Value>) -> Option<i64> {
    obj.get("message")
        .and_then(Value::as_object)
        .and_then(timestamp_of)
        .or_else(|| timestamp_of(obj))
}

fn message_role(message: Option<&Map<String, Value>>) -> p::MessageRole {
    match message.and_then(|message| string_field(message, "role")) {
        Some("assistant") => p::MessageRole::Assistant,
        Some("system") => p::MessageRole::System,
        _ => p::MessageRole::User,
    }
}

fn message_key(obj: &Map<String, Value>, turn: u64, index: u64) -> String {
    let id = obj
        .get("message")
        .and_then(Value::as_object)
        .and_then(|message| string_field(message, "id"))
        .map(str::to_owned);
    match id {
        Some(id) => format!("pi-message:{id}"),
        None => format!("pi-message:{turn}:{index}"),
    }
}
