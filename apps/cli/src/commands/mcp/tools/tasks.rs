//! Task listing, reading, submission, live control, cancellation, and retry tools.

use protocol::{
    CancelTaskRequest, ControlOutcome, Dependency, RoleName, TaskControlReply, TaskControlRequest,
    TaskDefinition, TaskDefinitionPresence, TaskHandle, TaskId, TaskListQuery, TaskPriority,
    TaskStatus, WorkerId,
};
use serde::Deserialize;
use serde_json::Value;

use super::{
    bounded_limit, connect, hub, hub_idempotent, new_key_text, parse_request_id, parse_space, text,
};
use crate::commands::Env;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ListTasksArgs {
    limit: Option<usize>,
    status: Option<TaskStatus>,
    parent_task_id: Option<TaskId>,
    space_id: Option<String>,
    claimed_worker_id: Option<WorkerId>,
    owner_worker_id: Option<WorkerId>,
    archived: Option<String>,
    cursor: Option<String>,
}

pub(super) async fn list_tasks(
    env: &Env<'_>,
    args: Result<ListTasksArgs, String>,
) -> Result<String, String> {
    let args = args?;
    bounded_limit(args.limit, 1, 2000, "limit")?;
    let archived = match args.archived.as_deref() {
        None => protocol::TaskArchiveFilter::Include,
        Some(raw) => protocol::TaskArchiveFilter::parse(raw)
            .ok_or_else(|| "archived must be include, exclude, or only".to_owned())?,
    };
    let query = TaskListQuery {
        status: args.status,
        parent_task_id: args.parent_task_id,
        space_id: args.space_id.as_deref().map(parse_space).transpose()?,
        claimed_worker_id: args.claimed_worker_id,
        owner_worker_id: args.owner_worker_id,
        archived,
        limit: args.limit,
        cursor: args.cursor,
    };
    let client = connect(env).await?;
    text(&hub(client.list_tasks(&query).await)?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ShowTaskArgs {
    task_id: TaskId,
}

pub(super) async fn show_task(
    env: &Env<'_>,
    args: Result<ShowTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let client = connect(env).await?;
    text(&hub(client.get_task(&args.task_id).await)?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct SubmitTaskArgs {
    title: String,
    prompt: Option<String>,
    role: Option<RoleName>,
    handle: Option<TaskHandle>,
    priority: Option<TaskPriority>,
    parent_task_id: Option<TaskId>,
    source_task_id: Option<TaskId>,
    #[serde(default)]
    depends_on: Vec<TaskId>,
    #[serde(default)]
    depends_on_idle: Vec<TaskId>,
    space_id: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    capabilities: Option<Vec<String>>,
    input: Option<Value>,
    expected_output: Option<Value>,
    #[serde(default)]
    external_references: Vec<String>,
    preferred_worker_id: Option<WorkerId>,
    preferred_executor_kind: Option<protocol::ExecutorKind>,
    preferred_executor_name: Option<String>,
    preferred_model: Option<String>,
    timeout_seconds: Option<u64>,
    completion_policy: Option<protocol::CompletionPolicy>,
    idempotency_key: Option<String>,
}

pub(super) async fn submit_task(
    env: &Env<'_>,
    args: Result<SubmitTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let presence = TaskDefinitionPresence {
        space_id: args.space_id.is_some(),
        priority: args.priority.is_some(),
        routing_required_capabilities: args.capabilities.is_some(),
        routing_preferred_worker_id: args.preferred_worker_id.is_some(),
        routing_preferred_executor_kind: args.preferred_executor_kind.is_some(),
        routing_preferred_executor_name: args.preferred_executor_name.is_some(),
        execution_preferred_model: args.preferred_model.is_some(),
        execution_timeout_seconds: args.timeout_seconds.is_some(),
        execution_completion_policy: args.completion_policy.is_some(),
        execution_parameters: false,
    };
    let definition = TaskDefinition {
        kind: Default::default(),
        client_ref: None,
        parent_task_id: args.parent_task_id,
        source_task_id: args.source_task_id,
        dependencies: args
            .depends_on
            .into_iter()
            .map(Dependency::finished)
            .chain(args.depends_on_idle.into_iter().map(Dependency::idle))
            .collect(),
        space_id: match args.space_id.as_deref() {
            Some(raw) => parse_space(raw)?,
            None => protocol::default_space_id(),
        },
        priority: args.priority.unwrap_or_default(),
        tags: args.tags,
        title: args.title,
        prompt: args.prompt.unwrap_or_default(),
        input: args.input,
        expected_output: args.expected_output,
        external_references: args.external_references,
        routing: protocol::TaskRouting {
            required_capabilities: args.capabilities.unwrap_or_default(),
            preferred_worker_id: args.preferred_worker_id,
            preferred_executor_kind: args.preferred_executor_kind,
            preferred_executor_name: args.preferred_executor_name,
        },
        execution: protocol::TaskExecution {
            preferred_model: args.preferred_model,
            timeout_seconds: args.timeout_seconds,
            completion_policy: args.completion_policy.unwrap_or_default(),
            parameters: serde_json::Map::new(),
        },
        metadata: serde_json::Map::new(),
        role: args.role,
        handle: args.handle,
        presence,
    };
    let key = args.idempotency_key.unwrap_or_else(new_key_text);
    let client = connect(env).await?;
    let receipt = hub_idempotent(client.create_task(&key, &definition).await, &key)?;
    text(&receipt)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct AppendTaskArgs {
    task_id: TaskId,
    message: String,
    request_id: Option<String>,
    after_round: Option<u32>,
}

pub(super) async fn append_task(
    env: &Env<'_>,
    args: Result<AppendTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let request = TaskControlRequest::Append {
        request_id: parse_request_id(args.request_id)?,
        message: args.message,
        after_round: args.after_round,
    };
    request.validate().map_err(|error| error.to_string())?;
    let client = connect(env).await?;
    control_outcome(hub(client.control_task(&args.task_id, &request).await)?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct CloseTaskArgs {
    task_id: TaskId,
    request_id: Option<String>,
}

pub(super) async fn close_task(
    env: &Env<'_>,
    args: Result<CloseTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let request = TaskControlRequest::Close {
        request_id: parse_request_id(args.request_id)?,
    };
    request.validate().map_err(|error| error.to_string())?;
    let client = connect(env).await?;
    control_outcome(hub(client.control_task(&args.task_id, &request).await)?)
}

fn control_outcome(reply: TaskControlReply) -> Result<String, String> {
    let encoded = text(&reply)?;
    if reply.outcome == ControlOutcome::Accepted {
        Ok(encoded)
    } else {
        Err(encoded)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct CancelTaskArgs {
    task_id: TaskId,
    reason: Option<String>,
    idempotency_key: Option<String>,
}

pub(super) async fn cancel_task(
    env: &Env<'_>,
    args: Result<CancelTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let key = args.idempotency_key.unwrap_or_else(new_key_text);
    let request = CancelTaskRequest {
        reason: args.reason,
    };
    let client = connect(env).await?;
    let receipt = hub_idempotent(
        client.cancel_task(&key, &args.task_id, &request).await,
        &key,
    )?;
    text(&receipt)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct RetryTaskArgs {
    task_id: TaskId,
    idempotency_key: Option<String>,
}

pub(super) async fn retry_task(
    env: &Env<'_>,
    args: Result<RetryTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let client = connect(env).await?;
    let read = hub(client.get_task(&args.task_id).await)?;
    let source =
        match read {
            protocol::TaskReadResponse::Full { task, .. } => task,
            protocol::TaskReadResponse::Related { .. } => return Err(
                "the source Task is not readable in full; a business retry needs its definition"
                    .to_owned(),
            ),
        };
    if source.task.kind == protocol::TaskKind::Coordination {
        return Err("retry requires an execution task".to_owned());
    }
    let mut definition = source.task;
    definition.client_ref = None;
    definition.source_task_id = Some(args.task_id);
    definition.role = None;
    definition.handle = None;
    let key = args.idempotency_key.unwrap_or_else(new_key_text);
    let receipt = hub_idempotent(client.create_task(&key, &definition).await, &key)?;
    text(&receipt)
}
