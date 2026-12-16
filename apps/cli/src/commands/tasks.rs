//! Execution of Task reads and Owner coordination writes.

use std::io::Write;

use client::Client;
use protocol::{
    CancelTaskRequest, ControlOutcome, PendingTaskUpdate, TaskBundleImportRequest,
    TaskControlReply, TaskDefinition, TaskId, TaskListQuery, TaskReadResponse, TriggerTaskRequest,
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

/// `show <task-id> --round <n>`: one Round with its latest Progress and Result.
pub(super) async fn show_round<W: Write>(
    client: &Client,
    id: String,
    number: u32,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let detail = client
        .round(&TaskId::new(id), number)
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
        title,
        prompt,
        routing,
        completion_policy,
        trigger_at_ms,
        repeat_every_seconds,
        repeat,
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
    if let Some(dependencies) = dependencies {
        update.dependencies = Some(dependencies);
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
    if *routing != protocol::TaskRoutingUpdate::default() {
        let patch = update.routing.get_or_insert_default();
        if routing.required_capabilities.is_some() {
            patch.required_capabilities = routing.required_capabilities;
        }
        if routing.preferred_worker_id.is_some() {
            patch.preferred_worker_id = routing.preferred_worker_id;
        }
        if routing.preferred_role.is_some() {
            patch.preferred_role = routing.preferred_role;
        }
        if routing.preferred_executor_kind.is_some() {
            patch.preferred_executor_kind = routing.preferred_executor_kind;
        }
    }
    update.trigger_at_ms = trigger_at_ms.or(update.trigger_at_ms);
    update.repeat_every_seconds = repeat_every_seconds.or(update.repeat_every_seconds);
    update.repeat = repeat.or(update.repeat);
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

/// `create task --title <t> [--prompt <p>] [--space <id>] [--repeat]`: save a draft Task.
///
/// Only the direct effective Owner may arm an automatic trigger.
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
        trigger_at_ms,
        repeat_every_seconds,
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
        tags: Vec::new(),
        title,
        prompt: prompt.unwrap_or_default(),
        input: None,
        expected_output: None,
        external_references: Vec::new(),
        routing: Default::default(),
        execution: Default::default(),
        trigger_at_ms,
        repeat_every_seconds,
        repeat,
        metadata: serde_json::Map::new(),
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
        TasksCommand::Rounds { id, after, limit } => {
            let page = client
                .rounds(&TaskId::new(id), after, limit)
                .await
                .map_err(runtime)?;
            render(stdout, &page, json, |out| output::round_list(out, &page))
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
                output::task_receipt(out, &record)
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
            if source.task.kind == protocol::TaskKind::Coordination {
                return Err(CliError::Usage("retry requires an execution task".into()));
            }
            let mut definition = source.task;
            definition.client_ref = None;
            definition.source_task_id = Some(source_id);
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
                output::task_receipt(out, &record)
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
                output::task_receipt(out, &record)
            })
        }
        TasksCommand::Append {
            id,
            mut request,
            wait,
            timeout_seconds,
        } => {
            let task_id = TaskId::new(id);
            // A Harness launched by a Worker carries its own Task ID; use it as Task-originated
            // provenance. The Hub derives and validates source identity against the Worker's
            // active claim; a Worker cannot spoof another Task.
            if request.source_task_id.is_none() {
                if let Ok(raw) = std::env::var("MYRLET_TASK_ID") {
                    let source = TaskId::new(raw);
                    if source.is_canonical() {
                        request.source_task_id = Some(source);
                    }
                }
            }
            let reply = match client.control_task(&task_id, &request).await {
                Ok(reply) => reply,
                // With --wait an ambiguous control failure is a machine-readable
                // `uncertain` outcome: the message may or may not have been applied.
                Err(error) if wait => {
                    let receipt = output::AppendWaitReceipt {
                        task_id: task_id.to_string(),
                        request_id: request.request_id.clone(),
                        outcome: output::AppendOutcome::Uncertain,
                        round: None,
                        reason: Some(error.to_string()),
                    };
                    output::append_wait(stdout, &receipt, json)
                        .map_err(|error| CliError::Runtime(error.to_string()))?;
                    return Err(CliError::Runtime(format!(
                        "the control request outcome is uncertain; repeat it with --request-id {}",
                        request.request_id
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
            control_exit(&reply, request.after_round, &task_id)
        }
        TasksCommand::Close { id, request } => {
            let task_id = TaskId::new(id);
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
    // A durable followUp is batched under a Hub-generated batchId, which becomes the
    // target Round's request identity; the original input requestId remains the receipt's.
    let correlation_id = reply.batch_id.as_deref().unwrap_or(&reply.request_id);
    let round_number = reply.round_number.or(reply.target_round_number);
    let result = super::watch::wait_for_append(
        client,
        task_id,
        correlation_id,
        round_number,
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
        || reply.request_id != request.request_id
        || reply.operation != request.operation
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

/// List durable Task inputs for a readable Task.
pub(super) async fn inputs<W: Write>(
    client: &Client,
    task_id: &str,
    status: Option<protocol::TaskInputStatus>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let id = TaskId::new(task_id.to_owned());
    let response = client
        .list_task_inputs(&id, status)
        .await
        .map_err(super::runtime)?;
    render(stdout, &response, json, |out| {
        crate::output::task_input_list(out, &response)
    })
}

/// Explicitly resolve one uncertain Task input batch (Owner or Admin authority).
pub(super) async fn resolve_input<W: Write>(
    client: &Client,
    task_id: &str,
    batch_id: &str,
    resolution: protocol::TaskInputResolution,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let id = TaskId::new(task_id.to_owned());
    let response = client
        .resolve_task_input_batch(&id, batch_id, resolution)
        .await
        .map_err(super::runtime)?;
    render(stdout, &response, json, |out| {
        crate::output::task_input_resolution(out, &response)
    })
}
