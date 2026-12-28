//! Execution of Task reads and Owner Task management writes.

use std::io::Write;

use client::Client;
use protocol::{
    CancelTaskRequest, PendingTaskUpdate, TaskDefinition, TaskListQuery, TaskReadResponse,
    TaskRoutingUpdate, TriggerTaskRequest,
};

use super::{new_key, parse_task_id, read_json, render, runtime, runtime_idempotent};
use crate::args::{CreateCommand, TasksCommand, UpdateCommand};
use crate::output;
use crate::CliError;

mod control;

/// `list tasks`: global Task summaries with AND-combined filters.
pub(super) async fn list<W: Write>(
    client: &Client,
    query: TaskListQuery,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let page = client.list_tasks(&query).await.map_err(runtime)?;
    render(stdout, &page, json, |out| output::task_list(out, &page))
}

/// `show <task-id>`: one Task within the credential's visibility.
pub(super) async fn show<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let read = client
        .get_task(&parse_task_id(&id)?)
        .await
        .map_err(runtime)?;
    render(stdout, &read, json, |out| output::task_read(out, &read))
}

/// `show <task-id> --round <n>`: one Round with its latest Progress and Result.
pub(super) async fn show_round<W: Write>(
    client: &Client,
    id: String,
    number: u32,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let detail = client
        .round(&parse_task_id(&id)?, number)
        .await
        .map_err(runtime)?;
    render(stdout, &detail, json, |out| {
        output::round_detail(out, &detail)
    })
}

/// `update <task-id>`: partial edits merged onto the Task's current state.
pub(super) async fn update<W: Write>(
    client: &Client,
    command: UpdateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let UpdateCommand::Task {
        id,
        idempotency_key,
        dependencies,
        space_id,
        priority,
        title,
        prompt,
        handle,
        routing,
        completion_policy,
        file,
    } = command
    else {
        return Err(CliError::Runtime(
            "internal error: non-Task update routed to Task execution".into(),
        ));
    };
    let task_id = parse_task_id(&id)?;
    // `--file` carries any editable field as a JSON `PendingTaskUpdate`; the dedicated flags
    // override the same fields from the file.
    let mut update: PendingTaskUpdate = match file {
        Some(path) => read_json(&path)?,
        None => Default::default(),
    };
    update.dependencies = dependencies.or(update.dependencies);
    update.space_id = space_id.or(update.space_id);
    update.priority = priority.or(update.priority);
    update.title = title.or(update.title);
    update.prompt = prompt.or(update.prompt);
    if let Some(handle) = handle {
        update.handle = Some(handle);
    }
    merge_routing(&mut update, *routing);
    if completion_policy.is_some() {
        update.execution.get_or_insert_default().completion_policy = completion_policy;
    }
    let key = idempotency_key.unwrap_or_else(new_key);
    let record = client
        .update_task(&key, &task_id, &update)
        .await
        .map_err(|error| runtime_idempotent(error, &key))?;
    render(stdout, &record, json, |out| {
        output::task_receipt(out, &record)
    })
}

/// Overlay dedicated routing flags onto any routing patch already read from `--file`.
fn merge_routing(update: &mut PendingTaskUpdate, routing: TaskRoutingUpdate) {
    if routing == TaskRoutingUpdate::default() {
        return;
    }
    let patch = update.routing.get_or_insert_default();
    if routing.required_capabilities.is_some() {
        patch.required_capabilities = routing.required_capabilities;
    }
    if routing.preferred_worker_id.is_some() {
        patch.preferred_worker_id = routing.preferred_worker_id;
    }
    if routing.preferred_executor_kind.is_some() {
        patch.preferred_executor_kind = routing.preferred_executor_kind;
    }
    if routing.preferred_executor_name.is_some() {
        patch.preferred_executor_name = routing.preferred_executor_name;
    }
}

/// `create task --title <t> [--prompt <p>] [--space <id>]`: save a draft Task.
pub(super) async fn create_draft<W: Write>(
    client: &Client,
    command: CreateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let CreateCommand::Task {
        idempotency_key,
        title,
        prompt,
        space_id,
        priority,
    } = command
    else {
        return Err(CliError::Runtime(
            "internal error: non-Task create routed to Task execution".into(),
        ));
    };
    let definition = TaskDefinition {
        client_ref: None,
        parent_task_id: None,
        source_task_id: None,
        dependencies: Vec::new(),
        space_id: space_id.unwrap_or_else(protocol::default_space_id),
        priority,
        tags: Vec::new(),
        title,
        prompt: prompt.unwrap_or_default(),
        input: None,
        expected_output: None,
        external_references: Vec::new(),
        routing: Default::default(),
        execution: Default::default(),
        metadata: serde_json::Map::new(),
        role: None,
        handle: None,
        presence: Default::default(),
    };
    let key = idempotency_key.unwrap_or_else(new_key);
    let record = client
        .create_draft(&key, &definition)
        .await
        .map_err(|error| runtime_idempotent(error, &key))?;
    render(stdout, &record, json, |out| {
        output::task_receipt(out, &record)
    })
}

/// `tree`, `activity`, `eligibility`, `submit`, `import`, `retry`, `cancel`, `finish`, `take`.
pub(super) async fn coordinate<W: Write>(
    client: &Client,
    command: TasksCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        TasksCommand::Tree {
            id,
            direction,
            max_depth,
            limit,
        } => {
            let tree = client
                .get_task_tree(&parse_task_id(&id)?, direction, max_depth, limit)
                .await
                .map_err(runtime)?;
            render(stdout, &tree, json, |out| output::task_tree(out, &tree))
        }
        TasksCommand::Activity { id, after, limit } => {
            let page = client
                .get_task_activity(&parse_task_id(&id)?, after, limit)
                .await
                .map_err(runtime)?;
            render(stdout, &page, json, |out| output::task_activity(out, &page))
        }
        TasksCommand::Rounds { id, after, limit } => {
            let page = client
                .rounds(&parse_task_id(&id)?, after, limit)
                .await
                .map_err(runtime)?;
            render(stdout, &page, json, |out| output::round_list(out, &page))
        }
        TasksCommand::Eligibility { id } => {
            let eligibility = client
                .get_task_eligibility(&parse_task_id(&id)?)
                .await
                .map_err(runtime)?;
            render(stdout, &eligibility, json, |out| {
                output::task_eligibility(out, &eligibility)
            })
        }
        TasksCommand::Submit {
            file,
            idempotency_key,
            definition,
            role,
            handle,
            priority,
        } => {
            let mut definition = match (file, definition) {
                (Some(path), _) => read_json(&path)?,
                (None, Some(definition)) => *definition,
                (None, None) => {
                    return Err(CliError::Usage(
                        "submit requires --file or --title and --prompt".to_string(),
                    ))
                }
            };
            if let Some(role) = role {
                definition.role = Some(role);
            }
            if let Some(handle) = handle {
                definition.handle = Some(handle);
            }
            if let Some(priority) = priority {
                definition.priority = priority;
                definition.presence.priority = true;
            }
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .create_task(&key, &definition)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            render(stdout, &record, json, |out| {
                output::task_receipt(out, &record)
            })
        }
        TasksCommand::Retry {
            id,
            idempotency_key,
        } => {
            let source_id = parse_task_id(&id)?;
            let TaskReadResponse::Full { task: source, .. } =
                client.get_task(&source_id).await.map_err(runtime)?;
            // A retry repeats the source definition as a brand-new Task; it never touches
            // the source itself and always links back to it.
            let mut definition = source.task;
            definition.client_ref = None;
            definition.source_task_id = Some(source_id);
            definition.role = None;
            definition.handle = None;
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .create_task(&key, &definition)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            render(stdout, &record, json, |out| {
                output::task_receipt(out, &record)
            })
        }
        TasksCommand::Import {
            file,
            variables,
            dry_run,
            idempotency_key,
        } => {
            if dry_run {
                return Err(CliError::Runtime(
                    "internal error: a dry-run import must not reach Hub dispatch".into(),
                ));
            }
            super::bundle::import(client, file, variables, idempotency_key, json, stdout).await
        }
        TasksCommand::Trigger {
            id,
            idempotency_key,
        } => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let response = client
                .trigger_task(&key, &parse_task_id(&id)?, &TriggerTaskRequest {})
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            render(stdout, &response, json, |out| {
                output::task_trigger(out, &response)
            })
        }
        TasksCommand::Cancel {
            id,
            idempotency_key,
            reason,
        } => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let request = CancelTaskRequest { reason };
            let record = client
                .cancel_task(&key, &parse_task_id(&id)?, &request)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            render(stdout, &record, json, |out| {
                output::task_receipt(out, &record)
            })
        }
        TasksCommand::Take {
            id,
            idempotency_key,
        } => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .take_ownership(&key, &parse_task_id(&id)?)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            render(stdout, &record, json, |out| {
                output::task_receipt(out, &record)
            })
        }
        TasksCommand::Append {
            id,
            request,
            wait,
            timeout_seconds,
        } => control::append(client, id, request, wait, timeout_seconds, json, stdout).await,
        TasksCommand::Pause { id, request } | TasksCommand::Close { id, request } => {
            control::send(client, id, request, json, stdout).await
        }
    }
}
