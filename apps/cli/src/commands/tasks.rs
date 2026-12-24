//! Execution of Task reads and Owner coordination writes.

use std::io::Write;

use client::Client;
use protocol::{
    CancelTaskRequest, ControlOutcome, PendingTaskUpdate, TaskControlReply, TaskDefinition, TaskId,
    TaskListQuery, TaskReadResponse, TriggerTaskRequest,
};

use super::{new_key, parse_task_id, read_json, render, runtime, runtime_idempotent};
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
    if let Some(dependencies) = dependencies {
        update.dependencies = Some(dependencies);
    }
    if space_id.is_some() {
        update.space_id = space_id;
    }
    if priority.is_some() {
        update.priority = priority;
    }
    if title.is_some() {
        update.title = title;
    }
    if prompt.is_some() {
        update.prompt = prompt;
    }
    if let Some(handle) = handle {
        update.handle = Some(handle);
    }
    if *routing != protocol::TaskRoutingUpdate::default() {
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
        kind: Default::default(),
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
            if source.task.kind == protocol::TaskKind::Coordination {
                return Err(CliError::Usage("retry requires an execution task".into()));
            }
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
        } => {
            let task_id = parse_task_id(&id)?;
            let reply = match super::control_retry::send_append(client, &task_id, &request).await {
                Ok(reply) => reply,
                // With --wait an ambiguous control failure is a machine-readable
                // `uncertain` outcome: the message may or may not have been applied.
                Err(error) if wait => {
                    let receipt = output::AppendWaitReceipt {
                        task_id: task_id.to_string(),
                        request_id: request.request_id().to_owned(),
                        outcome: output::AppendOutcome::Uncertain,
                        round: None,
                        reason: Some(error.to_string()),
                    };
                    output::append_wait(stdout, &receipt, json)
                        .map_err(|error| CliError::Runtime(error.to_string()))?;
                    return Err(CliError::Runtime(format!(
                        "the control request outcome is uncertain; repeat it with --request-id {}",
                        request.request_id()
                    )));
                }
                Err(error) => return Err(runtime(error)),
            };
            validate_control_reply(&reply, &task_id, &request)?;
            if wait && reply.outcome == ControlOutcome::Accepted {
                return append_wait(client, &task_id, &reply, timeout_seconds, json, stdout).await;
            }
            render(stdout, &reply, json, |out| {
                output::task_control(out, &reply)
            })?;
            control_exit(&reply, request.after_round(), &task_id)
        }
        TasksCommand::Pause { id, request } => {
            let task_id = parse_task_id(&id)?;
            let reply = client
                .control_task(&task_id, &request)
                .await
                .map_err(runtime)?;
            validate_control_reply(&reply, &task_id, &request)?;
            render(stdout, &reply, json, |out| {
                output::task_control(out, &reply)
            })?;
            control_exit(&reply, None, &task_id)
        }
        TasksCommand::Close { id, request } => {
            let task_id = parse_task_id(&id)?;
            let reply = client
                .control_task(&task_id, &request)
                .await
                .map_err(runtime)?;
            validate_control_reply(&reply, &task_id, &request)?;
            render(stdout, &reply, json, |out| {
                output::task_control(out, &reply)
            })?;
            control_exit(&reply, None, &task_id)
        }
    }
}

/// `append --wait`: correlate the one accepted input with the Round it actually affects.
///
/// A single control call precedes this; the message is never replayed. The result is one
/// `AppendWaitReceipt` object (or human lines) on `stdout`, and a proven `settled` Round is the
/// only zero exit.
async fn append_wait<W: Write>(
    client: &Client,
    task_id: &TaskId,
    reply: &TaskControlReply,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let result = super::watch::wait_for_append(
        client,
        task_id,
        &reply.request_id,
        reply.round_number,
        reply.starts_round,
        timeout_seconds,
    )
    .await?;
    let receipt = output::AppendWaitReceipt {
        task_id: task_id.to_string(),
        request_id: reply.request_id.clone(),
        outcome: result.outcome,
        round: result.round_number,
        reason: result.reason.clone(),
    };
    output::append_wait(stdout, &receipt, json)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    if result.outcome.is_ok() {
        Ok(())
    } else if result.outcome == output::AppendOutcome::Timeout {
        // The decision line already carries the timeout; exit 8 without a duplicate error.
        Err(CliError::Timeout)
    } else {
        Err(CliError::Runtime(format!(
            "the accepted input was never correlated: {} ({})",
            result.outcome.as_str(),
            result.reason.as_deref().unwrap_or("no reason reported")
        )))
    }
}

/// Refuse a control answer that does not match the request and Task it answers.
fn validate_control_reply(
    reply: &TaskControlReply,
    task_id: &TaskId,
    request: &protocol::TaskControlRequest,
) -> Result<(), CliError> {
    if &reply.task_id != task_id
        || reply.request_id != request.request_id()
        || reply.operation != request.operation()
    {
        return Err(CliError::Runtime(
            "the Hub reply does not match the request and Task it answers".to_string(),
        ));
    }
    Ok(())
}

/// An append/close that was not `accepted` exits nonzero with a correlation-aware message.
///
/// A guarded append includes `--after-round`; a `roundMismatch` answer points the operator at
/// `rounds` rather than suggesting a blind retry. An accepted idle input's `roundNumber` and
/// `startsRound` are printed by `output::task_control`, so the actual start is correlated
/// through that Round's `requestId` and never from a previous Idle.
fn control_exit(
    reply: &TaskControlReply,
    after_round: Option<u32>,
    task_id: &TaskId,
) -> Result<(), CliError> {
    if reply.outcome == ControlOutcome::Accepted {
        return Ok(());
    }
    let mut message = format!(
        "{} was not accepted: {}",
        reply.operation.as_str(),
        output::control_outcome(reply)
    );
    if let Some(round) =
        after_round.filter(|_| reply.reason == Some(protocol::ControlReason::RoundMismatch))
    {
        message.push_str(&format!(
            "\nthe --after-round {round} guard did not match the current Round"
        ));
    }
    if reply.reason == Some(protocol::ControlReason::RoundMismatch) {
        message.push_str(&format!(
            "\ncheck the open or last settled Round with `myrlet rounds {task_id}` before re-sending"
        ));
        return Err(CliError::Runtime(message));
    }
    if reply.outcome == ControlOutcome::Uncertain {
        message.push_str(&format!(
            "\ndelivery is uncertain. Inspect the Task before retrying request {}",
            reply.request_id
        ));
    }
    Err(CliError::Runtime(message))
}
