use serde_json::{Map, Value};

use myrlet_protocol as p;

use super::super::file_stats::{self, replacement_counts};
use super::super::{
    bounded, command_event, file_change_event, file_read_event, first_string, first_u64,
    input_value, string_field, text_content, tool_call_event, ActivityEvent, ActivityStatus,
    Projected,
};
use super::{PiParser, ToolState};

impl PiParser {
    /// A native `toolResult` message carries the same completion as `tool_execution_end`;
    /// complete only an open tool and never project the message.
    pub(super) fn reconcile_tool_result(
        &mut self,
        msg: &Map<String, Value>,
        out: &mut Vec<Projected>,
    ) {
        let Some(id) =
            string_field(msg, "toolCallId").or_else(|| string_field(msg, "tool_call_id"))
        else {
            return;
        };
        if self.completed_tools.contains(id) {
            return;
        }
        let output = msg.get("content").and_then(text_content);
        let is_error = msg.get("isError").and_then(Value::as_bool);
        let duration = first_u64(msg, &["durationMs", "duration_ms"]);
        if let Some(event) =
            self.tool_event(id, ActivityStatus::Completed, output, is_error, duration)
        {
            self.completed_tools.insert(id.to_owned());
            out.push(Projected::Item(event));
        }
    }

    pub(super) fn tool_start(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
        let (Some(id), Some(name)) = (
            string_field(obj, "toolCallId").or_else(|| string_field(obj, "id")),
            string_field(obj, "toolName").or_else(|| string_field(obj, "name")),
        ) else {
            return;
        };
        let args = obj
            .get("args")
            .or_else(|| obj.get("arguments"))
            .cloned()
            .unwrap_or(Value::Null);
        self.upsert_tool(id, name, &args, ActivityStatus::Running, out);
    }

    pub(super) fn tool_update(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
        let Some(id) = string_field(obj, "toolCallId").or_else(|| string_field(obj, "id")) else {
            return;
        };
        let progress = obj
            .get("partialResult")
            .and_then(|result| result.get("content"))
            .and_then(text_content)
            .or_else(|| obj.get("partialResult").and_then(text_content))
            .or_else(|| first_string(obj, &["progress"]))
            .map(|text| bounded(text, 1024))
            .unwrap_or_else(|| "progress reported".to_owned());
        if let Some(state) = self.tools.get_mut(id) {
            set_progress(state, progress);
        }
        if let Some(event) = self.tool_event(id, ActivityStatus::Running, None, None, None) {
            out.push(Projected::Item(event));
        }
    }

    pub(super) fn tool_end(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
        let Some(id) = string_field(obj, "toolCallId").or_else(|| string_field(obj, "id")) else {
            return;
        };
        // A completion-only observation still renders its specialized kind when the source
        // supplies the tool name and arguments.
        if !self.tools.contains_key(id) {
            if let Some(name) = string_field(obj, "toolName").or_else(|| string_field(obj, "name"))
            {
                let args = obj
                    .get("args")
                    .or_else(|| obj.get("arguments"))
                    .cloned()
                    .unwrap_or(Value::Null);
                self.tools.insert(id.to_owned(), tool_state(name, &args));
            }
        }
        let is_error = obj.get("isError").and_then(Value::as_bool);
        let duration = first_u64(obj, &["durationMs", "duration_ms"]);
        let output = obj
            .get("result")
            .and_then(|result| result.get("content"))
            .and_then(text_content)
            .or_else(|| obj.get("result").and_then(text_content));
        if let Some(event) =
            self.tool_event(id, ActivityStatus::Completed, output, is_error, duration)
        {
            self.completed_tools.insert(id.to_owned());
            out.push(Projected::Item(event));
        }
    }

    /// Ensure a tool state exists and emit its current item.
    pub(super) fn upsert_tool(
        &mut self,
        id: &str,
        name: &str,
        args: &Value,
        status: ActivityStatus,
        out: &mut Vec<Projected>,
    ) {
        if !self.tools.contains_key(id) {
            self.tools.insert(id.to_owned(), tool_state(name, args));
        }
        if let Some(event) = self.tool_event(id, status, None, None, None) {
            out.push(Projected::Item(event));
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
    ) -> Option<ActivityEvent> {
        let key = Some(format!("pi-tool:{id}"));
        let source = Some(id.to_owned());
        let state = self.tools.get(id);
        let mut event = match state {
            Some(ToolState::Command {
                command, progress, ..
            }) => {
                let mut event = command_event(
                    key,
                    command.clone(),
                    status,
                    output,
                    is_error,
                    None,
                    duration,
                );
                if let p::ActivityData::Command(data) = &mut event.data {
                    data.progress = progress.clone();
                }
                event
            }
            Some(ToolState::FileRead {
                path,
                start_line,
                line_limit,
                progress,
            }) => file_read_event(
                key,
                p::FileReadData {
                    status,
                    duration_ms: duration,
                    is_error,
                    progress: progress.clone(),
                    path: path.clone(),
                    start_line: *start_line,
                    line_limit: *line_limit,
                },
            ),
            Some(ToolState::FileChange {
                path,
                action,
                edits,
                content,
                progress,
            }) => {
                let counts = if is_error == Some(true) || status != ActivityStatus::Completed {
                    None
                } else {
                    file_counts(*action, edits, content.as_deref())
                };
                file_change_event(
                    key,
                    p::FileChangeData {
                        status,
                        duration_ms: duration,
                        is_error,
                        progress: progress.clone(),
                        files: vec![file_stats::file_change(path.clone(), *action, None, counts)],
                    },
                )
            }
            Some(ToolState::Generic {
                name,
                input,
                progress,
            }) => tool_call_event(
                key,
                p::ToolCallData {
                    status,
                    duration_ms: duration,
                    is_error,
                    progress: progress.clone(),
                    name: name.clone(),
                    input: input.clone(),
                    output,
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
                        input: None,
                        output,
                    },
                )
            }
        };
        event.source_type = Some("tool_execution".to_owned());
        event.source_id = source;
        Some(event)
    }

    /// Read a turn/agent snapshot only to reconcile already-open tools; never append its
    /// message history a second time.
    pub(super) fn reconcile_snapshot(
        &mut self,
        obj: &Map<String, Value>,
        out: &mut Vec<Projected>,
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
                let output = block.get("content").and_then(text_content);
                let is_error = block.get("isError").and_then(Value::as_bool);
                if let Some(event) =
                    self.tool_event(id, ActivityStatus::Completed, output, is_error, None)
                {
                    self.completed_tools.insert(id.to_owned());
                    out.push(Projected::Item(event));
                }
            }
        }
    }
}

fn tool_state(name: &str, args: &Value) -> ToolState {
    match name.to_ascii_lowercase().as_str() {
        "bash" | "shell" => ToolState::Command {
            command: args
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            progress: None,
        },
        "read" => ToolState::FileRead {
            path: args
                .get("path")
                .or_else(|| args.get("file_path"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            start_line: args
                .get("offset")
                .or_else(|| args.get("startLine"))
                .and_then(Value::as_u64),
            line_limit: args
                .get("limit")
                .or_else(|| args.get("lineLimit"))
                .and_then(Value::as_u64),
            progress: None,
        },
        "edit" | "multiedit" | "write" => {
            let path = args
                .get("path")
                .or_else(|| args.get("file_path"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            let (action, edits, content) = classify_edit(name, args);
            ToolState::FileChange {
                path,
                action,
                edits,
                content,
                progress: None,
            }
        }
        _ => ToolState::Generic {
            name: name.to_owned(),
            input: input_value(Some(args)),
            progress: None,
        },
    }
}

fn classify_edit(
    name: &str,
    args: &Value,
) -> (p::FileAction, Vec<(String, String)>, Option<String>) {
    if name.eq_ignore_ascii_case("write") {
        return (
            p::FileAction::Create,
            Vec::new(),
            args.get("content")
                .and_then(Value::as_str)
                .map(str::to_owned),
        );
    }
    let mut edits = Vec::new();
    if let Some(array) = args.get("edits").and_then(Value::as_array) {
        for edit in array {
            let Some(edit) = edit.as_object() else {
                continue;
            };
            let old = first_string(edit, &["oldText", "old_string"]).unwrap_or_default();
            let new = first_string(edit, &["newText", "new_string"]).unwrap_or_default();
            edits.push((old, new));
        }
    } else if let Some(args) = args.as_object() {
        if let (Some(old), Some(new)) = (
            first_string(args, &["oldText", "old_string"]),
            first_string(args, &["newText", "new_string"]),
        ) {
            edits.push((old, new));
        }
    }
    (p::FileAction::Modify, edits, None)
}

fn file_counts(
    action: p::FileAction,
    edits: &[(String, String)],
    content: Option<&str>,
) -> Option<(u64, u64)> {
    if let Some(content) = content {
        return match action {
            p::FileAction::Create => file_stats::creation_counts(content),
            p::FileAction::Delete => file_stats::deletion_counts(content),
            _ => None,
        };
    }
    if edits.is_empty() {
        return None;
    }
    let mut added = 0;
    let mut deleted = 0;
    for (old, new) in edits {
        let (more_added, more_deleted) = replacement_counts(old, new);
        added += more_added;
        deleted += more_deleted;
    }
    Some((added, deleted))
}

fn set_progress(state: &mut ToolState, progress: String) {
    match state {
        ToolState::Command { progress: p, .. }
        | ToolState::FileRead { progress: p, .. }
        | ToolState::FileChange { progress: p, .. }
        | ToolState::Generic { progress: p, .. } => *p = Some(progress),
    }
}
