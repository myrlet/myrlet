//! Claude `assistant` and `user` message records and their content blocks.

use serde_json::{Map, Value};

use protocol as p;

use crate::activity::{
    first_string, first_u64, message_event, reasoning_event, string_field, ActivityEvent,
    ActivityStatus,
};

use super::{attach_parent, content_blocks, source_bool, tag, ClaudeParser};

impl ClaudeParser {
    pub(super) fn push_assistant(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let uuid = string_field(obj, "uuid").map(str::to_owned);
        let Some(blocks) = content_blocks(obj) else {
            return;
        };
        for (index, block) in blocks.iter().enumerate() {
            let Some(block) = block.as_object() else {
                continue;
            };
            let block_type = string_field(block, "type").unwrap_or("unknown");
            let key = uuid.as_ref().map(|uuid| format!("blk:{uuid}:{index}"));
            match block_type {
                "text" => {
                    if let Some(text) = string_field(block, "text") {
                        if !text.is_empty() {
                            let mut event =
                                message_event(key, p::MessageRole::Assistant, text.to_owned());
                            event.timestamp_ms = timestamp;
                            tag(&mut event, "assistant", Some("text"), None);
                            attach_parent(&mut event, parent);
                            out.push(event);
                        }
                    }
                }
                "thinking" => {
                    // A non-redacted `thinking` string is genuine emitted reasoning text. Keep it
                    // distinct from the provider's optional display summary, and never read the
                    // opaque signature.
                    let text = string_field(block, "thinking")
                        .filter(|text| !text.trim().is_empty())
                        .map(str::to_owned);
                    let display =
                        first_string(block, &["displaySummary", "display_summary", "summary"])
                            .filter(|text| !text.trim().is_empty())
                            .map(|text| crate::activity::bounded(text, 4096));
                    if text.is_none() && display.is_none() {
                        continue;
                    }
                    let duration = first_u64(block, &["durationMs", "duration_ms"]);
                    let estimated = first_u64(block, &["estimatedTokens", "estimated_tokens"]);
                    let mut event = reasoning_event(
                        key,
                        p::ReasoningData {
                            status: ActivityStatus::Completed,
                            text,
                            display_summary: display,
                            duration_ms: duration,
                            estimated_tokens: estimated,
                        },
                    );
                    event.timestamp_ms = timestamp;
                    tag(&mut event, "assistant", Some("thinking"), None);
                    attach_parent(&mut event, parent);
                    out.push(event);
                }
                // The encrypted block and its signature are hidden payloads, never Activity.
                "redacted_thinking" => {}
                "tool_use" => {
                    let (Some(id), Some(name)) =
                        (string_field(block, "id"), string_field(block, "name"))
                    else {
                        continue;
                    };
                    out.push(self.start_tool(id, name, block.get("input"), parent, timestamp));
                }
                other => {
                    self.unknown_event("assistant", Some(other), parent, timestamp, out);
                }
            }
        }
    }

    pub(super) fn push_user(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let uuid = string_field(obj, "uuid").map(str::to_owned);
        // `--replay-user-messages` echoes each user message the Worker sent. The first is the
        // startup prompt (not an Activity item); every later one is genuine input.
        let replayed_prompt = if obj.get("isReplay").and_then(Value::as_bool) == Some(true) {
            self.replayed_user_messages += 1;
            self.replayed_user_messages == 1
        } else {
            false
        };
        let Some(blocks) = content_blocks(obj) else {
            return;
        };
        for (index, block) in blocks.iter().enumerate() {
            let Some(block) = block.as_object() else {
                continue;
            };
            match string_field(block, "type") {
                Some("tool_result") => {
                    self.finish_tool(block, parent, timestamp, out);
                }
                Some("text") => {
                    let Some(text) = string_field(block, "text") else {
                        continue;
                    };
                    if text.is_empty() || replayed_prompt {
                        continue;
                    }
                    let key = uuid.as_ref().map(|uuid| format!("ublk:{uuid}:{index}"));
                    let mut event = message_event(key, p::MessageRole::User, text.to_owned());
                    event.timestamp_ms = timestamp;
                    if let p::ActivityData::Message(data) = &mut event.data {
                        data.is_synthetic = source_bool(block, obj, "isSynthetic", "is_synthetic");
                    }
                    tag(&mut event, "user", Some("text"), None);
                    attach_parent(&mut event, parent);
                    out.push(event);
                }
                Some(other) => {
                    self.unknown_event("user", Some(other), parent, timestamp, out);
                }
                None => {}
            }
        }
    }
}
