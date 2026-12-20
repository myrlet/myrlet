//! Task listing, reading, submission, live control, cancellation, and retry tools.

use crate::commands::Env;
use protocol::{
    AppendTaskArgs, CancelTaskArgs, CloseTaskArgs, ControlOutcome, ListTasksArgs, RetryTaskArgs,
    ShowTaskArgs, SubmitTaskArgs, TaskControlReply, TaskKind, TaskReadResponse,
};

use super::{connect, hub, hub_idempotent, new_key_text, text};

pub(super) async fn list_tasks(
    env: &Env<'_>,
    args: Result<ListTasksArgs, String>,
) -> Result<String, String> {
    let query = args?.into_query(None)?;
    let client = connect(env).await?;
    text(&hub(client.list_tasks(&query).await)?)
}

pub(super) async fn show_task(
    env: &Env<'_>,
    args: Result<ShowTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let client = connect(env).await?;
    text(&hub(client.get_task(&args.task_id).await)?)
}

pub(super) async fn submit_task(
    env: &Env<'_>,
    args: Result<SubmitTaskArgs, String>,
) -> Result<String, String> {
    let (definition, key) = args?.into_definition()?;
    let key = key.unwrap_or_else(new_key_text);
    let client = connect(env).await?;
    let receipt = hub_idempotent(client.create_task(&key, &definition).await, &key)?;
    text(&receipt)
}

pub(super) async fn append_task(
    env: &Env<'_>,
    args: Result<AppendTaskArgs, String>,
) -> Result<String, String> {
    let (task_id, request) = args?.into_request()?;
    let client = connect(env).await?;
    control_outcome(hub(client.control_task(&task_id, &request).await)?)
}

pub(super) async fn close_task(
    env: &Env<'_>,
    args: Result<CloseTaskArgs, String>,
) -> Result<String, String> {
    let (task_id, request) = args?.into_request()?;
    let client = connect(env).await?;
    control_outcome(hub(client.control_task(&task_id, &request).await)?)
}

fn control_outcome(reply: TaskControlReply) -> Result<String, String> {
    let encoded = text(&reply)?;
    if reply.outcome == ControlOutcome::Accepted {
        Ok(encoded)
    } else {
        Err(encoded)
    }
}

pub(super) async fn cancel_task(
    env: &Env<'_>,
    args: Result<CancelTaskArgs, String>,
) -> Result<String, String> {
    let (task_id, request, key) = args?.into_parts();
    let key = key.unwrap_or_else(new_key_text);
    let client = connect(env).await?;
    let receipt = hub_idempotent(client.cancel_task(&key, &task_id, &request).await, &key)?;
    text(&receipt)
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
            TaskReadResponse::Full { task, .. } => task,
            TaskReadResponse::Related { .. } => return Err(
                "the source Task is not readable in full; a business retry needs its definition"
                    .to_owned(),
            ),
        };
    if source.task.kind == TaskKind::Coordination {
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
