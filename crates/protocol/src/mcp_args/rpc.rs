use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::mcp::{MCP_LATEST_PROTOCOL_VERSION, MCP_SUPPORTED_PROTOCOL_VERSIONS};

/// One generated MCP idempotency/request prefix using 128 random bits.
pub fn random_mcp_id(prefix: &str) -> String {
    let bytes = rand::random::<[u8; 16]>();
    format!("{prefix}{}", crate::hex_lower(bytes))
}

/// Marker for a malformed JSON-RPC request id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidMessageId;

/// Shared JSON-RPC id parser: string or integer ids only.
pub fn message_id(object: &Map<String, Value>) -> Result<Option<Value>, InvalidMessageId> {
    match object.get("id") {
        None => Ok(None),
        Some(id) if id.is_string() || id.is_i64() || id.is_u64() => Ok(Some(id.clone())),
        Some(_) => Err(InvalidMessageId),
    }
}

pub fn request_key(id: &Value) -> Option<String> {
    match id {
        Value::String(value) => Some(format!("s:{value}")),
        Value::Number(number) if number.is_i64() || number.is_u64() => Some(format!("n:{number}")),
        _ => None,
    }
}

pub fn cancelled_request_key(params: Option<&Value>) -> Option<String> {
    let request_id = params?.as_object()?.get("requestId")?;
    request_key(request_id)
}

/// Mandatory best-effort notification disclosure for every MCP transport's `initialize`
/// instructions.
pub const MCP_NOTIFICATION_DISCLOSURE: &str = "All notifications (MCP notifications/message, webhooks, and watch wakes) are best-effort hints: delivery and current state are not guaranteed, so before taking action call authoritative read-only tools such as myrlet_owner_brief, myrlet_show_task, or myrlet_list_tasks to confirm state.";

/// Shared cold-start guidance for every MCP transport's `initialize` instructions.
pub const MCP_INITIALIZATION_GUIDANCE: &str = concat!(
    "Read prompt:hub first, then inspect Spaces and Roles (`list spaces` / `list roles`).\n",
    "Before acting in a Space, read prompt:space:<id>, doc:space:<id>:memory, and doc:space:<id>:board.\n",
    "Prefer native orchestration with parentTaskId, dependsOn, and tags instead of manual dispatch loops.\n",
    "Use myrlet_* tools for operations; call myrlet_owner_brief for one compact cross-Space snapshot."
);

/// Complete shared `initialize` instructions, including the mandatory notification disclosure.
pub fn mcp_initialization_instructions() -> String {
    format!("{MCP_INITIALIZATION_GUIDANCE}\n{MCP_NOTIFICATION_DISCLOSURE}")
}

/// Shared MCP `initialize` result with server-specific name/instructions.
///
/// Advertises the standard `logging` capability because both transports emit
/// `notifications/message` hints to non-Worker callers.
pub fn initialize_result(
    server_name: &str,
    instructions: &str,
    params: Option<&Value>,
) -> Result<Value, (i64, String)> {
    initialize_result_with_capabilities(server_name, instructions, params, true, false)
}

/// Shared MCP `initialize` result, optionally advertising the standard `logging`
/// and Remote MCP `events` capabilities. Worker-only callers advertise neither.
pub fn initialize_result_with_capabilities(
    server_name: &str,
    instructions: &str,
    params: Option<&Value>,
    advertise_logging: bool,
    advertise_events: bool,
) -> Result<Value, (i64, String)> {
    let protocol_version = match params {
        None | Some(Value::Null) => MCP_LATEST_PROTOCOL_VERSION,
        Some(Value::Object(params)) => params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|version| MCP_SUPPORTED_PROTOCOL_VERSIONS.contains(version))
            .unwrap_or(MCP_LATEST_PROTOCOL_VERSION),
        Some(_) => return Err((-32602, "initialize params must be an object".to_owned())),
    };
    let mut capabilities = serde_json::json!({ "tools": { "listChanged": false } });
    if advertise_logging {
        capabilities["logging"] = serde_json::json!({});
    }
    if advertise_events {
        capabilities["events"] = serde_json::json!({});
    }
    Ok(serde_json::json!({
        "protocolVersion": protocol_version,
        "capabilities": capabilities,
        "serverInfo": { "name": server_name, "version": env!("CARGO_PKG_VERSION") },
        "instructions": instructions,
    }))
}

/// Parse the `tools/call` params object shape without tool-existence checks.
pub fn tool_call_parameters(
    params: Option<&Value>,
) -> Result<(String, Option<Value>), (i64, String)> {
    let Some(Value::Object(params)) = params else {
        return Err((-32602, "tools/call params must be an object".to_owned()));
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err((-32602, "tools/call requires a string name".to_owned()));
    };
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => None,
        Some(arguments @ Value::Object(_)) => Some(arguments.clone()),
        Some(_) => {
            return Err((
                -32602,
                "tools/call arguments must be a JSON object".to_owned(),
            ))
        }
    };
    Ok((name.to_owned(), arguments))
}

/// Validate the minimal MCP `logging/setLevel` params shape. Both transports emit only
/// `notifications/message` hints and keep no per-level filter, so a valid request is
/// acknowledged with an empty result object.
pub fn logging_set_level(params: Option<&Value>) -> Result<(), (i64, String)> {
    let Some(Value::Object(params)) = params else {
        return Err((
            -32602,
            "logging/setLevel params must be an object".to_owned(),
        ));
    };
    let Some(level) = params.get("level").and_then(Value::as_str) else {
        return Err((
            -32602,
            "logging/setLevel requires a string level".to_owned(),
        ));
    };
    if !matches!(
        level,
        "debug" | "info" | "notice" | "warning" | "error" | "critical" | "alert" | "emergency"
    ) {
        return Err((
            -32602,
            "logging/setLevel level must be debug, info, notice, warning, error, critical, alert, or emergency"
                .to_owned(),
        ));
    }
    Ok(())
}

pub fn parse_arguments<T: DeserializeOwned>(arguments: Value) -> Result<T, String> {
    // Serde can quote the entire rejected string or key. Only return the error class.
    serde_json::from_value(arguments).map_err(|error| {
        let detail = error.to_string();
        let reason = if detail.starts_with("unknown field ") {
            "unknown field"
        } else if detail.starts_with("missing field ") {
            "missing field"
        } else {
            "invalid value"
        };
        format!("invalid arguments: {reason}")
    })
}

pub fn success_response(id: Value, result: Value) -> Value {
    serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() },
    })
}

pub fn error_response_with_data(
    id: Value,
    code: i64,
    message: impl Into<String>,
    data: Value,
) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into(), "data": data },
    })
}

pub fn tool_result(text: String, is_error: bool) -> Value {
    let mut result = serde_json::json!({
        "content": [{ "type": "text", "text": text }],
    });
    if is_error {
        result["isError"] = Value::Bool(true);
    }
    result
}
