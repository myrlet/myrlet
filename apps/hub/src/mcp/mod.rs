//! Hub-native Remote MCP over Streamable HTTP: authentication, JSON-RPC dispatch, and
//! in-process tool execution.
//!
//! The catalog, input schemas, and tool annotations are shared with the CLI stdio server
//! through `protocol::mcp_*`. Remote calls never make a loopback HTTP request: tools run
//! directly against the Hub's store and service helpers, restricted by `mcp.mode`.

pub(crate) mod config;
mod jwt;
pub(crate) mod oauth;
mod tools;

use axum::http::HeaderMap;
use protocol::McpMode;
use serde_json::{json, Map, Value};

use crate::auth::extract_bearer;
use crate::error::ApiError;
use crate::state::HubState;

/// The authenticated Remote MCP caller identity.
#[derive(Debug, Clone)]
pub(crate) enum McpCaller {
    AdminBearer,
    OAuth(jwt::AuthenticatedSubject),
    Worker {
        worker_id: protocol::WorkerId,
        credential: String,
    },
}

impl McpCaller {
    /// Stable non-secret label for diagnostics.
    pub(crate) fn label(&self) -> String {
        match self {
            Self::AdminBearer => "admin".to_owned(),
            Self::OAuth(subject) => subject
                .subject
                .clone()
                .or_else(|| subject.email.clone())
                .unwrap_or_else(|| "oauth".to_owned()),
            Self::Worker { worker_id, .. } => format!("worker:{}", worker_id.as_str()),
        }
    }

    fn is_worker(&self) -> bool {
        matches!(self, Self::Worker { .. })
    }

    /// Credential proof for a Worker bearer, or `None` for Admin/OAuth callers.
    pub(crate) fn worker_proof(&self) -> Option<store::access::WorkerProof> {
        match self {
            Self::Worker {
                worker_id,
                credential,
            } => Some(store::access::WorkerProof::new(
                worker_id.clone(),
                credential,
            )),
            Self::AdminBearer | Self::OAuth(_) => None,
        }
    }
}

/// Authenticate one Remote MCP bearer token. Only the Authorization header is accepted:
/// OAuth JWTs when configured and, when opted in, a per-device Admin CLI bearer.
pub(crate) async fn authenticate(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<McpCaller, ApiError> {
    if headers.get(axum::http::header::AUTHORIZATION).is_none() {
        return Err(ApiError::missing_authorization());
    }
    let token = extract_bearer(headers).ok_or_else(ApiError::malformed_authorization)?;
    if state.config.mcp.allow_admin_token {
        match state
            .store
            .authenticate_admin_bearer(token.to_string())
            .await
        {
            Ok(Some(_)) => return Ok(McpCaller::AdminBearer),
            Ok(None) | Err(store::StoreError::Unauthorized) => {}
            Err(error) => return Err(ApiError::from(error)),
        }
    }
    // Worker credentials authenticate Worker-execution tools only; this path never grants
    // the Admin/OAuth tool catalog.
    match state.store.authenticate_worker(token.to_string()).await {
        Ok(worker) => {
            // Worker-execution MCP tools are direct-HTTP mode only. A Worker that already
            // holds a live WSS connection must use that serialized driver and its
            // connection-fenced HTTP routes, never this unfenced bearer path.
            if state.current_connection(&worker.worker_id).is_some() {
                return Err(worker_live_connection_error());
            }
            return Ok(McpCaller::Worker {
                worker_id: worker.worker_id,
                credential: token.to_owned(),
            });
        }
        Err(store::StoreError::Unauthorized) => {}
        Err(error) => return Err(ApiError::from(error)),
    }
    let Some(verifier) = state.mcp_oauth.as_ref() else {
        return Err(ApiError::unauthorized());
    };
    let subject = verifier
        .verify(token)
        .await
        .map_err(|_| ApiError::unauthorized())?;
    Ok(McpCaller::OAuth(subject))
}

/// Refusal for Worker-execution MCP while that Worker has a live WSS connection.
pub(crate) fn worker_live_connection_error() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::CONFLICT,
        "StaleWrite",
        "a live Worker WSS connection is active; Worker-execution MCP tools are available only in direct-HTTP mode without a live connection",
    )
}

/// The HTTP outcome of one JSON-RPC body.
pub(crate) enum MessageOutcome {
    /// Notifications only: `202 Accepted` with no response body.
    Accepted,
    /// One JSON-RPC response (or batch array).
    Json(Value),
}

/// Handle one parsed JSON-RPC message or batch under the configured safety mode.
pub(crate) async fn handle_message(
    state: &HubState,
    caller: &McpCaller,
    mode: McpMode,
    message: Value,
) -> MessageOutcome {
    match message {
        Value::Array(entries) => {
            if entries.is_empty() {
                return MessageOutcome::Json(error_response(
                    Value::Null,
                    -32600,
                    "Invalid Request",
                ));
            }
            let mut responses = Vec::new();
            for entry in entries {
                if let Some(response) = handle_single(state, caller, mode, entry).await {
                    responses.push(response);
                }
            }
            if responses.is_empty() {
                MessageOutcome::Accepted
            } else {
                MessageOutcome::Json(Value::Array(responses))
            }
        }
        other => match handle_single(state, caller, mode, other).await {
            Some(response) => MessageOutcome::Json(response),
            None => MessageOutcome::Accepted,
        },
    }
}

async fn handle_single(
    state: &HubState,
    caller: &McpCaller,
    mode: McpMode,
    message: Value,
) -> Option<Value> {
    let object = match message.as_object() {
        Some(object) => object,
        None => {
            return Some(error_response(Value::Null, -32600, "Invalid Request"));
        }
    };
    let id = match message_id(object) {
        Ok(id) => id,
        Err(()) => return Some(error_response(Value::Null, -32600, "Invalid Request")),
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(error_response(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request",
        ));
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Some(error_response(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request",
        ));
    };
    let params = object.get("params");
    let Some(id) = id else {
        // Notifications never receive a JSON-RPC response.
        return None;
    };
    match method {
        "initialize" => match initialize(params) {
            Ok(result) => Some(success_response(id, result)),
            Err((code, message)) => Some(error_response(id, code, message)),
        },
        "ping" => Some(success_response(id, json!({}))),
        "tools/list" => Some(success_response(
            id,
            json!({ "tools": protocol::mcp_tools_for_caller(mode, caller.is_worker()) }),
        )),
        "tools/call" => Some(tool_call(state, caller, mode, id, params).await),
        _ => Some(error_response(id, -32601, "Method not found")),
    }
}

fn message_id(object: &Map<String, Value>) -> Result<Option<Value>, ()> {
    match object.get("id") {
        None => Ok(None),
        Some(Value::String(_)) => Ok(object.get("id").cloned()),
        Some(Value::Number(number)) if number.is_i64() || number.is_u64() => {
            Ok(object.get("id").cloned())
        }
        Some(_) => Err(()),
    }
}

fn initialize(params: Option<&Value>) -> Result<Value, (i64, String)> {
    let protocol_version = match params {
        None | Some(Value::Null) => protocol::MCP_LATEST_PROTOCOL_VERSION,
        Some(Value::Object(params)) => params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|version| protocol::MCP_SUPPORTED_PROTOCOL_VERSIONS.contains(version))
            .unwrap_or(protocol::MCP_LATEST_PROTOCOL_VERSION),
        Some(_) => return Err((-32602, "initialize params must be an object".to_owned())),
    };
    Ok(json!({
        "protocolVersion": protocol_version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "myrlet-hub", "version": env!("CARGO_PKG_VERSION") },
        "instructions": "Use myrlet_* tools to coordinate Tasks, Space Chat, the Inbox, coordinator Documents, attention waits, stats, Workers, and Roles. The Hub executes these tools in-process under the configured mcp.mode. Before submitting tasks or coordinating in a Space, read doc:space:<space>:memory (standing operating contract) and doc:space:<space>:board (live state)."
    }))
}

async fn tool_call(
    state: &HubState,
    caller: &McpCaller,
    mode: McpMode,
    id: Value,
    params: Option<&Value>,
) -> Value {
    let Some(Value::Object(params)) = params else {
        return error_response(id, -32602, "tools/call params must be an object");
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error_response(id, -32602, "tools/call requires a string name");
    };
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => None,
        Some(Value::Object(_)) => params.get("arguments").cloned(),
        Some(_) => {
            return error_response(id, -32602, "tools/call arguments must be a JSON object");
        }
    };
    if !protocol::mcp_tool_exists(name) {
        return error_response(id, -32602, format!("Unknown tool: {name}"));
    }
    let is_worker_tool = protocol::mcp_worker_tool(name);
    if is_worker_tool != caller.is_worker() {
        return error_response(
            id,
            -32602,
            if is_worker_tool {
                format!("Tool {name} requires an authenticated Worker credential")
            } else {
                format!("Tool {name} is not available to a Worker credential")
            },
        );
    }
    if !mode.allows(name) {
        return error_response(
            id,
            -32602,
            format!("Tool {name} is not available in mcp.mode {}", mode.as_str()),
        );
    }
    let result = match caller {
        McpCaller::Worker {
            worker_id,
            credential,
        } => tools::worker::call(state, worker_id, credential, name, arguments).await,
        McpCaller::AdminBearer | McpCaller::OAuth(_) => tools::call(state, name, arguments).await,
    };
    match result {
        Ok(text) => success_response(id, tool_result(text, false)),
        Err(tools::CallError::UnknownTool(name)) => {
            error_response(id, -32602, format!("Unknown tool: {name}"))
        }
        Err(tools::CallError::Failed(message)) => success_response(id, tool_result(message, true)),
    }
}

fn tool_result(text: String, is_error: bool) -> Value {
    let mut result = json!({
        "content": [{ "type": "text", "text": text }],
    });
    if is_error {
        result["isError"] = Value::Bool(true);
    }
    result
}

fn success_response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() },
    })
}
