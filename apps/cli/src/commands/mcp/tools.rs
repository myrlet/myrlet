//! MCP tool argument validation and execution over the shared Hub client.
//!
//! Every tool uses the same credential selection and Hub authorization as its CLI
//! counterpart. A Hub or argument failure becomes a tool result with `isError: true`;
//! an unknown tool name is a JSON-RPC Invalid Params error instead.

use client::{Client, ClientError};
use protocol::{DocumentSlot, SpaceId, DOCUMENT_ID_RULE};
use serde::Deserialize;
use serde_json::Value;

use super::super::{authorize, new_key, runtime, runtime_idempotent, Env};
use super::schema;
use crate::CliError;

mod collab;
mod observe;
mod tasks;
mod worker;

/// A tool call failure: either an unknown name or a reported execution failure.
pub(super) enum CallError {
    UnknownTool(String),
    Failed(String),
}

/// Execute one named tool with its JSON arguments.
pub(super) async fn call(
    env: &Env<'_>,
    name: &str,
    arguments: Option<Value>,
) -> Result<String, CallError> {
    if !schema::contains(name) {
        return Err(CallError::UnknownTool(name.to_owned()));
    }
    let arguments = arguments.unwrap_or_else(|| serde_json::json!({}));
    if !arguments.is_object() {
        return Err(CallError::Failed(
            "tool arguments must be a JSON object".to_owned(),
        ));
    }
    let result = match name {
        "myrlet_list_tasks" => tasks::list_tasks(env, parse(arguments)).await,
        "myrlet_show_task" => tasks::show_task(env, parse(arguments)).await,
        "myrlet_submit_task" => tasks::submit_task(env, parse(arguments)).await,
        "myrlet_append_task" => tasks::append_task(env, parse(arguments)).await,
        "myrlet_close_task" => tasks::close_task(env, parse(arguments)).await,
        "myrlet_cancel_task" => tasks::cancel_task(env, parse(arguments)).await,
        "myrlet_retry_task" => tasks::retry_task(env, parse(arguments)).await,
        "myrlet_chat_post" => collab::chat_post(env, parse(arguments)).await,
        "myrlet_chat_list" => collab::chat_list(env, parse(arguments)).await,
        "myrlet_list_messages" => collab::list_messages(env, parse(arguments)).await,
        "myrlet_answer_message" => collab::answer_message(env, parse(arguments)).await,
        "myrlet_show_doc" => collab::show_doc(env, parse(arguments)).await,
        "myrlet_update_doc" => collab::update_doc(env, parse(arguments)).await,
        "myrlet_watch_attention" => observe::watch_attention(env, parse(arguments)).await,
        "myrlet_stats" => observe::stats(env, parse(arguments)).await,
        "myrlet_list_workers" => observe::list_workers(env, parse(arguments)).await,
        "myrlet_list_roles" => observe::list_roles(env, parse(arguments)).await,
        "myrlet_search" => search_tool(env, parse(arguments)).await,
        "myrlet_claim_task" => worker::claim_task(env, arguments).await,
        "myrlet_report_progress" => worker::report_progress(env, arguments).await,
        "myrlet_report_result" => worker::report_result(env, arguments).await,
        "myrlet_register_link" => worker::register_link(env, arguments).await,
        "myrlet_settle_task" => worker::settle_task(env, arguments).await,
        _ => unreachable!("schema and dispatch name lists must stay in sync"),
    };
    result.map_err(CallError::Failed)
}

fn parse<T: for<'de> Deserialize<'de>>(arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|error| format!("invalid arguments: {error}"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct SearchArgs {
    query: String,
    space_id: Option<String>,
    kind: Option<protocol::SearchKind>,
    limit: Option<u8>,
}

async fn search_tool(env: &Env<'_>, args: Result<SearchArgs, String>) -> Result<String, String> {
    let args = args?;
    let space = args.space_id.as_deref().map(parse_space).transpose()?;
    bounded_limit(args.limit.map(usize::from), 1, 100, "limit")?;
    let client = connect(env).await?;
    text(&hub(client
        .search(&args.query, space.as_ref(), args.kind, args.limit)
        .await)?)
}

fn cli_message(error: CliError) -> String {
    match error {
        CliError::Usage(message) | CliError::Runtime(message) => message,
        CliError::Timeout => "the operation timed out".to_owned(),
    }
}

async fn connect(env: &Env<'_>) -> Result<Client, String> {
    authorize(env, false).await.map_err(cli_message)
}

fn hub<T>(result: Result<T, ClientError>) -> Result<T, String> {
    result.map_err(|error| cli_message(runtime(error)))
}

fn hub_idempotent<T>(result: Result<T, ClientError>, key: &str) -> Result<T, String> {
    result.map_err(|error| cli_message(runtime_idempotent(error, key)))
}

fn text<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| format!("could not encode result: {error}"))
}

fn new_key_text() -> String {
    new_key()
}

fn random_request_id() -> String {
    format!("mcp_{}", uuid::Uuid::new_v4().simple())
}

fn parse_space(raw: &str) -> Result<SpaceId, String> {
    if !protocol::is_space_id(raw) {
        return Err(format!(
            "a Space ID must be an ASCII token of at most 64 characters, got {raw:?}"
        ));
    }
    Ok(SpaceId::new(raw))
}

fn parse_request_id(raw: Option<String>) -> Result<String, String> {
    match raw {
        Some(id) if !protocol::valid_control_request_id(&id) => {
            Err("request_id must be 1..=64 characters of [A-Za-z0-9_-]".to_owned())
        }
        Some(id) => Ok(id),
        None => Ok(random_request_id()),
    }
}

fn bounded_limit(limit: Option<usize>, min: usize, max: usize, name: &str) -> Result<(), String> {
    if let Some(limit) = limit {
        if !(min..=max).contains(&limit) {
            return Err(format!(
                "{name} must be between {min} and {max}, got {limit}"
            ));
        }
    }
    Ok(())
}

fn validate_doc_id(raw: &str) -> Result<(), String> {
    DocumentSlot::parse(raw)
        .map(|_| ())
        .ok_or_else(|| format!("{DOCUMENT_ID_RULE}, got {raw:?}"))
}
