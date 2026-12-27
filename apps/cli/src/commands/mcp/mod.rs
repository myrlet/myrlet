//! Built-in stdio MCP server (`myrlet mcp`): newline-delimited JSON-RPC 2.0.
//!
//! `stdout` carries only MCP protocol frames; diagnostics go to `stderr`. Tool calls run
//! concurrently with stdin processing, so `ping`, other requests, and `notifications/cancelled`
//! stay responsive while a long wait such as `myrlet_watch_attention` is active. Tool calls
//! reuse the shared `client` crate and the CLI's credential selection and Hub authorization,
//! so this server adds no route, principal, or permission of its own.

use std::collections::HashMap;
use std::future::Future;
use std::io::Write;
use std::pin::Pin;

use futures::stream::{FuturesUnordered, StreamExt};
use protocol::{
    cancelled_request_key, error_response, initialize_result, logging_set_level, message_id,
    request_key, success_response, tool_call_parameters, tool_result, McpResponses,
    MCP_LIMIT_ERROR_CODE, MCP_NOTIFICATION_DISCLOSURE,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio::sync::oneshot;

use super::Env;
use crate::CliError;

mod events;
mod tools;

const MAX_MESSAGE_BYTES: usize = protocol::MAX_REQUEST_BODY_BYTES;
const REQUEST_CANCELLED_CODE: i64 = -32800;
const MAX_PENDING_CALLS: usize = 32;

enum LineRead {
    Eof,
    Line(Vec<u8>),
    TooLarge,
}

type PendingFuture<'a> = Pin<Box<dyn Future<Output = (Vec<String>, Option<Vec<u8>>, bool)> + 'a>>;

enum Action {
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

struct LineReader<R> {
    reader: R,
    line: Vec<u8>,
    too_large: bool,
}

impl<R: AsyncBufRead + Unpin> LineReader<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            line: Vec::new(),
            too_large: false,
        }
    }

    /// Cancel-safe bounded line read: only `fill_buf` awaits, and partial bytes stay in `self`.
    async fn next_line(&mut self) -> std::io::Result<LineRead> {
        loop {
            let available = self.reader.fill_buf().await?;
            if available.is_empty() {
                if self.too_large {
                    self.too_large = false;
                    self.line.clear();
                    return Ok(LineRead::TooLarge);
                }
                if self.line.is_empty() {
                    return Ok(LineRead::Eof);
                }
                return Ok(LineRead::Line(std::mem::take(&mut self.line)));
            }
            let newline = available.iter().position(|&byte| byte == b'\n');
            let take = newline.unwrap_or(available.len());
            if !self.too_large {
                if self.line.len() + take > MAX_MESSAGE_BYTES {
                    self.too_large = true;
                    self.line.clear();
                } else {
                    self.line.extend_from_slice(&available[..take]);
                }
            }
            let consumed = take + usize::from(newline.is_some());
            self.reader.consume(consumed);
            if newline.is_some() {
                if self.too_large {
                    self.too_large = false;
                    self.line.clear();
                    return Ok(LineRead::TooLarge);
                }
                return Ok(LineRead::Line(std::mem::take(&mut self.line)));
            }
        }
    }
}

/// Print a ready-to-paste stdio MCP client configuration snippet without touching
/// credentials or the network.
pub(super) fn config<W: Write>(
    env: &Env<'_>,
    client: crate::args::McpConfigClient,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "MYRLET_HOME is required to render an MCP config snippet (or set HOME/XDG_CONFIG_HOME)"
                .to_owned(),
        )
    })?;
    let home = protocol::MyrletHome::resolve(Some(std::path::Path::new(home)))
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let home = home.root().to_string_lossy();
    let hub_url = protocol::canonical_origin(env.hub_url).ok_or_else(|| {
        CliError::Usage(
            "the Hub URL (MYRLET_HUB_URL) must be an absolute http(s) Hub URL".to_owned(),
        )
    })?;
    let hub_json =
        serde_json::to_string(&hub_url).map_err(|error| CliError::Runtime(error.to_string()))?;
    let home_json = serde_json::to_string(home.as_ref())
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let snippet = match client {
        crate::args::McpConfigClient::Claude | crate::args::McpConfigClient::Cursor => format!(
            "{{\n  \"mcpServers\": {{\n    \"myrlet\": {{\n      \"command\": \"myrlet\",\n      \"args\": [\"mcp\"],\n      \"env\": {{\n        \"MYRLET_HUB_URL\": {hub_json},\n        \"MYRLET_HOME\": {home_json}\n      }}\n    }}\n  }}\n}}\n"
        ),
        crate::args::McpConfigClient::Codex => format!(
            "[mcp_servers.myrlet]\ncommand = \"myrlet\"\nargs = [\"mcp\"]\nenv = {{ MYRLET_HUB_URL = {hub_json}, MYRLET_HOME = {home_json} }}\n"
        ),
    };
    if json {
        return super::render_result(crate::output::to_json(
            stdout,
            &json!({ "snippet": snippet }),
        ));
    }
    stdout
        .write_all(snippet.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|error| CliError::Runtime(error.to_string()))
}

/// Serve the MCP JSON-RPC loop until standard input closes and pending requests settle.
pub(super) async fn serve<R: AsyncBufRead + Unpin, W: Write, E: Write>(
    reader: R,
    env: &Env<'_>,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    let mut reader = LineReader::new(reader);
    let mut pending: FuturesUnordered<PendingFuture<'_>> = FuturesUnordered::new();
    // Keep a cancelled id occupied until its future settles, including queued batch
    // calls. A cancellation must not create extra capacity or unregister a reused id.
    let mut cancellations: HashMap<String, Option<oneshot::Sender<()>>> = HashMap::new();
    let mut event_feed = events::EventFeed::new();
    let mut initialized = false;
    let mut eof = false;
    loop {
        if eof && pending.is_empty() {
            event_feed.close();
            return Ok(());
        }
        let events_active = event_feed.is_active();
        tokio::select! {
            biased;
            Some((keys, response, initialized_now)) = pending.next(), if !pending.is_empty() => {
                for key in keys {
                    cancellations.remove(&key);
                }
                if let Some(response) = response {
                    emit_bytes(stdout, &response)?;
                }
                if initialized_now && !initialized {
                    initialized = true;
                    event_feed.start(env);
                }
            }
            line = reader.next_line(), if !eof => {
                let line = match line {
                    Ok(LineRead::Eof) => {
                        eof = true;
                        continue;
                    }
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
                        )));
                    }
                };
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let message: Value = match serde_json::from_slice(&line) {
                    Ok(message) => message,
                    Err(error) => {
                        diagnostic(stderr, &format!("invalid JSON: {error}"));
                        emit(stdout, &error_response(Value::Null, -32700, "Parse error"))?;
                        continue;
                    }
                };
                let (batch, entries) = match message {
                    Value::Array(entries) if entries.is_empty() => {
                        diagnostic(stderr, "empty batch");
                        emit(stdout, &error_response(Value::Null, -32600, "Invalid Request"))?;
                        continue;
                    }
                    Value::Array(entries) if entries.len() > protocol::MCP_MAX_BATCH_ITEMS => {
                        if let Some(bytes) = protocol::reject_mcp_batch(&entries) {
                            emit_bytes(stdout, &bytes)?;
                        }
                        continue;
                    }
                    Value::Array(entries) => (true, entries),
                    other => (false, vec![other]),
                };
                let mut keys = Vec::new();
                let mut steps = Vec::new();
                let mut cancels = Vec::new();
                for entry in entries {
                    let action = action_for_message(entry, stderr);
                    let mut cancel = None;
                    match &action {
                        Action::None => continue,
                        Action::Cancel(key) => {
                            cancels.push(key.clone());
                            continue;
                        }
                        Action::ToolCall { id, .. } => {
                            let Some(key) = request_key(id) else { continue };
                            if cancellations.len() >= MAX_PENDING_CALLS || cancellations.contains_key(&key) {
                                let error = error_response(id.clone(), MCP_LIMIT_ERROR_CODE,
                                    "Too many pending calls or duplicate request id; request not executed");
                                steps.push((Action::Response(error), None));
                                continue;
                            }
                            let (sender, receiver) = oneshot::channel();
                            cancellations.insert(key.clone(), Some(sender));
                            keys.push(key);
                            cancel = Some(receiver);
                        }
                        _ => {}
                    }
                    steps.push((action, cancel));
                }
                // Register all calls first, then honor cancellation in either frame shape.
                for key in cancels.into_iter().flatten() {
                    if let Some(sender) = cancellations.get_mut(&key).and_then(Option::take) {
                        let _ = sender.send(());
                    }
                }
                if !steps.is_empty() {
                    pending.push(Box::pin(async move {
                        let mut responses = McpResponses::new(batch);
                        let mut initialized_now = false;
                        for (action, cancel) in steps {
                            let response = match action {
                                Action::Response(response) => response,
                                Action::Initialize(response) => {
                                    initialized_now = true;
                                    response
                                }
                                Action::List(id) | Action::ToolCall { id, .. } if !responses.can_dispatch() => {
                                    responses.skip(id);
                                    continue;
                                }
                                Action::List(id) => success_response(id, json!({ "tools": protocol::mcp_tools() })),
                                Action::ToolCall { id, name, arguments } => {
                                    let reply = cancelable_tool(env, &name, arguments, cancel).await;
                                    tool_response(id, reply)
                                }
                                Action::None | Action::Cancel(_) => continue,
                            };
                            responses.push(response);
                        }
                        (keys, responses.finish(), initialized_now)
                    }));
                }
            }
            notification = event_feed.next(), if events_active => {
                match notification {
                    Some(frame) => emit(stdout, &frame)?,
                    None => event_feed.close(),
                }
            }
        }
    }
}

async fn cancelable_tool(
    env: &Env<'_>,
    name: &str,
    arguments: Option<Value>,
    cancel: Option<oneshot::Receiver<()>>,
) -> Result<Value, (i64, String)> {
    match cancel {
        // A queued write can be withdrawn, but after dispatch a cancellation must not
        // hide a committed mutation's receipt. Long-running reads remain cancellable.
        Some(mut cancel) if !protocol::McpMode::ReadOnly.allows(name) => {
            if cancel.try_recv().is_ok() {
                return Err((REQUEST_CANCELLED_CODE, "Request cancelled".to_owned()));
            }
            execute_tool(env, name, arguments).await
        }
        Some(mut cancel) => tokio::select! {
            biased;
            _ = &mut cancel => Err((
                REQUEST_CANCELLED_CODE,
                "Request cancelled".to_owned(),
            )),
            reply = execute_tool(env, name, arguments) => reply,
        },
        None => execute_tool(env, name, arguments).await,
    }
}

fn action_for_message<E: Write>(message: Value, stderr: &mut E) -> Action {
    let Some(object) = message.as_object() else {
        diagnostic(stderr, "request is not a JSON object");
        return Action::Response(error_response(Value::Null, -32600, "Invalid Request"));
    };
    let id = match message_id(object) {
        Ok(id) => id,
        Err(_) => {
            diagnostic(stderr, "request id is not a string or integer");
            return Action::Response(error_response(Value::Null, -32600, "Invalid Request"));
        }
    };
    let jsonrpc_ok = object.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        diagnostic(stderr, "request has no method");
        return Action::Response(error_response(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request",
        ));
    };
    if !jsonrpc_ok {
        diagnostic(stderr, "request jsonrpc is not 2.0");
        return Action::Response(error_response(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request",
        ));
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

async fn execute_tool(
    env: &Env<'_>,
    name: &str,
    arguments: Option<Value>,
) -> Result<Value, (i64, String)> {
    match tools::call(env, name, arguments).await {
        Ok(text) => Ok(tool_result(text, false)),
        Err(tools::CallError::UnknownTool(name)) => Err((-32602, format!("Unknown tool: {name}"))),
        Err(tools::CallError::Failed(message)) => Ok(tool_result(message, true)),
    }
}

fn tool_response(id: Value, reply: Result<Value, (i64, String)>) -> Value {
    match reply {
        Ok(result) => success_response(id, result),
        Err((code, message)) => error_response(id, code, message),
    }
}

fn emit<W: Write>(stdout: &mut W, response: &Value) -> Result<(), CliError> {
    let bytes = serde_json::to_vec(response)
        .map_err(|error| CliError::Runtime(format!("could not encode MCP response: {error}")))?;
    emit_bytes(stdout, &bytes)
}

fn emit_bytes<W: Write>(stdout: &mut W, bytes: &[u8]) -> Result<(), CliError> {
    stdout
        .write_all(bytes)
        .and_then(|()| stdout.write_all(b"\n"))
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
