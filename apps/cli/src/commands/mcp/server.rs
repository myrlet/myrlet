//! Concurrent stdio MCP session loop, cancellation, and tool dispatch.

use std::collections::HashMap;
use std::future::Future;
use std::io::Write;
use std::pin::Pin;

use futures::stream::{FuturesUnordered, StreamExt};
use protocol::{
    error_response, request_key, success_response, tool_result, McpResponses, MCP_LIMIT_ERROR_CODE,
};
use serde_json::{json, Value};
use tokio::io::AsyncBufRead;
use tokio::sync::oneshot;

use super::super::Env;
use super::events;
use super::io::{diagnostic, emit, emit_bytes, LineRead, LineReader};
use super::protocol::{action_for_message, Action};
use super::tools;
use crate::CliError;

const REQUEST_CANCELLED_CODE: i64 = -32800;
const MAX_PENDING_CALLS: usize = 32;

type PendingFuture<'a> = Pin<Box<dyn Future<Output = (Vec<String>, Option<Vec<u8>>, bool)> + 'a>>;
type Cancellations = HashMap<String, Option<oneshot::Sender<()>>>;
type Step = (Action, Option<oneshot::Receiver<()>>);

/// Serve the MCP JSON-RPC loop until standard input closes and pending requests settle.
pub(in crate::commands) async fn serve<R: AsyncBufRead + Unpin, W: Write, E: Write>(
    reader: R,
    env: &Env<'_>,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    let mut reader = LineReader::new(reader);
    let mut pending: FuturesUnordered<PendingFuture<'_>> = FuturesUnordered::new();
    // Keep a cancelled id occupied until its future settles, including queued batch
    // calls. A cancellation must not create extra capacity or unregister a reused id.
    let mut cancellations: Cancellations = HashMap::new();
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
                let Some((batch, entries)) = decode_message_line(&line, stdout, stderr)? else {
                    continue;
                };
                let (keys, steps, cancels) = prepare_batch(entries, stderr, &mut cancellations);
                apply_cancels(cancels, &mut cancellations);
                if !steps.is_empty() {
                    pending.push(Box::pin(run_batch(env, batch, steps, keys)));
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

/// Decode one complete input line into batch entries, emitting protocol errors in place.
fn decode_message_line<W: Write, E: Write>(
    line: &[u8],
    stdout: &mut W,
    stderr: &mut E,
) -> Result<Option<(bool, Vec<Value>)>, CliError> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let message: Value = match serde_json::from_slice(line) {
        Ok(message) => message,
        Err(error) => {
            diagnostic(stderr, &format!("invalid JSON: {error}"));
            emit(stdout, &error_response(Value::Null, -32700, "Parse error"))?;
            return Ok(None);
        }
    };
    match message {
        Value::Array(entries) if entries.is_empty() => {
            diagnostic(stderr, "empty batch");
            emit(
                stdout,
                &error_response(Value::Null, -32600, "Invalid Request"),
            )?;
            Ok(None)
        }
        Value::Array(entries) if entries.len() > protocol::MCP_MAX_BATCH_ITEMS => {
            if let Some(bytes) = protocol::reject_mcp_batch(&entries) {
                emit_bytes(stdout, &bytes)?;
            }
            Ok(None)
        }
        Value::Array(entries) => Ok(Some((true, entries))),
        other => Ok(Some((false, vec![other]))),
    }
}

fn prepare_batch<E: Write>(
    entries: Vec<Value>,
    stderr: &mut E,
    cancellations: &mut Cancellations,
) -> (Vec<String>, Vec<Step>, Vec<Option<String>>) {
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
                    let error = error_response(
                        id.clone(),
                        MCP_LIMIT_ERROR_CODE,
                        "Too many pending calls or duplicate request id; request not executed",
                    );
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
    (keys, steps, cancels)
}

/// Register all calls first, then honor cancellation in either frame shape.
fn apply_cancels(cancels: Vec<Option<String>>, cancellations: &mut Cancellations) {
    for key in cancels.into_iter().flatten() {
        if let Some(sender) = cancellations.get_mut(&key).and_then(Option::take) {
            let _ = sender.send(());
        }
    }
}

async fn run_batch(
    env: &Env<'_>,
    batch: bool,
    steps: Vec<Step>,
    keys: Vec<String>,
) -> (Vec<String>, Option<Vec<u8>>, bool) {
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
            Action::ToolCall {
                id,
                name,
                arguments,
            } => {
                let reply = cancelable_tool(env, &name, arguments, cancel).await;
                tool_response(id, reply)
            }
            Action::None | Action::Cancel(_) => continue,
        };
        responses.push(response);
    }
    (keys, responses.finish(), initialized_now)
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
