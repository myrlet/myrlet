//! In-process execution of the shared MCP tool catalog against Hub state.
//!
//! Admin/OAuth tools run directly against the Hub store and service helpers with an Admin
//! coordination principal; Worker-execution tools live in [`worker`] and run with the
//! authenticated Worker principal. `mcp.mode` controls which tools are reachable.
//! Validation failures become `isError: true` tool results, matching the stdio MCP server.

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use store::access::Coordinator;

use crate::error::ApiError;
use crate::state::HubState;

mod collab;
mod observe;
mod search;
mod tasks;
pub(super) mod worker;

/// A tool call failure: unknown name or reported execution failure.
pub(super) enum CallError {
    UnknownTool(String),
    Failed(String),
}

pub(crate) fn coordinator() -> Coordinator {
    Coordinator::Admin
}

/// Execute one named tool with its JSON arguments.
pub(super) async fn call(
    state: &HubState,
    name: &str,
    arguments: Option<Value>,
) -> Result<String, CallError> {
    if !protocol::mcp_tool_exists(name) {
        return Err(CallError::UnknownTool(name.to_owned()));
    }
    let arguments = arguments.unwrap_or_else(|| serde_json::json!({}));
    if !arguments.is_object() {
        return Err(CallError::Failed(
            "tool arguments must be a JSON object".to_owned(),
        ));
    }
    let result = match name {
        "myrlet_list_tasks" => tasks::list_tasks(state, parse(arguments)).await,
        "myrlet_show_task" => tasks::show_task(state, parse(arguments)).await,
        "myrlet_submit_task" => tasks::submit_task(state, parse(arguments)).await,
        "myrlet_append_task" => tasks::append_task(state, parse(arguments)).await,
        "myrlet_close_task" => tasks::close_task(state, parse(arguments)).await,
        "myrlet_cancel_task" => tasks::cancel_task(state, parse(arguments)).await,
        "myrlet_retry_task" => tasks::retry_task(state, parse(arguments)).await,
        "myrlet_chat_post" => collab::chat_post(state, parse(arguments)).await,
        "myrlet_chat_list" => collab::chat_list(state, parse(arguments)).await,
        "myrlet_list_messages" => collab::list_messages(state, parse(arguments)).await,
        "myrlet_answer_message" => collab::answer_message(state, parse(arguments)).await,
        "myrlet_show_doc" => collab::show_doc(state, parse(arguments)).await,
        "myrlet_update_doc" => collab::update_doc(state, parse(arguments)).await,
        "myrlet_watch_attention" => observe::watch_attention(state, parse(arguments)).await,
        "myrlet_stats" => observe::stats(state, parse(arguments)).await,
        "myrlet_list_workers" => observe::list_workers(state, parse(arguments)).await,
        "myrlet_list_roles" => observe::list_roles(state, parse(arguments)).await,
        "myrlet_search" => search::search(state, parse(arguments)).await,
        _ => unreachable!("the shared schema and dispatch name lists must stay in sync"),
    };
    result.map_err(CallError::Failed)
}

fn parse<T: DeserializeOwned>(arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|error| format!("invalid arguments: {error}"))
}

pub(super) fn api(error: ApiError) -> String {
    error.client_message().to_owned()
}

fn store<T>(result: Result<T, store::StoreError>) -> Result<T, String> {
    result.map_err(|error| api(ApiError::from(error)))
}

fn text<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| format!("could not encode result: {error}"))
}

pub(super) fn new_key() -> String {
    format!("mcp_{}", uuid::Uuid::new_v4().simple())
}

fn random_request_id() -> String {
    format!("mcp_{}", uuid::Uuid::new_v4().simple())
}

pub(super) fn parse_space(raw: &str) -> Result<protocol::SpaceId, String> {
    if !protocol::is_space_id(raw) {
        return Err(format!(
            "a Space ID must be an ASCII token of at most 64 characters, got {raw:?}"
        ));
    }
    Ok(protocol::SpaceId::new(raw))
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

pub(super) fn validate_doc_id(raw: &str) -> Result<(), String> {
    protocol::DocumentSlot::parse(raw)
        .map(|_| ())
        .ok_or_else(|| format!("{}, got {raw:?}", protocol::DOCUMENT_ID_RULE))
}
