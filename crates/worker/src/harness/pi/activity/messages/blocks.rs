//! Projection of Pi content blocks (text, thinking summaries, tool calls, unknown blocks).

use serde_json::{Map, Value};

use protocol as p;

use super::super::{BlockState, PiParser};
use super::text::{emit_text_block, has_display_text, should_emit_snapshot};
use super::{content_index, MAX_CONTENT_BLOCKS};
use crate::activity::{
    first_string, first_u64, reasoning_event, record_unknown, string_field, ActivityEvent,
    ActivityStatus,
};

impl PiParser {
    /// Apply the bounded prefix of a native `message.content` snapshot.
    pub(super) fn apply_content_blocks(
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
    pub(super) fn apply_assistant_event(
        &mut self,
        event: &Map<String, Value>,
        out: &mut Vec<ActivityEvent>,
    ) {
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
                    let before = current.len();
                    if has_display_text(&incoming) {
                        current.clear();
                        current.push_str(&incoming);
                    }
                    *completed = *completed || final_block;
                    // A full content snapshot is authoritative, but repeated streaming
                    // snapshots of the same block must not clone the whole text each time;
                    // emit when it is closed or crosses a snapshot threshold step.
                    let emit = *completed || should_emit_snapshot(before, current.len());
                    (emit.then(|| current.clone()), *completed)
                };
                let Some(text) = text.filter(|text| has_display_text(text)) else {
                    return;
                };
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
                // A late snapshot or duplicate `toolcall_end` must not downgrade a tool that
                // already reached its terminal state; `upsert_tool` skips completed IDs.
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
}
