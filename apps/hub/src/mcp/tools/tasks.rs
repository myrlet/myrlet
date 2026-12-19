//! Task listing, reading, submission, live control, cancellation, and retry tools.

use protocol::{
    CancelTaskRequest, ControlOutcome, Dependency, RoleName, TaskControlReply, TaskControlRequest,
    TaskDefinition, TaskDefinitionPresence, TaskHandle, TaskId, TaskListQuery, TaskPriority,
    TaskReadResponse, TaskStatus, WorkerId,
};
use serde::Deserialize;
use serde_json::Value;

use super::{api, bounded_limit, coordinator, new_key, parse_request_id, parse_space, store, text};
use crate::http::freshness::TaskFreshness;
use crate::http::query::DEFAULT_TASK_LIST_LIMIT;
use crate::state::{now_ms, HubState};
use crate::wakeup::request_wakeup;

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
    state: &HubState,
    args: Result<ListTasksArgs, String>,
) -> Result<String, String> {
    let args = args?;
    bounded_limit(args.limit, 1, 2_000, "limit")?;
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
        limit: Some(args.limit.unwrap_or(DEFAULT_TASK_LIST_LIMIT)),
        cursor: args.cursor,
    };
    let mut page = store(state.store.list_tasks(query).await)?;
    let freshness = TaskFreshness::capture(state);
    for task in &mut page.tasks {
        freshness.apply_summary(task);
    }
    text(&page)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ShowTaskArgs {
    task_id: TaskId,
}

pub(super) async fn show_task(
    state: &HubState,
    args: Result<ShowTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let task = store(state.store.get_task(args.task_id).await)?;
    let read = TaskReadResponse::Full {
        task,
        related: Vec::new(),
        related_truncated: false,
    };
    let read = TaskFreshness::capture(state).apply_read(read);
    text(&read)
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
    state: &HubState,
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
    let key = args.idempotency_key.unwrap_or_else(new_key);
    let (record, events, _) = store(
        state
            .store
            .create_task(key, definition, coordinator(), now_ms())
            .await,
    )?;
    state.publish_events(events);
    let eligible = record.status == Some(TaskStatus::Queued);
    if eligible {
        request_wakeup(state);
    }
    // The CLI client returns only the Task receipt from `POST /v1/tasks`.
    text(&record)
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
    state: &HubState,
    args: Result<AppendTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let request = TaskControlRequest::Append {
        request_id: parse_request_id(args.request_id)?,
        message: args.message,
        after_round: args.after_round,
    };
    let reply = crate::http::control::control_task(state, coordinator(), args.task_id, request)
        .await
        .map_err(api)?;
    control_outcome(reply)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct CloseTaskArgs {
    task_id: TaskId,
    request_id: Option<String>,
}

pub(super) async fn close_task(
    state: &HubState,
    args: Result<CloseTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let request = TaskControlRequest::Close {
        request_id: parse_request_id(args.request_id)?,
    };
    let reply = crate::http::control::control_task(state, coordinator(), args.task_id, request)
        .await
        .map_err(api)?;
    control_outcome(reply)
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
    state: &HubState,
    args: Result<CancelTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let key = args.idempotency_key.unwrap_or_else(new_key);
    let request = CancelTaskRequest {
        reason: args.reason,
    };
    let receipt = crate::http::tasks::cancel_task_authorized(
        state,
        key,
        args.task_id,
        request,
        coordinator(),
    )
    .await
    .map_err(api)?;
    text(&receipt)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct RetryTaskArgs {
    task_id: TaskId,
    idempotency_key: Option<String>,
}

pub(super) async fn retry_task(
    state: &HubState,
    args: Result<RetryTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let source = store(state.store.get_task(args.task_id.clone()).await)?;
    if source.task.kind == protocol::TaskKind::Coordination {
        return Err("retry requires an execution task".to_owned());
    }
    let mut definition = source.task;
    definition.client_ref = None;
    definition.source_task_id = Some(args.task_id);
    definition.role = None;
    definition.handle = None;
    let key = args.idempotency_key.unwrap_or_else(new_key);
    let (receipt, events, _) = store(
        state
            .store
            .create_task(key, definition, coordinator(), now_ms())
            .await,
    )?;
    state.publish_events(events);
    if receipt.status == Some(TaskStatus::Queued) {
        request_wakeup(state);
    }
    text(&receipt)
}
