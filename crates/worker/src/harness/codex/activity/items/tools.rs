//! Safe tool-field projection and failure/progress normalization for Codex items.

use protocol as p;
use serde_json::{Map, Value};

use crate::activity::{
    category, first_string, input_value, string_field, text_content, ActivityEvent, ActivityStatus,
};

/// Item types that keep open/terminal correlation across `item/started`, progress and
/// `item/completed` observations.
pub(super) fn is_tool_item(kind: &str) -> bool {
    matches!(
        kind,
        "commandExecution"
            | "fileChange"
            | "mcpToolCall"
            | "webSearch"
            | "collabAgentToolCall"
            | "dynamicToolCall"
            | "functionCallOutput"
            | "imageGeneration"
    )
}

fn tool_data(event: &Option<ActivityEvent>) -> Option<&p::ToolCallData> {
    match event.as_ref()?.data {
        p::ActivityData::ToolCall(ref data) => Some(data),
        _ => None,
    }
}

/// The explicit native status outcome for MCP and file-change items, where `completed` is
/// the provider's success state. Failed and declined stay non-success; absence is unknown.
fn native_tool_is_error(item: &Map<String, Value>) -> Option<bool> {
    match string_field(item, "status") {
        Some("declined") => Some(true),
        status => completed_or_failed(status),
    }
}

/// A command's exit code is the success signal; `completed` alone does not prove exit 0.
/// An explicit failed/declined status still wins when the exit code is missing.
fn command_is_error(item: &Map<String, Value>) -> Option<bool> {
    if native_tool_is_error(item) == Some(true) {
        return Some(true);
    }
    item.get("exitCode")
        .and_then(Value::as_i64)
        .map(|code| code != 0)
}

/// Preserve only safe file paths and their operation; never patch text or file bodies.
fn file_change_input(item: &Map<String, Value>) -> Option<Value> {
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

fn mcp_tool_name(item: &Map<String, Value>) -> Option<String> {
    let name = first_string(item, &["tool", "name"])?;
    Some(match string_field(item, "server") {
        Some(server) => format!("{server}/{name}"),
        None => name,
    })
}

fn mcp_tool_is_error(item: &Map<String, Value>) -> Option<bool> {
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

fn mcp_tool_output(item: &Map<String, Value>) -> Option<String> {
    let result = item.get("result").and_then(mcp_result_text);
    let error = mcp_error_text(item);
    let text = match (result, error) {
        (Some(result), Some(error)) if result != error => format!("{result}\n{error}"),
        (Some(result), _) => result,
        (None, Some(error)) => error,
        (None, None) => return None,
    };
    Some(text)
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

fn completed_or_failed(status: Option<&str>) -> Option<bool> {
    match status {
        Some("failed") => Some(true),
        Some("completed") => Some(false),
        _ => None,
    }
}

fn arguments(item: &Map<String, Value>) -> Option<Value> {
    input_value(item.get("arguments").or_else(|| item.get("input")))
}

/// A reported terminal status can precede item/completed. Only the latter
/// publishes generic web search and image output.
pub(super) fn project_tool(
    kind: &str,
    item: &Map<String, Value>,
    status: ActivityStatus,
    completed: bool,
    fallback: &Option<ActivityEvent>,
    previous_timestamp: Option<i64>,
) -> p::ToolCallData {
    let previous = tool_data(fallback);
    let mut data = p::ToolCallData {
        name: kind.to_owned(),
        category: Some(category::from_name(kind)),
        status,
        input: None,
        output: None,
        truncated: None,
        original_bytes: None,
        progress: previous.and_then(|data| data.progress.clone()),
        duration_ms: tool_duration_ms(item, previous_timestamp),
        is_error: None,
    };
    let prior_input = || previous.and_then(|data| data.input.clone());
    match kind {
        "commandExecution" => {
            data.input = item
                .get("command")
                .map(|command| serde_json::json!({"command":command}))
                .or_else(prior_input);
            data.is_error = command_is_error(item);
            let output = string_field(item, "aggregatedOutput").map(str::to_owned);
            set_output(&mut data, output, previous);
        }
        "fileChange" => {
            data.input = file_change_input(item).or_else(prior_input);
            data.is_error = native_tool_is_error(item);
        }
        "mcpToolCall" => {
            data.name = mcp_tool_name(item)
                .or_else(|| previous.map(|data| data.name.clone()))
                .unwrap_or_else(|| "mcp_tool_call".to_owned());
            data.input = arguments(item).or_else(prior_input);
            data.is_error = mcp_tool_is_error(item);
            if status == ActivityStatus::Completed {
                set_output(&mut data, mcp_tool_output(item), previous);
            }
        }
        "webSearch" | "imageGeneration" => {
            if kind == "webSearch" {
                data.name = string_field(item, "query")
                    .map(|query| format!("web_search: {query}"))
                    .unwrap_or_else(|| "web_search".to_owned());
            }
            data.progress = None;
            data.is_error = item.get("is_error").and_then(Value::as_bool);
            data.input = arguments(item);
            if completed {
                data.output = item
                    .get("result")
                    .and_then(text_content)
                    .or_else(|| string_field(item, "output").map(str::to_owned));
            }
        }
        "collabAgentToolCall" => {
            data.duration_ms = None;
            data.name = first_string(item, &["tool"]).unwrap_or(data.name);
            data.input = item
                .get("receiverThreadIds")
                .map(|ids| serde_json::json!({"receiverThreadIds": ids}));
            data.is_error = completed_or_failed(string_field(item, "status"));
        }
        "dynamicToolCall" => {
            let tool = first_string(item, &["tool"]).unwrap_or(data.name);
            data.name = string_field(item, "namespace")
                .map(|ns| format!("{ns}/{tool}"))
                .unwrap_or(tool);
            data.input = input_value(item.get("arguments"));
            if status == ActivityStatus::Completed {
                data.output = item.get("contentItems").and_then(text_content);
            }
            data.is_error = item
                .get("success")
                .and_then(Value::as_bool)
                .map(|success| !success)
                .or_else(|| completed_or_failed(string_field(item, "status")));
            data.duration_ms = item.get("durationMs").and_then(Value::as_u64);
        }
        "functionCallOutput" => {
            data.duration_ms = None;
            data.name =
                first_string(item, &["name"]).unwrap_or_else(|| "function_call_output".to_owned());
            data.output = item.get("output").and_then(text_content);
        }
        _ => unreachable!("only tool items reach projection"),
    }
    data
}

fn set_output(
    data: &mut p::ToolCallData,
    output: Option<String>,
    previous: Option<&p::ToolCallData>,
) {
    if output.is_some() {
        data.output = output;
    } else if let Some(previous) = previous {
        data.output = previous.output.clone();
        data.truncated = previous.truncated;
        data.original_bytes = previous.original_bytes;
    }
}

fn tool_duration_ms(item: &Map<String, Value>, previous_timestamp: Option<i64>) -> Option<u64> {
    item.get("durationMs").and_then(Value::as_u64).or_else(|| {
        let started = crate::activity::time::field_ms(item, "startedAtMs").or(previous_timestamp);
        crate::activity::elapsed_ms(
            started,
            crate::activity::time::field_ms(item, "completedAtMs"),
        )
    })
}
