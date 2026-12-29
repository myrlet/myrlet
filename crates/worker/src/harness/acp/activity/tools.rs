//! Tool pairing, classification and allowlisted projections of native tool data.

use protocol as p;
use serde_json::{Map, Value};

use super::AcpParser;
use crate::activity::{category, string_field, tool_call_event, ActivityEvent, ActivityStatus};

pub(super) struct ToolState {
    name: String,
    category: p::ToolCallCategory,
    input: Option<Value>,
    status: ActivityStatus,
    output: Option<String>,
    is_error: Option<bool>,
    started_ms: Option<i64>,
}

impl AcpParser {
    pub(super) fn tool_call(
        &mut self,
        update: &Map<String, Value>,
        kind: &str,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(id) = string_field(update, "toolCallId") else {
            return;
        };
        if self.completed_tools.contains(id) {
            return;
        }
        let status = tool_status(update);
        // An ACP update without a matching active start normally seeds state, but once the
        // completed-key window is full an unknown update may belong to an evicted terminal
        // tool. Correlation-only updates must not reopen or duplicate that item.
        if kind == "tool_call_update"
            && !self.tools.contains_key(id)
            && self.completed_tools.at_capacity()
        {
            return;
        }
        let is_error = status_is_error(update, status);
        let output = tool_output(update);
        let tool_kind = string_field(update, "kind");
        let title = string_field(update, "title");
        let name = title.or(tool_kind).map(str::to_owned);
        let native_category = tool_kind.and_then(category::from_acp_kind);
        let has_native_kind =
            native_category.is_some_and(|category| category != p::ToolCallCategory::Other);
        let derived_category = native_category
            .filter(|category| *category != p::ToolCallCategory::Other)
            .or_else(|| classification_name(update, title).map(category::from_name));
        let input = update
            .get("rawInput")
            .and_then(|value| safe_input(tool_kind, value));
        let state = self
            .tools
            .entry(id.to_owned())
            .or_insert_with(|| ToolState {
                name: name.clone().unwrap_or_else(|| "tool".to_owned()),
                category: derived_category.unwrap_or(p::ToolCallCategory::Other),
                input: input.clone(),
                status: status.unwrap_or(ActivityStatus::Running),
                output: output.clone(),
                is_error,
                started_ms: (status != Some(ActivityStatus::Completed))
                    .then_some(timestamp)
                    .flatten(),
            });
        if let Some(name) = name {
            state.name = name;
        }
        if let Some(category) = derived_category {
            if has_native_kind || state.category == p::ToolCallCategory::Other {
                state.category = category;
            }
        }
        if let Some(input) = input {
            state.input = Some(input);
        }
        if let Some(status) = status {
            state.status = status;
        }
        if let Some(output) = output {
            state.output = Some(output);
        }
        if is_error.is_some() {
            state.is_error = is_error;
        }
        let state_status = status.unwrap_or(state.status);
        let completed = state_status == ActivityStatus::Completed;
        let started_ms = state.started_ms;
        let duration_ms = completed
            .then(|| crate::activity::elapsed_ms(started_ms, timestamp))
            .flatten();
        let mut event = tool_call_event(
            Some(format!("acp-tool:{id}")),
            p::ToolCallData {
                status: state_status,
                duration_ms,
                is_error: state.is_error,
                progress: None,
                name: state.name.clone(),
                category: Some(state.category),
                input: state.input.clone(),
                output: state.output.clone(),
                truncated: None,
                original_bytes: None,
            },
        );
        event.source_type = Some("session/update".to_owned());
        event.source_subtype = Some(kind.to_owned());
        event.source_id = Some(id.to_owned());
        out.push(event);
        if completed {
            self.completed_tools.remember(id.to_owned());
            self.tools.remove(id);
        }
    }
}

/// Classify a tool call when its explicit `kind` is absent or generic. Goose supplies the
/// tool name under `_meta.goose.toolCall.toolName` and prefixes its title with the tool
/// name followed by `" · "`.
fn classification_name<'a>(
    update: &'a Map<String, Value>,
    title: Option<&'a str>,
) -> Option<&'a str> {
    goose_tool_name(update).or_else(|| {
        let title = title?;
        title
            .split_once(" · ")
            .map(|(prefix, _)| prefix.trim())
            .filter(|prefix| !prefix.is_empty())
            .or(Some(title))
    })
}

fn goose_tool_name(update: &Map<String, Value>) -> Option<&str> {
    update
        .get("_meta")?
        .get("goose")?
        .get("toolCall")?
        .get("toolName")?
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

/// Safe ACP tool input projection: only allowlisted fields by tool kind, recursively
/// stripping file bodies and patch text. Non-object `rawInput` is never projected.
pub(super) fn safe_input(kind: Option<&str>, raw: &Value) -> Option<Value> {
    let Value::Object(object) = raw else {
        return None;
    };
    let keys: &[&str] = match kind {
        Some("execute") => &[
            "command",
            "args",
            "argv",
            "cwd",
            "timeout",
            "timeoutMs",
            "shell",
        ],
        Some("edit" | "delete" | "move") => &[
            "path",
            "filePath",
            "file_path",
            "paths",
            "files",
            "uri",
            "url",
            "mode",
        ],
        Some("read" | "search") => &[
            "path",
            "filePath",
            "file_path",
            "paths",
            "files",
            "pattern",
            "query",
            "glob",
            "url",
            "uri",
            "line",
            "offset",
            "limit",
        ],
        _ => &[
            "command",
            "args",
            "argv",
            "cwd",
            "path",
            "filePath",
            "file_path",
            "paths",
            "files",
            "pattern",
            "query",
            "glob",
            "url",
            "uri",
            "line",
            "offset",
            "limit",
            "timeout",
            "timeoutMs",
            "title",
            "name",
            "mode",
            "shell",
            "description",
        ],
    };
    let projected = project_object(object, keys, 0);
    (!projected.is_empty()).then_some(Value::Object(projected))
}

fn project_object(object: &Map<String, Value>, keys: &[&str], depth: usize) -> Map<String, Value> {
    let mut out = Map::new();
    if depth >= 4 {
        return out;
    }
    for (key, value) in object {
        if !keys.contains(&key.as_str()) {
            continue;
        }
        if let Some(value) = project_value(value, keys, depth + 1) {
            out.insert(key.clone(), value);
        }
    }
    out
}

fn project_value(value: &Value, keys: &[&str], depth: usize) -> Option<Value> {
    match value {
        Value::Object(object) => {
            let projected = project_object(object, keys, depth);
            Some(Value::Object(projected))
        }
        Value::Array(items) => {
            let projected: Vec<Value> = items
                .iter()
                .filter_map(|item| match item {
                    Value::Object(_) | Value::Array(_) => project_value(item, keys, depth),
                    Value::String(_) | Value::Number(_) | Value::Bool(_) => Some(item.clone()),
                    Value::Null => None,
                })
                .collect();
            Some(Value::Array(projected))
        }
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Some(value.clone()),
        Value::Null => None,
    }
}

/// Text output from ACP tool content, omitting diff bodies and terminal handles. When a
/// structured `content` exists, only its text blocks are used; raw output never bypasses
/// that filter.
fn tool_output(update: &Map<String, Value>) -> Option<String> {
    if let Some(content) = update.get("content").filter(|value| !value.is_null()) {
        let mut texts = Vec::new();
        collect_text(Some(content), &mut texts);
        return (!texts.is_empty()).then(|| texts.join("\n"));
    }
    let text = update.get("rawOutput").and_then(Value::as_str)?;
    (!text.is_empty()).then(|| text.to_owned())
}

fn collect_text(value: Option<&Value>, texts: &mut Vec<String>) {
    match value {
        Some(Value::Array(items)) => {
            for item in items {
                collect_text(Some(item), texts);
            }
        }
        Some(Value::Object(obj)) => match string_field(obj, "type") {
            Some("text") => {
                if let Some(text) = string_field(obj, "text") {
                    texts.push(text.to_owned());
                }
            }
            Some("content") => collect_text(obj.get("content"), texts),
            // `diff`, `terminal`, and unknown blocks never project file bodies.
            _ => {}
        },
        _ => {}
    }
}

fn tool_status(update: &Map<String, Value>) -> Option<ActivityStatus> {
    match string_field(update, "status")? {
        "pending" | "in_progress" => Some(ActivityStatus::Running),
        "completed" | "failed" => Some(ActivityStatus::Completed),
        _ => None,
    }
}

fn status_is_error(update: &Map<String, Value>, status: Option<ActivityStatus>) -> Option<bool> {
    match string_field(update, "status")? {
        "failed" => Some(true),
        "completed" if status == Some(ActivityStatus::Completed) => Some(false),
        _ => None,
    }
}
