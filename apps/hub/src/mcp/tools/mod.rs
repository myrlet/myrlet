//! In-process execution of the shared MCP tool catalog against Hub state.
//!
//! Admin/OAuth tools run directly against the Hub store and service helpers with an Admin
//! management principal; Worker-execution tools live in [`worker`] and run with the
//! authenticated Worker principal. `mcp.mode` controls which tools are reachable.
//! Validation failures become `isError: true` tool results, matching the stdio MCP server.

use std::future::Future;

use protocol::{parse_arguments, McpTool};
use serde::Serialize;
use serde_json::Value;
use store::access::Coordinator;

use crate::error::ApiError;
use crate::state::HubState;

mod collab;
mod observe;
mod tasks;
pub(super) mod worker;

/// A tool call failure: unknown name or reported execution failure.
pub(super) enum CallError {
    UnknownTool(String),
    Failed(String),
}

tokio::task_local! {
    static ADMIN_IDEMPOTENCY_SCOPE: String;
}

fn scoped_coordinator() -> Result<Coordinator, String> {
    match ADMIN_IDEMPOTENCY_SCOPE.try_with(|scope| Coordinator::admin_scope(scope.clone())) {
        Ok(caller) => Ok(caller),
        // Unit tests also invoke helpers directly, outside the scoped tool dispatcher.
        #[cfg(test)]
        Err(_) => Ok(coordinator()),
        #[cfg(not(test))]
        Err(_) => Err("MCP admin tool call is missing its idempotency scope".to_owned()),
    }
}

#[cfg(test)]
pub(crate) fn coordinator() -> Coordinator {
    Coordinator::admin_scope(store::access::IN_PROCESS_ADMIN_SCOPE.to_owned())
}

/// Execute one named tool with its JSON arguments under `scope`.
///
/// `scope` is the non-secret Admin bearer credential id or OAuth subject principal.
pub(super) async fn call<Fut: Future<Output = Result<(), String>>>(
    state: &HubState,
    scope: &str,
    name: &str,
    arguments: Option<Value>,
    revalidate: impl Fn() -> Fut,
) -> Result<String, CallError> {
    ADMIN_IDEMPOTENCY_SCOPE
        .scope(
            scope.to_owned(),
            call_in_scope(state, name, arguments, revalidate),
        )
        .await
}

async fn call_in_scope<Fut: Future<Output = Result<(), String>>>(
    state: &HubState,
    name: &str,
    arguments: Option<Value>,
    revalidate: impl Fn() -> Fut,
) -> Result<String, CallError> {
    let tool = McpTool::parse(name).ok_or_else(|| CallError::UnknownTool(name.to_owned()))?;
    let arguments = argument_object(arguments)?;
    let result = match tool {
        McpTool::ListTasks => tasks::list_tasks(state, parse_arguments(arguments)).await,
        McpTool::ShowTask => tasks::show_task(state, parse_arguments(arguments)).await,
        McpTool::SubmitTask => tasks::submit_task(state, parse_arguments(arguments)).await,
        McpTool::AppendTask => tasks::append_task(state, parse_arguments(arguments)).await,
        McpTool::CloseTask => tasks::close_task(state, parse_arguments(arguments)).await,
        McpTool::CancelTask => tasks::cancel_task(state, parse_arguments(arguments)).await,
        McpTool::RetryTask => tasks::retry_task(state, parse_arguments(arguments)).await,
        McpTool::ChatPost => collab::chat_post(state, parse_arguments(arguments)).await,
        McpTool::ChatList => collab::chat_list(state, parse_arguments(arguments)).await,
        McpTool::ListMessages => collab::list_messages(state, parse_arguments(arguments)).await,
        McpTool::AnswerMessage => collab::answer_message(state, parse_arguments(arguments)).await,
        McpTool::ShowDoc => collab::show_doc(state, parse_arguments(arguments)).await,
        McpTool::UpdateDoc => collab::update_doc(state, parse_arguments(arguments)).await,
        McpTool::WatchAttention => {
            observe::watch_attention(state, parse_arguments(arguments), revalidate).await
        }
        McpTool::Stats => observe::stats(state, parse_arguments(arguments)).await,
        McpTool::ListWorkers => observe::list_workers(state, parse_arguments(arguments)).await,
        McpTool::ListRoles => observe::list_roles(state, parse_arguments(arguments)).await,
        McpTool::OwnerBrief => observe::owner_brief(state, parse_arguments(arguments)).await,
        _ => return Err(CallError::UnknownTool(name.to_owned())),
    };
    result.map_err(CallError::Failed)
}

fn argument_object(arguments: Option<Value>) -> Result<Value, CallError> {
    let arguments = arguments.unwrap_or_else(|| serde_json::json!({}));
    if !arguments.is_object() {
        return Err(CallError::Failed(
            "tool arguments must be a JSON object".to_owned(),
        ));
    }
    Ok(arguments)
}

pub(super) fn api(error: ApiError) -> String {
    error.client_message().to_owned()
}

fn store<T>(result: Result<T, store::StoreError>) -> Result<T, String> {
    result.map_err(store_error)
}

fn store_error(error: store::StoreError) -> String {
    api(ApiError::from(error))
}

fn text<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| format!("could not encode result: {error}"))
}

pub(super) fn new_key() -> String {
    protocol::random_mcp_id("mcp_")
}

#[test]
fn tool_arguments_default_only_when_omitted() {
    use serde_json::json;

    assert_eq!(argument_object(None).ok(), Some(json!({})));
    let object = json!({"space": "example"});
    assert_eq!(argument_object(Some(object.clone())).ok(), Some(object));
    for invalid in [Value::Null, json!([]), json!(""), json!(false), json!(0)] {
        assert!(matches!(
            argument_object(Some(invalid)),
            Err(CallError::Failed(message)) if message == "tool arguments must be a JSON object"
        ));
    }
}
