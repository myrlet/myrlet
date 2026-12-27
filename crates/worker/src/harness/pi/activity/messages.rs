use serde_json::{Map, Value};

use protocol as p;

use super::{BlockState, FinalStop, MessageState, PiParser};
use crate::activity::{
    bounded, error_event, first_string, first_u64, message_event, reasoning_event, record_unknown,
    string_field, ActivityEvent, ActivityStatus, RunFacts,
};

/// Maximum native content blocks retained for one message. Pi `contentIndex` values are dense
/// positions in the native content array; a larger or non-integer index is malformed and must
/// not grow the block vector.
const MAX_CONTENT_BLOCKS: usize = 1024;

/// Validate a native `contentIndex` before it can index or grow the block vector. An absent
/// index means the default first block; an invalid or out-of-range index is logged and ignored.
fn content_index(obj: &Map<String, Value>) -> Option<usize> {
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
        let role = message_role(message);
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

    /// Apply the bounded prefix of a native `message.content` snapshot.
    fn apply_content_blocks(
        &mut self,
        blocks: &[Value],
        final_block: bool,
        out: &mut Vec<ActivityEvent>,
    ) {
        if blocks.len() > MAX_CONTENT_BLOCKS {
            tracing::warn!(
                blocks = blocks.len(),
                limit = MAX_CONTENT_BLOCKS,
                "ignoring Pi message content blocks past the bound"
            );
        }
        for (index, block) in blocks.iter().take(MAX_CONTENT_BLOCKS).enumerate() {
            if let Some(block) = block.as_object() {
                self.apply_block(index, block, final_block, out);
            }
        }
    }

    /// The native RPC `assistantMessageEvent`: text/thinking/tool-call start, delta and end.
    fn apply_assistant_event(&mut self, event: &Map<String, Value>, out: &mut Vec<ActivityEvent>) {
        let Some(index) = content_index(event) else {
            return;
        };
        match string_field(event, "type") {
            Some("text_delta") => {
                if let Some(delta) = string_field(event, "delta") {
                    self.apply_delta(index, &Value::String(delta.to_owned()), out);
                }
            }
            Some("text_start") => {
                self.ensure_text_block(index);
            }
            Some("text_end") => {
                if let Some(text) = string_field(event, "content") {
                    self.replace_text_block(index, text, out);
                }
            }
            Some("thinking_start") | Some("thinking_delta") | Some("thinking_end") => {
                // Verbatim reasoning stays in the archive; a reasoning Activity item is
                // emitted only when a non-empty provider summary is present.
                self.ensure_thinking_block(index);
            }
            Some("toolcall_end") => {
                if let Some(call) = event.get("toolCall").and_then(Value::as_object) {
                    self.apply_block(index, call, true, out);
                }
            }
            Some("toolcall_start") | Some("toolcall_delta") => {}
            // The message lifecycle wrappers carry nothing beyond `message_end`, which holds
            // the final content and stop reason; folding them keeps the block counted once.
            Some("start") | Some("done") | Some("error") => {}
            Some(other) => self.unknown_type("message_update", Some(other), out),
            None => {}
        }
    }

    fn ensure_text_block(&mut self, index: usize) {
        let Some(message) = self.message.as_mut() else {
            return;
        };
        if message.block_slot(index).is_none() {
            return;
        }
        if matches!(message.blocks[index], BlockState::Other) {
            message.blocks[index] = BlockState::Text {
                text: String::new(),
                completed: false,
            };
        }
    }

    fn ensure_thinking_block(&mut self, index: usize) {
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
        if message.block_slot(index).is_none() {
            return;
        }
        if matches!(message.blocks[index], BlockState::Other) {
            message.blocks[index] = BlockState::Thinking {
                display: None,
                duration_ms: None,
                completed: false,
            };
        }
    }

    fn replace_text_block(&mut self, index: usize, text: &str, out: &mut Vec<ActivityEvent>) {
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
            if message.block_slot(index).is_none() {
                return;
            }
            if !matches!(message.blocks[index], BlockState::Text { .. }) {
                message.blocks[index] = BlockState::Text {
                    text: String::new(),
                    completed: false,
                };
            }
            let BlockState::Text {
                text: current,
                completed,
            } = &mut message.blocks[index]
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

    fn apply_delta(&mut self, index: usize, delta: &Value, out: &mut Vec<ActivityEvent>) {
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
            if message.block_slot(index).is_none() {
                return;
            }
            match &mut message.blocks[index] {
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
                        message.blocks[index] = BlockState::Thinking {
                            display: None,
                            duration_ms: None,
                            completed: false,
                        };
                    } else if role == p::MessageRole::Assistant {
                        message.blocks[index] = BlockState::Text {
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

    fn apply_block(
        &mut self,
        index: usize,
        block: &Map<String, Value>,
        final_block: bool,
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
        {
            let message = self.message.as_mut().expect("message");
            if message.block_slot(index).is_none() {
                return;
            }
        }
        match string_field(block, "type").unwrap_or("unknown") {
            // A tool-result message is reconciled as its tool, and the echoed startup prompt
            // is excluded; neither projects message text.
            "text" if suppressed || tool_result => {}
            "thinking" if suppressed || tool_result => {}
            "text" => {
                let incoming = string_field(block, "text").unwrap_or_default().to_owned();
                let key = format!("pi-msg:{msg_key}:{index}");
                let (text, completed) = {
                    let message = self.message.as_mut().expect("message");
                    if !matches!(message.blocks[index], BlockState::Text { .. }) {
                        message.blocks[index] = BlockState::Text {
                            text: String::new(),
                            completed: false,
                        };
                    }
                    let BlockState::Text {
                        text: current,
                        completed,
                    } = &mut message.blocks[index]
                    else {
                        unreachable!();
                    };
                    if has_display_text(&incoming) {
                        current.clear();
                        current.push_str(&incoming);
                    }
                    *completed = *completed || final_block;
                    (current.clone(), *completed)
                };
                if !has_display_text(&text) {
                    return;
                }
                let status = if completed {
                    ActivityStatus::Completed
                } else {
                    ActivityStatus::Running
                };
                emit_text_block(key, role, text, status, timestamp_ms, out);
            }
            "thinking" => {
                if role != p::MessageRole::Assistant {
                    return;
                }
                let incoming_display =
                    first_string(block, &["summary", "displaySummary", "display_summary"])
                        .filter(|text| !text.trim().is_empty());
                let incoming_duration = first_u64(block, &["durationMs", "duration_ms"]);
                let key = format!("pi-think:{msg_key}:{index}");
                let (completed, display, duration) = {
                    let message = self.message.as_mut().expect("message");
                    if !matches!(message.blocks[index], BlockState::Thinking { .. }) {
                        message.blocks[index] = BlockState::Thinking {
                            display: None,
                            duration_ms: None,
                            completed: false,
                        };
                    }
                    if let BlockState::Thinking {
                        display: current_display,
                        duration_ms,
                        completed,
                    } = &mut message.blocks[index]
                    {
                        if let Some(display) = incoming_display {
                            *current_display = Some(display);
                        }
                        if let Some(duration) = incoming_duration {
                            *duration_ms = Some(duration);
                        }
                        *completed = *completed || final_block;
                        (*completed, current_display.clone(), *duration_ms)
                    } else {
                        (false, None, None)
                    }
                };
                let Some(display) = display.filter(|text| !text.trim().is_empty()) else {
                    return;
                };
                let status = if completed {
                    ActivityStatus::Completed
                } else {
                    ActivityStatus::Running
                };
                let mut event = reasoning_event(
                    Some(key),
                    p::ReasoningData {
                        status,
                        text: None,
                        display_summary: Some(display),
                        duration_ms: duration,
                        estimated_tokens: None,
                    },
                );
                event.timestamp_ms = timestamp_ms;
                out.push(event);
            }
            "toolCall" => {
                let (Some(id), Some(name)) = (
                    string_field(block, "id").or_else(|| string_field(block, "toolCallId")),
                    string_field(block, "name").or_else(|| string_field(block, "toolName")),
                ) else {
                    return;
                };
                let args = block.get("arguments").cloned().unwrap_or(Value::Null);
                {
                    let message = self.message.as_mut().expect("message");
                    message.blocks[index] = BlockState::ToolCall;
                }
                self.upsert_tool(id, name, &args, ActivityStatus::Running, timestamp_ms, out);
            }
            other => {
                let key = format!("pi-unk:{msg_key}:{index}:{other}");
                let mut event = record_unknown(&mut self.unknown, key, "message", Some(other));
                event.timestamp_ms = timestamp_ms;
                out.push(event);
            }
        }
    }

    pub(super) fn end_message(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        if self.message.is_none() {
            self.start_message(obj);
        }
        self.note_message_timestamp(message_timestamp(obj));
        let Some(msg) = obj.get("message").and_then(Value::as_object) else {
            return;
        };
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

    /// A final message snapshot without a block for an already streamed text or thinking
    /// block still ends that block; keep its observed display text and close it instead of
    /// leaving it running.
    fn complete_open_blocks(&mut self, out: &mut Vec<ActivityEvent>) {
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
        enum Completion {
            Text {
                index: usize,
                text: String,
            },
            Thinking {
                index: usize,
                display: String,
                duration_ms: Option<u64>,
            },
        }
        let mut completions = Vec::new();
        {
            let Some(message) = self.message.as_mut() else {
                return;
            };
            for (index, block) in message.blocks.iter_mut().enumerate() {
                match block {
                    BlockState::Text { text, completed } => {
                        if !*completed && has_display_text(text) {
                            *completed = true;
                            completions.push(Completion::Text {
                                index,
                                text: text.clone(),
                            });
                        }
                    }
                    BlockState::Thinking {
                        display,
                        duration_ms,
                        completed,
                    } => {
                        if !*completed {
                            *completed = true;
                            if let Some(display) =
                                display.as_ref().filter(|text| !text.trim().is_empty())
                            {
                                completions.push(Completion::Thinking {
                                    index,
                                    display: display.clone(),
                                    duration_ms: *duration_ms,
                                });
                            }
                        }
                    }
                    BlockState::ToolCall | BlockState::Other => {}
                }
            }
        }
        for completion in completions {
            match completion {
                Completion::Text { index, text } => {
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
                Completion::Thinking {
                    index,
                    display,
                    duration_ms,
                } => {
                    let key = format!("pi-think:{msg_key}:{index}");
                    let mut event = reasoning_event(
                        Some(key),
                        p::ReasoningData {
                            status: ActivityStatus::Completed,
                            text: None,
                            display_summary: Some(display),
                            duration_ms,
                            estimated_tokens: None,
                        },
                    );
                    event.timestamp_ms = timestamp_ms;
                    out.push(event);
                }
            }
        }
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

fn has_display_text(text: &str) -> bool {
    !text.trim().is_empty()
}

fn emit_text_block(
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
