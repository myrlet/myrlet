//! In-process execution of the shared MCP tool catalog against Hub state.
//!
//! Admin/OAuth tools run directly against the Hub store and service helpers with an Admin
//! management principal; Worker-execution tools live in [`worker`] and run with the
//! authenticated Worker principal. `mcp.mode` controls which tools are reachable.
//! Validation failures become `isError: true` tool results, matching the stdio MCP server.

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

pub(crate) fn coordinator() -> Coordinator {
    let scope = ADMIN_IDEMPOTENCY_SCOPE
        .try_with(|scope| scope.clone())
        .unwrap_or_else(|_| {
            // Unit tests call Admin helpers outside `call`. Production tool execution always
            // enters through `call`, which sets the credential or OAuth scope. Falling back
            // here in a release build would reopen one shared admin namespace.
            if cfg!(test) {
                store::access::IN_PROCESS_ADMIN_SCOPE.to_owned()
            } else {
                panic!("MCP admin tool call is missing its idempotency scope");
            }
        });
    Coordinator::admin_scope(scope)
}

/// Execute one named tool with its JSON arguments under `scope`.
///
/// `scope` is the non-secret Admin bearer credential id or OAuth subject principal.
pub(super) async fn call(
    state: &HubState,
    scope: &str,
    name: &str,
    arguments: Option<Value>,
) -> Result<String, CallError> {
    ADMIN_IDEMPOTENCY_SCOPE
        .scope(scope.to_owned(), call_in_scope(state, name, arguments))
        .await
}

async fn call_in_scope(
    state: &HubState,
    name: &str,
    arguments: Option<Value>,
) -> Result<String, CallError> {
    let tool = McpTool::parse(name).ok_or_else(|| CallError::UnknownTool(name.to_owned()))?;
    let arguments = arguments.unwrap_or_else(|| serde_json::json!({}));
    if !arguments.is_object() {
        return Err(CallError::Failed(
            "tool arguments must be a JSON object".to_owned(),
        ));
    }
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
            observe::watch_attention(state, parse_arguments(arguments)).await
        }
        McpTool::Stats => observe::stats(state, parse_arguments(arguments)).await,
        McpTool::ListWorkers => observe::list_workers(state, parse_arguments(arguments)).await,
        McpTool::ListRoles => observe::list_roles(state, parse_arguments(arguments)).await,
        McpTool::OwnerBrief => observe::owner_brief(state, parse_arguments(arguments)).await,
        _ => return Err(CallError::UnknownTool(name.to_owned())),
    };
    result.map_err(CallError::Failed)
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
    protocol::random_mcp_id("mcp_")
}
