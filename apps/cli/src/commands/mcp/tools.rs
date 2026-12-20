//! MCP tool argument validation and execution over the shared Hub client.
//!
//! Every tool uses the same credential selection and Hub authorization as its CLI
//! counterpart. A Hub or argument failure becomes a tool result with `isError: true`;
//! an unknown tool name is a JSON-RPC Invalid Params error instead.

use client::{Client, ClientError};
use protocol::{parse_arguments, McpTool, SearchArgs, SearchArguments};
use serde_json::Value;

use super::super::{authorize, new_key, runtime, runtime_idempotent, Env};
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
    let tool = McpTool::parse(name).ok_or_else(|| CallError::UnknownTool(name.to_owned()))?;
    let arguments = arguments.unwrap_or_else(|| serde_json::json!({}));
    if !arguments.is_object() {
        return Err(CallError::Failed(
            "tool arguments must be a JSON object".to_owned(),
        ));
    }
    let result = match tool {
        McpTool::ListTasks => tasks::list_tasks(env, parse_arguments(arguments)).await,
        McpTool::ShowTask => tasks::show_task(env, parse_arguments(arguments)).await,
        McpTool::SubmitTask => tasks::submit_task(env, parse_arguments(arguments)).await,
        McpTool::AppendTask => tasks::append_task(env, parse_arguments(arguments)).await,
        McpTool::CloseTask => tasks::close_task(env, parse_arguments(arguments)).await,
        McpTool::CancelTask => tasks::cancel_task(env, parse_arguments(arguments)).await,
        McpTool::RetryTask => tasks::retry_task(env, parse_arguments(arguments)).await,
        McpTool::ChatPost => collab::chat_post(env, parse_arguments(arguments)).await,
        McpTool::ChatList => collab::chat_list(env, parse_arguments(arguments)).await,
        McpTool::ListMessages => collab::list_messages(env, parse_arguments(arguments)).await,
        McpTool::AnswerMessage => collab::answer_message(env, parse_arguments(arguments)).await,
        McpTool::ShowDoc => collab::show_doc(env, parse_arguments(arguments)).await,
        McpTool::UpdateDoc => collab::update_doc(env, parse_arguments(arguments)).await,
        McpTool::WatchAttention => observe::watch_attention(env, parse_arguments(arguments)).await,
        McpTool::Stats => observe::stats(env, parse_arguments(arguments)).await,
        McpTool::ListWorkers => observe::list_workers(env, parse_arguments(arguments)).await,
        McpTool::ListRoles => observe::list_roles(env, parse_arguments(arguments)).await,
        McpTool::OwnerBrief => observe::owner_brief(env, parse_arguments(arguments)).await,
        McpTool::Search => search_tool(env, parse_arguments(arguments)).await,
        McpTool::ClaimTask => worker::claim_task(env, arguments).await,
        McpTool::ReportProgress => worker::report_progress(env, arguments).await,
        McpTool::ReportResult => worker::report_result(env, arguments).await,
        McpTool::RegisterLink => worker::register_link(env, arguments).await,
        McpTool::SettleTask => worker::settle_task(env, arguments).await,
    };
    result.map_err(CallError::Failed)
}

async fn search_tool(env: &Env<'_>, args: Result<SearchArgs, String>) -> Result<String, String> {
    let args = args?;
    let SearchArguments {
        query,
        space,
        kind,
        limit,
    } = args.into_parts()?;
    let client = connect(env).await?;
    text(&hub(client
        .search(&query, space.as_ref(), kind, limit.map(|n| n as u8))
        .await)?)
}

pub(super) fn cli_message(error: CliError) -> String {
    match error {
        CliError::Usage(message) | CliError::Runtime(message) => message,
        CliError::Timeout => "the operation timed out".to_owned(),
    }
}

pub(super) async fn connect(env: &Env<'_>) -> Result<Client, String> {
    authorize(env, false).await.map_err(cli_message)
}

pub(super) fn hub<T>(result: Result<T, ClientError>) -> Result<T, String> {
    result.map_err(|error| cli_message(runtime(error)))
}

pub(super) fn hub_idempotent<T>(result: Result<T, ClientError>, key: &str) -> Result<T, String> {
    result.map_err(|error| cli_message(runtime_idempotent(error, key)))
}

pub(super) fn text<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| format!("could not encode result: {error}"))
}

pub(super) fn new_key_text() -> String {
    new_key()
}
