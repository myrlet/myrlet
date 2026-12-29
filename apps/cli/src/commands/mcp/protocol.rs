//! JSON-RPC request validation and response mapping for the stdio MCP server.

use std::io::Write;

use protocol::{
    cancelled_request_key, error_response, initialize_result, logging_set_level, message_id,
    success_response, tool_call_parameters, MCP_NOTIFICATION_DISCLOSURE,
};
use serde_json::{json, Value};

use super::io::diagnostic;

pub(super) enum Action {
    None,
    Response(Value),
    Initialize(Value),
    List(Value),
    Cancel(Option<String>),
    ToolCall {
        id: Value,
        name: String,
        arguments: Option<Value>,
    },
}

pub(super) fn action_for_message<E: Write>(message: Value, stderr: &mut E) -> Action {
    let Some(object) = message.as_object() else {
        diagnostic(stderr, "request is not a JSON object");
        return Action::Response(invalid_request(Value::Null));
    };
    let id = match message_id(object) {
        Ok(id) => id,
        Err(_) => {
            diagnostic(stderr, "request id is not a string or integer");
            return Action::Response(invalid_request(Value::Null));
        }
    };
    let jsonrpc_ok = object.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        diagnostic(stderr, "request has no method");
        return Action::Response(invalid_request(id.unwrap_or(Value::Null)));
    };
    if !jsonrpc_ok {
        diagnostic(stderr, "request jsonrpc is not 2.0");
        return Action::Response(invalid_request(id.unwrap_or(Value::Null)));
    }
    let params = object.get("params");
    // Notifications (no id) never receive a response. Cancellation is the one notification
    // with an observable side effect.
    let Some(id) = id else {
        if method == "notifications/cancelled" {
            return Action::Cancel(cancelled_request_key(params));
        }
        return Action::None;
    };
    match method {
        "initialize" => match initialize(params) {
            Ok(result) => Action::Initialize(success_response(id, result)),
            Err((code, message)) => Action::Response(error_response(id, code, message)),
        },
        "ping" => Action::Response(success_response(id, json!({}))),
        "logging/setLevel" => match logging_set_level(params) {
            Ok(()) => Action::Response(success_response(id, json!({}))),
            Err((code, message)) => Action::Response(error_response(id, code, message)),
        },
        "tools/list" => Action::List(id),
        "tools/call" => match tool_call(params) {
            Ok((name, arguments)) => Action::ToolCall {
                id,
                name,
                arguments,
            },
            Err((code, message)) => Action::Response(error_response(id, code, message)),
        },
        other => {
            diagnostic(stderr, &format!("unknown method {other:?}"));
            Action::Response(error_response(id, -32601, "Method not found"))
        }
    }
}

fn invalid_request(id: Value) -> Value {
    error_response(id, -32600, "Invalid Request")
}

fn initialize(params: Option<&Value>) -> Result<Value, (i64, String)> {
    let instructions = format!(
        "Use myrlet_* tools to coordinate Tasks, Space Chat, the Inbox, coordinator Documents, attention waits, stats, Workers, and Roles; call myrlet_owner_brief for one compact cross-Space Owner snapshot. They reuse the myrlet CLI's Hub URL, credential selection, and server-side authorization. Before submitting tasks or coordinating in a Space, read doc:space:<space>:memory (standing operating contract) and doc:space:<space>:board (live state). {MCP_NOTIFICATION_DISCLOSURE}"
    );
    initialize_result("myrlet", &instructions, params)
}

fn tool_call(params: Option<&Value>) -> Result<(String, Option<Value>), (i64, String)> {
    let (name, arguments) = tool_call_parameters(params)?;
    if !protocol::mcp_tool_exists(&name) {
        return Err((-32602, format!("Unknown tool: {name}")));
    }
    Ok((name, arguments))
}
