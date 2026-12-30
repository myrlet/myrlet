use serde_json::{Map, Value};

use protocol as p;

use super::{PiParser, ToolState};
use crate::activity::{
    bounded, category, first_string, first_u64, input_value, string_field, text_content,
    tool_call_event, ActivityEvent, ActivityStatus,
};

impl PiParser {
    /// A native `toolResult` message carries the same completion as `tool_execution_end`;
    /// complete only an open tool and never project the message.
    pub(super) fn reconcile_tool_result(
        &mut self,
        msg: &Map<String, Value>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(id) =
            string_field(msg, "toolCallId").or_else(|| string_field(msg, "tool_call_id"))
        else {
            return;
        };
        if self.completed_tools.contains(id) {
            return;
        }
        if !self.tools.contains_key(id) && self.completed_tools.at_capacity() {
            return;
        }
        let output = msg.get("content").and_then(text_content);
        let is_error = msg.get("isError").and_then(Value::as_bool);
        let duration = first_u64(msg, &["durationMs", "duration_ms"]);
        let timestamp = super::messages::timestamp_of(msg);
        if let Some(event) = self.tool_event(
            id,
            ActivityStatus::Completed,
            output,
            is_error,
            duration,
            timestamp,
        ) {
            self.tools.remove(id);
            self.completed_tools.remember(id.to_owned());
            out.push(event);
        }
    }

    pub(super) fn tool_start(&mut self, obj: &Map<String, Value>, out: &mut Vec<ActivityEvent>) {
        let (Some(id), Some(name)) = (
            string_field(obj, "toolCallId").or_else(|| string_field(obj, "id")),
            string_field(obj, "toolName").or_else(|| string_field(obj, "name")),
        ) else {
            return;
        };
        if self.completed_tools.contains(id) {
            return;
        }
        let args = obj
            .get("args")
            .or_else(|| obj.get("arguments"))
            .cloned()
            .unwrap_or(Value::Null);
        let timestamp = super::messages::timestamp_of(obj);
        self.upsert_tool(id, name, &args, ActivityStatus::Running, timestamp, out);
        if let Some(state) = self.tools.get_mut(id) {
            if state.started_ms.is_none() {
                state.started_ms = timestamp;
            }
        }
    }

    pub(super) fn tool_update(&mut self, obj: &Map<String, Value>, out: &mut Vec<ActivityEvent>) {
        let Some(id) = string_field(obj, "toolCallId").or_else(|| string_field(obj, "id")) else {
            return;
        };
        if self.completed_tools.contains(id) {
            return;
        }
        let progress = obj
            .get("partialResult")
            .and_then(|result| result.get("content"))
            .and_then(text_content)
            .or_else(|| obj.get("partialResult").and_then(text_content))
            .or_else(|| first_string(obj, &["progress"]))
            .map(|text| bounded(text, 1024))
            .unwrap_or_else(|| "progress reported".to_owned());
        let timestamp = super::messages::timestamp_of(obj);
        if let Some(state) = self.tools.get_mut(id) {
            state.progress = Some(progress);
            if state.timestamp_ms.is_none() {
                state.timestamp_ms = timestamp;
            }
        }
        if let Some(event) =
            self.tool_event(id, ActivityStatus::Running, None, None, None, timestamp)
        {
            out.push(event);
        }
    }

    pub(super) fn tool_end(&mut self, obj: &Map<String, Value>, out: &mut Vec<ActivityEvent>) {
        let Some(id) = string_field(obj, "toolCallId").or_else(|| string_field(obj, "id")) else {
            return;
        };
        if self.completed_tools.contains(id) {
            return;
        }
        if !self.tools.contains_key(id) && self.completed_tools.at_capacity() {
            return;
        }
        // A completion-only observation still renders its specialized kind when the source
        // supplies the tool name and arguments.
        let timestamp = super::messages::timestamp_of(obj);
        if !self.tools.contains_key(id) {
            if let Some(name) = string_field(obj, "toolName").or_else(|| string_field(obj, "name"))
            {
                let args = obj
                    .get("args")
                    .or_else(|| obj.get("arguments"))
                    .cloned()
                    .unwrap_or(Value::Null);
                self.tools
                    .insert(id.to_owned(), tool_state(name, &args, timestamp));
            }
        }
        let is_error = obj.get("isError").and_then(Value::as_bool);
        let duration = first_u64(obj, &["durationMs", "duration_ms"]);
        let output = obj
            .get("result")
            .and_then(|result| result.get("content"))
            .and_then(text_content)
            .or_else(|| obj.get("result").and_then(text_content));
        if let Some(event) = self.tool_event(
            id,
            ActivityStatus::Completed,
            output,
            is_error,
            duration,
            timestamp,
        ) {
            self.tools.remove(id);
            self.completed_tools.remember(id.to_owned());
            out.push(event);
        }
    }

    /// Ensure a tool state exists and emit its current item. A tool that already reached a
    /// terminal state is never reopened or downgraded by a late snapshot or duplicate event.
    pub(super) fn upsert_tool(
        &mut self,
        id: &str,
        name: &str,
        args: &Value,
        status: ActivityStatus,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if self.completed_tools.contains(id) {
            return;
        }
        if !self.tools.contains_key(id) {
            self.tools
                .insert(id.to_owned(), tool_state(name, args, timestamp));
        } else if let Some(state) = self.tools.get_mut(id) {
            if state.timestamp_ms.is_none() {
                state.timestamp_ms = timestamp;
            }
        }
        if let Some(event) = self.tool_event(id, status, None, None, None, timestamp) {
            out.push(event);
        }
    }

    /// Rebuild one tool item from its retained state, or from the completion fields.
    fn tool_event(
        &self,
        id: &str,
        status: ActivityStatus,
        output: Option<String>,
        is_error: Option<bool>,
        duration: Option<u64>,
        timestamp: Option<i64>,
    ) -> Option<ActivityEvent> {
        let key = Some(format!("pi-tool:{id}"));
        let source = Some(id.to_owned());
        let state = self.tools.get(id);
        let retained_timestamp = state.and_then(|state| state.timestamp_ms);
        let started_ms = state.and_then(|state| state.started_ms);
        let duration = duration.or_else(|| {
            (status == ActivityStatus::Completed)
                .then(|| crate::activity::elapsed_ms(started_ms, timestamp))
                .flatten()
        });
        let mut event = match state {
            Some(ToolState {
                name,
                input,
                progress,
                timestamp_ms: _,
                started_ms: _,
            }) => tool_call_event(
                key,
                p::ToolCallData {
                    status,
                    duration_ms: duration,
                    is_error,
                    progress: progress.clone(),
                    name: name.clone(),
                    category: Some(category::from_name(name)),
                    input: input.clone(),
                    output,
                    truncated: None,
                    original_bytes: None,
                },
            ),
            None => {
                if status != ActivityStatus::Completed {
                    return None;
                }
                // An orphan completion is still visible; its kind cannot be proven.
                tool_call_event(
                    key,
                    p::ToolCallData {
                        status,
                        duration_ms: duration,
                        is_error,
                        progress: None,
                        name: "unknown".to_owned(),
                        category: Some(category::from_name("unknown")),
                        input: None,
                        output,
                        truncated: None,
                        original_bytes: None,
                    },
                )
            }
        };
        event.timestamp_ms = retained_timestamp.or(timestamp);
        event.source_type = Some("tool_execution".to_owned());
        event.source_id = source;
        Some(event)
    }

    /// Read a turn/agent snapshot only to reconcile already-open tools; never append its
    /// message history a second time.
    pub(super) fn reconcile_snapshot(
        &mut self,
        obj: &Map<String, Value>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(messages) = obj.get("messages").and_then(Value::as_array) else {
            return;
        };
        for message in messages {
            let Some(message) = message.as_object() else {
                continue;
            };
            if matches!(
                string_field(message, "role"),
                Some("toolResult") | Some("tool_result")
            ) {
                self.reconcile_tool_result(message, out);
            }
            let Some(blocks) = message.get("content").and_then(Value::as_array) else {
                continue;
            };
            for block in blocks {
                let Some(block) = block.as_object() else {
                    continue;
                };
                let kind = string_field(block, "type").unwrap_or("");
                if kind != "toolResult" && kind != "tool_result" {
                    continue;
                }
                let Some(id) =
                    string_field(block, "toolCallId").or_else(|| string_field(block, "id"))
                else {
                    continue;
                };
                if self.completed_tools.contains(id) {
                    continue;
                }
                if !self.tools.contains_key(id) && self.completed_tools.at_capacity() {
                    continue;
                }
                let output = block.get("content").and_then(text_content);
                let is_error = block.get("isError").and_then(Value::as_bool);
                let timestamp = super::messages::timestamp_of(message);
                if let Some(event) = self.tool_event(
                    id,
                    ActivityStatus::Completed,
                    output,
                    is_error,
                    None,
                    timestamp,
                ) {
                    self.tools.remove(id);
                    self.completed_tools.remember(id.to_owned());
                    out.push(event);
                }
            }
        }
    }
}

fn tool_state(name: &str, args: &Value, timestamp_ms: Option<i64>) -> ToolState {
    ToolState {
        name: name.into(),
        input: input_value(Some(args)),
        progress: None,
        timestamp_ms,
        started_ms: None,
    }
}
