//! Execution of the `tasks` command family: Hub reads and Owner coordination writes.

use std::io::Write;

use myrlet_client::Client;
use myrlet_protocol::{
    CancelTaskRequest, FinishTaskRequest, PendingTaskUpdate, TaskBundleImportRequest, TaskId,
    TaskReadResponse,
};

use super::{new_key, read_json, render, runtime, runtime_idempotent};
use crate::args::TasksCommand;
use crate::output;
use crate::CliError;

type NativeClient = Client;

pub(super) async fn execute<W: Write>(
    client: &NativeClient,
    command: TasksCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        TasksCommand::List {
            limit,
            status,
            parent_task_id,
            workspace_id,
            claimed_worker_id,
            owner_worker_id,
            cursor,
        } => {
            let query = myrlet_protocol::TaskListQuery {
                status,
                parent_task_id,
                workspace_id,
                claimed_worker_id,
                owner_worker_id,
                limit,
                cursor,
            };
            let page = client.list_tasks(&query).await.map_err(runtime)?;
            render(stdout, &page, json, |out| output::task_list(out, &page))
        }
        TasksCommand::Show { id } => {
            let read = client.get_task(&TaskId::new(id)).await.map_err(runtime)?;
            render(stdout, &read, json, |out| output::task_read(out, &read))
        }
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
                        "tasks submit requires --file or --title and --prompt".to_string(),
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
        TasksCommand::Update {
            id,
            idempotency_key,
            dependencies,
            workspace_id,
            title,
            prompt,
            routing,
            file,
        } => {
            let task_id = TaskId::new(id);
            // `--file` carries any editable field as a JSON `PendingTaskUpdate`; the
            // dedicated flags override the same fields from the file.
            let mut update: PendingTaskUpdate = match file {
                Some(path) => read_json(&path)?,
                None => Default::default(),
            };
            if let Some(ids) = dependencies {
                update.dependencies = Some(ids.into_iter().map(TaskId::new).collect());
            }
            if workspace_id.is_some() {
                update.workspace_id = workspace_id;
            }
            if title.is_some() {
                update.title = title;
            }
            if prompt.is_some() {
                update.prompt = prompt;
            }
            // A routing edit is partial on the command line but the Hub replaces the stored
            // routing wholesale, so merge it onto the Task's current routing first. Read the
            // Task only when a routing flag was actually supplied.
            if !routing.is_empty() {
                let read = client.get_task(&task_id).await.map_err(runtime)?;
                let record =
                    match read {
                        TaskReadResponse::Full { task, .. } => task,
                        TaskReadResponse::Related { .. } => return Err(CliError::Runtime(
                            "the Task is not readable in full; a routing edit needs its current \
                             routing"
                                .to_string(),
                        )),
                    };
                let current = update.routing.clone().unwrap_or(record.task.routing);
                update.routing = Some(routing.apply_to(&current));
            }
            let request = update;
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .update_task(&key, &task_id, &request)
                .await
                .map_err(runtime)?;
            render(stdout, &record, json, |out| {
                output::task_record(out, &record)
            })
        }
        TasksCommand::Cancel {
            id,
            idempotency_key,
            reason,
        } => {
            let task_id = TaskId::new(id);
            let key = idempotency_key.unwrap_or_else(new_key);
            let request = CancelTaskRequest { reason };
            let record = client
                .cancel_task(&key, &task_id, &request)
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
            let task_id = TaskId::new(id);
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .finish_task(&key, &task_id, &FinishTaskRequest {})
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
            let task_id = TaskId::new(id);
            let key = idempotency_key.unwrap_or_else(new_key);
            let record = client
                .take_ownership(&key, &task_id)
                .await
                .map_err(runtime)?;
            render(stdout, &record, json, |out| {
                output::task_record(out, &record)
            })
        }
    }
}
