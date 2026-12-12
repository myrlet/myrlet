//! Execution of Task reads and Owner coordination writes.

use std::io::Write;

use client::Client;
use protocol::{
    CancelTaskRequest, ControlOutcome, FinishTaskRequest, PendingTaskUpdate,
    TaskBundleImportRequest, TaskControlReply, TaskDefinition, TaskId, TaskListQuery,
    TaskReadResponse, TriggerTaskRequest,
};

use super::{new_key, read_json, render, runtime, runtime_idempotent};
use crate::args::{CreateCommand, TasksCommand, UpdateCommand};
use crate::output;
use crate::CliError;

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
    let read = client.get_task(&TaskId::new(id)).await.map_err(runtime)?;
    render(stdout, &read, json, |out| output::task_read(out, &read))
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
        title,
        prompt,
        routing,
        completion_policy,
        file,
    } = command
    else {
        return Err(CliError::Runtime(
            "internal error: non-Task update routed to Task execution".into(),
        ));
    };
    let task_id = TaskId::new(id);
    // `--file` carries any editable field as a JSON `PendingTaskUpdate`; the dedicated flags
    // override the same fields from the file.
    let mut update: PendingTaskUpdate = match file {
        Some(path) => read_json(&path)?,
        None => Default::default(),
    };
    if let Some(ids) = dependencies {
        update.dependencies = Some(ids.into_iter().map(TaskId::new).collect());
    }
    if space_id.is_some() {
        update.space_id = space_id;
    }
    if title.is_some() {
        update.title = title;
    }
    if prompt.is_some() {
        update.prompt = prompt;
    }
    // A routing edit is partial on the command line but the Hub replaces the stored routing
    // wholesale, so merge it onto the Task's current routing first.
    // A routing or completion-policy edit is partial on the command line but the Hub
    // replaces the stored routing/execution wholesale, so merge onto the Task's current state.
    if !routing.is_empty() || completion_policy.is_some() {
        let read = client.get_task(&task_id).await.map_err(runtime)?;
        let record = match read {
            TaskReadResponse::Full { task, .. } => task,
            TaskReadResponse::Related { .. } => {
                return Err(CliError::Runtime(
                    "the Task is not readable in full; this edit needs its current definition"
                        .to_string(),
                ))
            }
        };
        if !routing.is_empty() {
            let current = update.routing.clone().unwrap_or(record.task.routing);
            update.routing = Some(routing.apply_to(&current));
        }
        if let Some(policy) = completion_policy {
            let mut execution = update.execution.clone().unwrap_or(record.task.execution);
            execution.completion_policy = policy;
            update.execution = Some(execution);
        }
    }
    let key = idempotency_key.unwrap_or_else(new_key);
    let record = client
        .update_task(&key, &task_id, &update)
        .await
        .map_err(runtime)?;
    render(stdout, &record, json, |out| {
        output::task_record(out, &record)
    })
}

/// `create task --title <t> [--prompt <p>] [--space <id>] [--repeat]`: save a draft Task.
///
/// A draft is visible, editable, and cancellable but is never authorized for execution; it
/// is released only by an explicit `trigger`.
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
        repeat,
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
        tags: Vec::new(),
        title,
        prompt: prompt.unwrap_or_default(),
        input: None,
        expected_output: None,
        external_references: Vec::new(),
        routing: Default::default(),
        execution: Default::default(),
        repeat,
        metadata: serde_json::Map::new(),
    };
    let key = idempotency_key.unwrap_or_else(new_key);
    let record = client
        .create_draft(&key, &definition)
        .await
        .map_err(|error| runtime_idempotent(error, &key))?;
    render(stdout, &record, json, |out| {
        output::task_record(out, &record)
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
                .get_task_tree(&TaskId::new(id), direction, max_depth, limit)
                .await
                .map_err(runtime)?;
            render(stdout, &tree, json, |out| output::task_tree(out, &tree))
        }
        TasksCommand::Activity { id, after, limit } => {
            let page = client
                .get_task_activity(&TaskId::new(id), after, limit)
                .await
                .map_err(runtime)?;
            render(stdout, &page, json, |out| output::task_activity(out, &page))
        }
        TasksCommand::Eligibility { id } => {
            let eligibility = client
                .get_task_eligibility(&TaskId::new(id))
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
        } => {
            let definition = match (file, definition) {
                (Some(path), _) => read_json(&path)?,
                (None, Some(definition)) => *definition,
                (None, None) => {
                    return Err(CliError::Usage(
                        "submit requires --file or --title and --prompt".to_string(),
                    ))
                }
            };
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .create_task(&key, &definition)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            render(stdout, &record, json, |out| {
                output::task_record(out, &record)
            })
        }
        TasksCommand::Retry {
            id,
            idempotency_key,
        } => {
            let source_id = TaskId::new(id);
            let read = client.get_task(&source_id).await.map_err(runtime)?;
            let source = match read {
                TaskReadResponse::Full { task, .. } => task,
                TaskReadResponse::Related { .. } => {
                    return Err(CliError::Runtime(
                        "the source Task is not readable in full; a business retry needs its \
                         definition"
                            .to_string(),
                    ))
                }
            };
            // A retry repeats the source definition as a brand-new Task; it never touches
            // the source itself and always links back to it.
            let mut definition = source.task;
            definition.client_ref = None;
            definition.source_task_id = Some(source_id);
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .create_task(&key, &definition)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            render(stdout, &record, json, |out| {
                output::task_record(out, &record)
            })
        }
        TasksCommand::Import {
            file,
            idempotency_key,
        } => {
            let request: TaskBundleImportRequest = read_json(&file)?;
            let key = idempotency_key.unwrap_or_else(new_key);
            let response = client
                .import_bundle(&key, &request)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            render(stdout, &response, json, |out| {
                output::bundle_import(out, &response)
            })
        }
        TasksCommand::Trigger {
            id,
            idempotency_key,
        } => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let response = client
                .trigger_task(&key, &TaskId::new(id), &TriggerTaskRequest {})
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
                .cancel_task(&key, &TaskId::new(id), &request)
                .await
                .map_err(runtime)?;
            render(stdout, &record, json, |out| {
                output::task_record(out, &record)
            })
        }
        TasksCommand::Finish {
            id,
            idempotency_key,
        } => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .finish_task(&key, &TaskId::new(id), &FinishTaskRequest {})
                .await
                .map_err(runtime)?;
            render(stdout, &record, json, |out| {
                output::task_record(out, &record)
            })
        }
        TasksCommand::Take {
            id,
            idempotency_key,
        } => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .take_ownership(&key, &TaskId::new(id))
                .await
                .map_err(runtime)?;
            render(stdout, &record, json, |out| {
                output::task_record(out, &record)
            })
        }
        TasksCommand::Append { id, request } | TasksCommand::Close { id, request } => {
            let task_id = TaskId::new(id);
            let reply = client
                .control_task(&task_id, &request)
                .await
                .map_err(runtime)?;
            render(stdout, &reply, json, |out| {
                output::task_control(out, &reply)
            })?;
            control_exit(&reply)
        }
    }
}

/// An append that was not `accepted` exits nonzero; the reply is already printed.
fn control_exit(reply: &TaskControlReply) -> Result<(), CliError> {
    if reply.outcome == ControlOutcome::Accepted {
        return Ok(());
    }
    let mut message = format!(
        "{} was not accepted: {}",
        reply.operation.as_str(),
        output::control_outcome(reply)
    );
    if reply.outcome == ControlOutcome::Uncertain {
        message.push_str(&format!(
            "\nthe request may or may not have taken effect; repeat it with --request-id {}",
            reply.request_id
        ));
    }
    Err(CliError::Runtime(message))
}
