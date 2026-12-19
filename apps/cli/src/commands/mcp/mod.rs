//! Built-in stdio MCP server (`myrlet mcp`): newline-delimited JSON-RPC 2.0.
//!
//! `stdout` carries only MCP protocol frames; diagnostics go to `stderr`. Tool calls reuse
//! the shared `client` crate and the CLI's existing credential selection and Hub
//! authorization, so this server adds no route, principal, or permission of its own.

use std::io::Write;

use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

use super::Env;
use crate::CliError;

mod schema;
mod tools;

const MAX_MESSAGE_BYTES: usize = protocol::MAX_REQUEST_BODY_BYTES;
const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

enum LineRead {
    Eof,
    Line(Vec<u8>),
    TooLarge,
}

/// Serve the MCP JSON-RPC loop until standard input closes.
pub(super) async fn serve<R: AsyncBufRead + Unpin, W: Write, E: Write>(
    mut reader: R,
    env: &Env<'_>,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    loop {
        let line = match read_line_bounded(&mut reader).await {
            Ok(LineRead::Eof) => return Ok(()),
            Ok(LineRead::TooLarge) => {
                diagnostic(stderr, "request exceeds the 2 MiB line bound");
                emit(
                    stdout,
                    &error_response(Value::Null, -32600, "Request exceeds the 2 MiB line bound"),
                )?;
                continue;
            }
            Ok(LineRead::Line(line)) => line,
            Err(error) => {
                return Err(CliError::Runtime(format!(
                    "could not read standard input: {error}"
                )))
            }
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Some(response) = handle_line(&line, env, stderr).await else {
            continue;
        };
        emit(stdout, &response)?;
    }
}

async fn handle_line<E: Write>(line: &[u8], env: &Env<'_>, stderr: &mut E) -> Option<Value> {
    let message: Value = match serde_json::from_slice(line) {
        Ok(message) => message,
        Err(error) => {
            diagnostic(stderr, &format!("invalid JSON: {error}"));
            return Some(error_response(Value::Null, -32700, "Parse error"));
        }
    };
    handle_message(message, env, stderr).await
}

async fn handle_message<E: Write>(message: Value, env: &Env<'_>, stderr: &mut E) -> Option<Value> {
    let Some(object) = message.as_object() else {
        diagnostic(stderr, "request is not a JSON object");
        return Some(error_response(Value::Null, -32600, "Invalid Request"));
    };
    let id = match message_id(object) {
        Ok(id) => id,
        Err(()) => {
            diagnostic(stderr, "request id is not a string, number, or null");
            return Some(error_response(Value::Null, -32600, "Invalid Request"));
        }
    };
    let jsonrpc_ok = object.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        diagnostic(stderr, "request has no method");
        return Some(error_response(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request",
        ));
    };
    if !jsonrpc_ok {
        diagnostic(stderr, "request jsonrpc is not 2.0");
        return Some(error_response(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request",
        ));
    }
    // Notifications (no id) never receive a response, including unknown notifications.
    let id = id?;
    let params = object.get("params");
    let reply = match method {
        "initialize" => initialize(params),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": schema::tools() })),
        "tools/call" => tools_call(params, env).await,
        other => {
            diagnostic(stderr, &format!("unknown method {other:?}"));
            Err((-32601, "Method not found".to_owned()))
        }
    };
    Some(match reply {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => error_response(id, code, message),
    })
}

fn message_id(object: &Map<String, Value>) -> Result<Option<Value>, ()> {
    match object.get("id") {
        None => Ok(None),
        Some(Value::String(_)) | Some(Value::Number(_)) | Some(Value::Null) => {
            Ok(object.get("id").cloned())
        }
        Some(_) => Err(()),
    }
}

fn initialize(params: Option<&Value>) -> Result<Value, (i64, String)> {
    let protocol_version = match params {
        None | Some(Value::Null) => LATEST_PROTOCOL_VERSION,
        Some(Value::Object(params)) => params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|version| SUPPORTED_PROTOCOL_VERSIONS.contains(version))
            .unwrap_or(LATEST_PROTOCOL_VERSION),
        Some(_) => return Err((-32602, "initialize params must be an object".to_owned())),
    };
    Ok(json!({
        "protocolVersion": protocol_version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "myrlet", "version": env!("CARGO_PKG_VERSION") },
        "instructions": "Use myrlet_* tools to coordinate Tasks, Space Chat, the Inbox, coordinator Documents, attention waits, stats, Workers, and Roles. They reuse the myrlet CLI's Hub URL, credential selection, and server-side authorization."
    }))
}

async fn tools_call(params: Option<&Value>, env: &Env<'_>) -> Result<Value, (i64, String)> {
    let Some(Value::Object(params)) = params else {
        return Err((-32602, "tools/call params must be an object".to_owned()));
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err((-32602, "tools/call requires a string name".to_owned()));
    };
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => None,
        Some(Value::Object(_)) => params.get("arguments").cloned(),
        Some(_) => {
            return Err((
                -32602,
                "tools/call arguments must be a JSON object".to_owned(),
            ))
        }
    };
    match tools::call(env, name, arguments).await {
        Ok(text) => Ok(tool_result(text, false)),
        Err(tools::CallError::UnknownTool(name)) => Err((-32602, format!("Unknown tool: {name}"))),
        Err(tools::CallError::Failed(message)) => Ok(tool_result(message, true)),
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

fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() },
    })
}

fn emit<W: Write>(stdout: &mut W, response: &Value) -> Result<(), CliError> {
    let mut bytes = serde_json::to_vec(response)
        .map_err(|error| CliError::Runtime(format!("could not encode MCP response: {error}")))?;
    bytes.push(b'\n');
    stdout
        .write_all(&bytes)
        .and_then(|()| stdout.flush())
        .map_err(|error| CliError::Runtime(format!("could not write standard output: {error}")))
}

fn diagnostic<E: Write>(stderr: &mut E, message: &str) {
    let line = format!(
        "myrlet mcp: {}\n",
        crate::output::sanitize_terminal(message)
    );
    let _ = stderr.write_all(line.as_bytes());
    let _ = stderr.flush();
}

/// Read one newline-delimited frame without allowing an unbounded line to accumulate.
async fn read_line_bounded<R: AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<LineRead> {
    let mut line = Vec::new();
    let mut too_large = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(if too_large {
                LineRead::TooLarge
            } else if line.is_empty() {
                LineRead::Eof
            } else {
                LineRead::Line(line)
            });
        }
        let newline = available.iter().position(|&byte| byte == b'\n');
        let take = newline.unwrap_or(available.len());
        if !too_large {
            if line.len() + take > MAX_MESSAGE_BYTES {
                too_large = true;
                line.clear();
            } else {
                line.extend_from_slice(&available[..take]);
            }
        }
        let consumed = take + usize::from(newline.is_some());
        reader.consume(consumed);
        if newline.is_some() {
            return Ok(if too_large {
                LineRead::TooLarge
            } else {
                LineRead::Line(line)
            });
        }
    }
}
