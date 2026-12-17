//! Safe tool-field projection and failure/progress normalization for Codex items.

use protocol as p;
use serde_json::{Map, Value};

use crate::activity::{bounded, first_string, string_field, ActivityEvent};

const MAX_TOOL_OUTPUT_BYTES: usize = 64 * 1024;

/// Item types that keep open/terminal correlation across `item/started`, progress and
/// `item/completed` observations.
pub(super) fn is_tool_item(kind: &str) -> bool {
    matches!(
        kind,
        "commandExecution" | "fileChange" | "mcpToolCall" | "webSearch"
    )
}

pub(super) fn tool_data(event: &Option<ActivityEvent>) -> Option<&p::ToolCallData> {
    match event.as_ref()?.data {
        p::ActivityData::ToolCall(ref data) => Some(data),
        _ => None,
    }
}

/// The explicit native status outcome for MCP and file-change items, where `completed` is
/// the provider's success state. Failed and declined stay non-success; absence is unknown.
pub(super) fn native_tool_is_error(item: &Map<String, Value>) -> Option<bool> {
    match string_field(item, "status") {
        Some("failed" | "declined") => Some(true),
        Some("completed") => Some(false),
        _ => None,
    }
}

/// A command's exit code is the success signal; `completed` alone does not prove exit 0.
/// An explicit failed/declined status still wins when the exit code is missing.
pub(super) fn command_is_error(item: &Map<String, Value>) -> Option<bool> {
    if matches!(string_field(item, "status"), Some("failed" | "declined")) {
        return Some(true);
    }
    item.get("exitCode")
        .and_then(Value::as_i64)
        .map(|code| code != 0)
}

/// Preserve only safe file paths and their operation; never patch text or file bodies.
pub(super) fn file_change_input(item: &Map<String, Value>) -> Option<Value> {
    let changes = item.get("changes")?.as_array()?;
    let changes: Vec<Value> = changes
        .iter()
        .filter_map(|change| {
            let change = change.as_object()?;
            let path = string_field(change, "path")?;
            let operation = match change.get("kind")? {
                Value::String(operation) => operation.as_str(),
                Value::Object(kind) => string_field(kind, "type")?,
                _ => return None,
            };
            Some(serde_json::json!({"path": path, "operation": operation}))
        })
        .collect();
    (!changes.is_empty()).then(|| serde_json::json!({"changes": changes}))
}

pub(super) fn mcp_tool_name(item: &Map<String, Value>) -> Option<String> {
    let name = first_string(item, &["tool", "name"])?;
    Some(match string_field(item, "server") {
        Some(server) => format!("{server}/{name}"),
        None => name,
    })
}

pub(super) fn mcp_tool_is_error(item: &Map<String, Value>) -> Option<bool> {
    let structured = native_tool_is_error(item);
    if structured == Some(true) {
        return Some(true);
    }
    if item.get("error").is_some_and(|error| !error.is_null()) {
        return Some(true);
    }
    if let Some(result_error) = item
        .get("result")
        .and_then(|result| result.get("isError").or_else(|| result.get("is_error")))
        .and_then(Value::as_bool)
    {
        return Some(result_error);
    }
    structured
}

pub(super) fn mcp_tool_output(item: &Map<String, Value>) -> Option<String> {
    let result = item.get("result").and_then(mcp_result_text);
    let error = mcp_error_text(item);
    let text = match (result, error) {
        (Some(result), Some(error)) if result != error => format!("{result}\n{error}"),
        (Some(result), _) => result,
        (None, Some(error)) => error,
        (None, None) => return None,
    };
    Some(bounded(text, MAX_TOOL_OUTPUT_BYTES))
}

/// Extract only display-safe text blocks from MCP `result.content`; binary/image/resource
/// blobs, structured content and metadata never enter the Activity row.
fn mcp_result_text(result: &Value) -> Option<String> {
    let content = result.as_object()?.get("content")?;
    match content {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let texts: Vec<&str> = blocks.iter().filter_map(mcp_content_text).collect();
            (!texts.is_empty()).then(|| texts.join("\n"))
        }
        _ => None,
    }
}

fn mcp_content_text(value: &Value) -> Option<&str> {
    match value {
        Value::String(text) => Some(text.as_str()),
        Value::Object(block) => match string_field(block, "type") {
            Some("text") | None => string_field(block, "text"),
            Some("resource") => block
                .get("resource")
                .and_then(Value::as_object)
                .and_then(|resource| string_field(resource, "text")),
            _ => None,
        },
        _ => None,
    }
}

fn mcp_error_text(item: &Map<String, Value>) -> Option<String> {
    match item.get("error")? {
        Value::String(message) => Some(message.clone()),
        Value::Object(error) => string_field(error, "message").map(str::to_owned),
        _ => None,
    }
}
