//! Task listing, reading, submission, live control, cancellation, and retry tools.

use crate::http::freshness::TaskFreshness;
use crate::state::{now_ms, HubState};
use crate::wakeup::request_wakeup;
use protocol::{
    AppendTaskArgs, CancelTaskArgs, CloseTaskArgs, ControlOutcome, ListTasksArgs, RetryTaskArgs,
    ShowTaskArgs, SubmitTaskArgs, TaskControlReply, TaskDefinition, TaskReadResponse, TaskStatus,
    DEFAULT_TASK_LIST_LIMIT,
};

use super::{api, new_key, scoped_coordinator, store, text};

pub(super) async fn list_tasks(
    state: &HubState,
    args: Result<ListTasksArgs, String>,
) -> Result<String, String> {
    let query = args?.into_query(Some(DEFAULT_TASK_LIST_LIMIT))?;
    let mut page = store(state.store.list_tasks(query).await)?;
    let freshness = TaskFreshness::capture(state);
    for task in &mut page.tasks {
        freshness.apply_summary(task);
    }
    text(&page)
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

pub(super) async fn submit_task(
    state: &HubState,
    args: Result<SubmitTaskArgs, String>,
) -> Result<String, String> {
    let (definition, key) = args?.into_definition()?;
    let key = key.unwrap_or_else(new_key);
    let (record, events, _) = store(
        state
            .store
            .create_task(key, definition, scoped_coordinator()?, now_ms())
            .await,
    )?;
    state.publish_events(events);
    let eligible = record.status == TaskStatus::Queued;
    if eligible {
        request_wakeup(state);
    }
    // The CLI client returns only the Task receipt from `POST /v1/tasks`.
    text(&record)
}

pub(super) async fn append_task(
    state: &HubState,
    args: Result<AppendTaskArgs, String>,
) -> Result<String, String> {
    let (task_id, request) = args?.into_request()?;
    let reply = crate::http::control::control_task(state, scoped_coordinator()?, task_id, request)
        .await
        .map_err(api)?;
    control_outcome(reply)
}

pub(super) async fn close_task(
    state: &HubState,
    args: Result<CloseTaskArgs, String>,
) -> Result<String, String> {
    let (task_id, request) = args?.into_request()?;
    let reply = crate::http::control::control_task(state, scoped_coordinator()?, task_id, request)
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

pub(super) async fn cancel_task(
    state: &HubState,
    args: Result<CancelTaskArgs, String>,
) -> Result<String, String> {
    let (task_id, request, key) = args?.into_parts();
    let key = key.unwrap_or_else(new_key);
    let receipt = crate::http::tasks::cancel_task_authorized(
        state,
        key,
        task_id,
        request,
        scoped_coordinator()?,
    )
    .await
    .map_err(api)?;
    text(&receipt)
}

pub(super) async fn retry_task(
    state: &HubState,
    args: Result<RetryTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let source = store(state.store.get_task(args.task_id.clone()).await)?;
    let definition =
        TaskDefinition::retry_from(source.task, args.task_id).map_err(str::to_owned)?;
    let key = args.idempotency_key.unwrap_or_else(new_key);
    let (receipt, events, _) = store(
        state
            .store
            .create_task(key, definition, scoped_coordinator()?, now_ms())
            .await,
    )?;
    state.publish_events(events);
    if receipt.status == TaskStatus::Queued {
        request_wakeup(state);
    }
    text(&receipt)
}
