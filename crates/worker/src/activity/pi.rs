//! Pi `-p --mode json` events.
//!
//! Session, agent and turn boundaries become `lifecycle` items. Assistant text, thinking and
//! tool-call blocks are folded from `message_start`/`message_update`/`message_end`; a final
//! snapshot supersedes accumulated deltas and only one row per logical block is kept.
//! `tool_execution_start/update/end` correlate by `toolCallId` and reconcile the assistant
//! message's tool block, so the same invocation never becomes two rows. Streaming deltas never
//! create a row per token. Turn/agent snapshots are read for reconciliation only and never
//! append the same history twice.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use myrlet_protocol as p;

use super::file_stats::{self, replacement_counts};
use super::{
    bounded, command_event, error_event, file_change_event, file_read_event, first_string,
    first_u64, input_value, lifecycle_event, message_event, reasoning_event, string_field,
    text_content, tool_call_event, u64_field, ActivityEvent, ActivityStatus, Projected, RunFacts,
    Usage,
};

#[derive(Default)]
pub(crate) struct PiParser {
    message: Option<MessageState>,
    tools: HashMap<String, ToolState>,
    /// Tool keys already completed, so a later snapshot cannot downgrade them to running.
    completed_tools: HashSet<String>,
    unknown: HashMap<String, u64>,
    turn_index: u64,
    message_index: u64,
    session_started: bool,
    usage: Usage,
    counted_messages: HashSet<String>,
    last_text: Option<String>,
}

struct MessageState {
    key: String,
    role: p::MessageRole,
    blocks: Vec<BlockState>,
}

enum BlockState {
    Text {
        text: String,
    },
    Thinking {
        display: Option<String>,
        duration_ms: Option<u64>,
    },
    ToolCall,
    Other,
}

#[derive(Clone)]
enum ToolState {
    Command {
        command: String,
        progress: Option<String>,
    },
    FileRead {
        path: Option<String>,
        start_line: Option<u64>,
        line_limit: Option<u64>,
        progress: Option<String>,
    },
    FileChange {
        path: String,
        action: p::FileAction,
        edits: Vec<(String, String)>,
        content: Option<String>,
        progress: Option<String>,
    },
    Generic {
        name: String,
        input: Option<Value>,
        progress: Option<String>,
    },
}

impl PiParser {
    pub(crate) fn push(&mut self, value: &Value, facts: &mut RunFacts, out: &mut Vec<Projected>) {
        let Some(obj) = value.as_object() else {
            return;
        };
        match string_field(obj, "type") {
            Some("session") => {
                if let Some(id) = string_field(obj, "id") {
                    facts.session_id = Some(id.to_owned());
                }
                if !self.session_started {
                    self.session_started = true;
                    out.push(Projected::Item(lifecycle_event(
                        p::LifecycleScope::Session,
                        p::LifecyclePhase::Start,
                    )));
                }
            }
            Some("agent_start") => out.push(Projected::Item(lifecycle_event(
                p::LifecycleScope::Agent,
                p::LifecyclePhase::Start,
            ))),
            Some("agent_end") => {
                self.reconcile_snapshot(obj, out);
                out.push(Projected::Item(lifecycle_event(
                    p::LifecycleScope::Agent,
                    p::LifecyclePhase::End,
                )));
            }
            Some("agent_settled") => {
                let mut event =
                    lifecycle_event(p::LifecycleScope::Agent, p::LifecyclePhase::Settled);
                if let p::ActivityData::Lifecycle(data) = &mut event.data {
                    data.aborted = obj.get("aborted").and_then(Value::as_bool);
                }
                out.push(Projected::Item(event));
            }
            Some("turn_start") => {
                self.turn_index += 1;
                self.message = None;
                out.push(Projected::Item(lifecycle_event(
                    p::LifecycleScope::Turn,
                    p::LifecyclePhase::Start,
                )));
            }
            Some("turn_end") => {
                self.reconcile_snapshot(obj, out);
                out.push(Projected::Item(lifecycle_event(
                    p::LifecycleScope::Turn,
                    p::LifecyclePhase::End,
                )));
            }
            Some("message_start") => self.start_message(obj),
            Some("message_update") => self.update_message(obj, out),
            Some("message_end") => self.end_message(obj, facts, out),
            Some("tool_execution_start") => self.tool_start(obj, out),
            Some("tool_execution_update") => self.tool_update(obj, out),
            Some("tool_execution_end") => self.tool_end(obj, out),
            Some(other) => self.unknown_type(other, string_field(obj, "subtype"), out),
            None => {}
        }
    }

    fn start_message(&mut self, obj: &Map<String, Value>) {
        let role = message_role(obj.get("message").and_then(Value::as_object));
        self.message_index += 1;
        let key = message_key(obj, self.turn_index, self.message_index);
        self.message = Some(MessageState {
            key,
            role,
            blocks: Vec::new(),
        });
    }

    fn update_message(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
        if self.message.is_none() {
            self.start_message(obj);
        }
        let Some(msg) = obj.get("message").and_then(Value::as_object) else {
            if let Some(delta) = obj.get("delta") {
                self.apply_delta(None, delta, out);
            }
            return;
        };
        if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
            for (index, block) in blocks.iter().enumerate() {
                if let Some(block) = block.as_object() {
                    self.apply_block(index, block, false, out);
                }
            }
        } else if let Some(delta) = msg.get("delta") {
            self.apply_delta(msg.get("contentIndex").and_then(Value::as_u64), delta, out);
        } else if let Some(delta) = obj.get("delta") {
            self.apply_delta(obj.get("contentIndex").and_then(Value::as_u64), delta, out);
        }
    }

    fn apply_delta(&mut self, index: Option<u64>, delta: &Value, out: &mut Vec<Projected>) {
        let Some((msg_key, role)) = self
            .message
            .as_ref()
            .map(|message| (message.key.clone(), message.role))
        else {
            return;
        };
        let index = index.unwrap_or(0) as usize;
        let (kind, text) = match delta {
            Value::String(text) => (None, text.clone()),
            Value::Object(obj) => (
                string_field(obj, "type").map(str::to_owned),
                first_string(obj, &["text", "thinking", "delta"]).unwrap_or_default(),
            ),
            _ => return,
        };
        let key = format!("pi-msg:{msg_key}:{index}");
        let mut snapshot = None;
        {
            let message = self.message.as_mut().expect("message");
            while message.blocks.len() <= index {
                message.blocks.push(BlockState::Other);
            }
            match &mut message.blocks[index] {
                BlockState::Text { text: current, .. } => {
                    current.push_str(&text);
                    snapshot = Some(current.clone());
                }
                BlockState::Thinking { .. } => {}
                BlockState::ToolCall => {}
                BlockState::Other => {
                    if kind.as_deref() == Some("thinking") {
                        message.blocks[index] = BlockState::Thinking {
                            display: None,
                            duration_ms: None,
                        };
                    }
                }
            }
        }
        if let Some(text) = snapshot {
            let mut event = message_event(Some(key), role, bounded(text, 64 * 1024));
            if let p::ActivityData::Message(data) = &mut event.data {
                data.status = ActivityStatus::Running;
            }
            event.status = Some(ActivityStatus::Running);
            out.push(Projected::Item(event));
        }
    }

    fn apply_block(
        &mut self,
        index: usize,
        block: &Map<String, Value>,
        final_block: bool,
        out: &mut Vec<Projected>,
    ) {
        let Some((msg_key, role)) = self
            .message
            .as_ref()
            .map(|message| (message.key.clone(), message.role))
        else {
            return;
        };
        {
            let message = self.message.as_mut().expect("message");
            while message.blocks.len() <= index {
                message.blocks.push(BlockState::Other);
            }
        }
        match string_field(block, "type").unwrap_or("unknown") {
            "text" => {
                let text = string_field(block, "text").unwrap_or_default().to_owned();
                let key = format!("pi-msg:{msg_key}:{index}");
                {
                    let message = self.message.as_mut().expect("message");
                    if !matches!(message.blocks[index], BlockState::Text { .. }) {
                        message.blocks[index] = BlockState::Text {
                            text: String::new(),
                        };
                    }
                    if let BlockState::Text { text: current, .. } = &mut message.blocks[index] {
                        current.clear();
                        current.push_str(&text);
                    }
                }
                let status = if final_block {
                    ActivityStatus::Completed
                } else {
                    ActivityStatus::Running
                };
                if !text.is_empty() {
                    let mut event = message_event(Some(key), role, text);
                    if let p::ActivityData::Message(data) = &mut event.data {
                        data.status = status;
                    }
                    event.status = Some(status);
                    out.push(Projected::Item(event));
                }
            }
            "thinking" => {
                let display =
                    first_string(block, &["summary", "displaySummary", "display_summary"]);
                let duration = first_u64(block, &["durationMs", "duration_ms"]);
                let key = format!("pi-think:{msg_key}:{index}");
                let (display, duration) = {
                    let message = self.message.as_mut().expect("message");
                    if !matches!(message.blocks[index], BlockState::Thinking { .. }) {
                        message.blocks[index] = BlockState::Thinking {
                            display: None,
                            duration_ms: None,
                        };
                    }
                    if let BlockState::Thinking {
                        display: current_display,
                        duration_ms,
                        ..
                    } = &mut message.blocks[index]
                    {
                        if display.is_some() {
                            *current_display = display;
                        }
                        if duration.is_some() {
                            *duration_ms = duration;
                        }
                        (current_display.clone(), *duration_ms)
                    } else {
                        (None, None)
                    }
                };
                let status = if final_block {
                    ActivityStatus::Completed
                } else {
                    ActivityStatus::Running
                };
                out.push(Projected::Item(reasoning_event(
                    Some(key),
                    p::ReasoningData {
                        status,
                        display_summary: display,
                        duration_ms: duration,
                        estimated_tokens: None,
                    },
                )));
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
                self.upsert_tool(id, name, &args, ActivityStatus::Running, out);
            }
            other => {
                let key = format!("pi-unk:{msg_key}:{index}:{other}");
                let count = self.unknown.entry(key.clone()).or_insert(0);
                *count += 1;
                let mut event = ActivityEvent::new(
                    p::ActivityKind::Unknown,
                    p::ActivityData::Unknown(p::UnknownData { count: *count }),
                );
                event.key = Some(key);
                event.source_type = Some("message".to_owned());
                event.source_subtype = Some(other.to_owned());
                out.push(Projected::Item(event));
            }
        }
    }

    fn end_message(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<Projected>,
    ) {
        if self.message.is_none() {
            self.start_message(obj);
        }
        let Some(msg) = obj.get("message").and_then(Value::as_object) else {
            return;
        };
        if let Some(model) = string_field(msg, "model") {
            facts.model = Some(model.to_owned());
        }
        let message_key = self.message.as_ref().map(|message| message.key.clone());
        if let Some(key) = &message_key {
            if self.counted_messages.insert(key.clone()) {
                if let Some(usage) = msg.get("usage").and_then(Value::as_object) {
                    absorb_usage(&mut self.usage, usage);
                    facts.usage = self.usage;
                }
            }
        }
        if string_field(msg, "stopReason") == Some("error") {
            let detail =
                string_field(msg, "rawStopReason").unwrap_or("the Harness reported an error");
            out.push(Projected::Item(error_event(detail)));
        }
        if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
            for (index, block) in blocks.iter().enumerate() {
                if let Some(block) = block.as_object() {
                    self.apply_block(index, block, true, out);
                }
            }
        }
        if self.message.as_ref().map(|message| message.role) == Some(p::MessageRole::Assistant) {
            if let Some(text) = self.message.as_ref().and_then(last_text) {
                self.last_text = Some(text);
            }
        }
        self.message = None;
    }

    fn tool_start(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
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

    fn tool_update(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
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

    fn tool_end(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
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
    fn upsert_tool(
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
    fn reconcile_snapshot(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
        let Some(messages) = obj.get("messages").and_then(Value::as_array) else {
            return;
        };
        for message in messages {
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

    fn unknown_type(&mut self, kind: &str, subtype: Option<&str>, out: &mut Vec<Projected>) {
        let key = format!("pi-unk-type:{kind}:{}", subtype.unwrap_or("-"));
        let count = self.unknown.entry(key.clone()).or_insert(0);
        *count += 1;
        let mut event = ActivityEvent::new(
            p::ActivityKind::Unknown,
            p::ActivityData::Unknown(p::UnknownData { count: *count }),
        );
        event.key = Some(key);
        event.source_type = Some(kind.to_owned());
        event.source_subtype = subtype.map(str::to_owned);
        out.push(Projected::Item(event));
    }

    /// Emit the Summary (the last assistant text) once the stream ends.
    pub(crate) fn finish(&mut self, out: &mut Vec<Projected>) {
        if let Some(text) = self.last_text.take() {
            out.push(super::summary(text));
        }
    }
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

fn last_text(message: &MessageState) -> Option<String> {
    message.blocks.iter().rev().find_map(|block| match block {
        BlockState::Text { text } if !text.is_empty() => Some(text.clone()),
        _ => None,
    })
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

/// Add one assistant message's usage into `current`. Values Pi does not emit stay `None`.
fn absorb_usage(current: &mut Usage, usage: &Map<String, Value>) {
    let add = |value: &mut Option<u64>, key: &str| {
        if let Some(amount) = u64_field(usage, key) {
            *value = Some(value.unwrap_or(0).saturating_add(amount));
        }
    };
    add(&mut current.input_tokens, "input");
    add(&mut current.output_tokens, "output");
    add(&mut current.cache_read_tokens, "cacheRead");
    add(&mut current.cache_write_tokens, "cacheWrite");
}
