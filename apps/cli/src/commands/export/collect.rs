//! Paginated Hub reads for one Space export.

use std::collections::HashSet;

use client::Client;
use protocol::{
    InboxTaskSummary, RoundSummary, SnapshotTaskSummary, SpaceId, SpaceMessage, TaskId,
    TaskListQuery, TaskReadResponse,
};

use super::super::runtime;
use super::Collected;
use crate::CliError;

/// Gather the Space summary through public read endpoints with full pagination.
pub(super) async fn collect(
    client: &Client,
    space_id: &SpaceId,
    since_ms: Option<i64>,
) -> Result<Collected, CliError> {
    let space = client.get_space(space_id).await.map_err(runtime)?;
    let task_summaries = list_tasks(client, space_id).await?;

    let mut tasks = Vec::new();
    let mut rounds = Vec::new();
    let mut links = Vec::new();
    let mut included: HashSet<TaskId> = HashSet::new();
    for summary in task_summaries {
        if since_ms.is_some_and(|since| summary.updated_at_ms < since) {
            continue;
        }
        let TaskReadResponse::Full { task, .. } =
            client.get_task(&summary.id).await.map_err(runtime)?;
        included.insert(task.id.clone());
        rounds.extend(task_rounds(client, &task.id, since_ms).await?);
        for link in &task.deliverable.links {
            links.push((task.id.clone(), link.clone()));
        }
        tasks.push(task);
    }

    let messages = list_messages(client, space_id, since_ms).await?;
    let inbox = list_inbox(client, &included).await?;
    Ok(Collected {
        space,
        since_ms,
        exported_at_ms: protocol::now_ms(),
        tasks,
        rounds,
        links,
        messages,
        inbox,
    })
}

async fn list_tasks(
    client: &Client,
    space_id: &SpaceId,
) -> Result<Vec<SnapshotTaskSummary>, CliError> {
    let mut tasks = Vec::new();
    let mut cursor = None;
    loop {
        let page = client
            .list_tasks(&TaskListQuery {
                space_id: Some(space_id.clone()),
                cursor: cursor.clone(),
                ..Default::default()
            })
            .await
            .map_err(runtime)?;
        tasks.extend(page.tasks);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(tasks),
        }
    }
}

async fn task_rounds(
    client: &Client,
    task_id: &TaskId,
    since_ms: Option<i64>,
) -> Result<Vec<(TaskId, RoundSummary)>, CliError> {
    let mut rounds = Vec::new();
    let mut after = None;
    loop {
        let page = client
            .rounds(task_id, after, Some(100))
            .await
            .map_err(runtime)?;
        for round in page.rounds {
            if since_ms.is_some_and(|since| round.started_at_ms < since) {
                continue;
            }
            rounds.push((task_id.clone(), round));
        }
        match page.next_after {
            Some(next) => after = Some(next),
            None => return Ok(rounds),
        }
    }
}

async fn list_messages(
    client: &Client,
    space_id: &SpaceId,
    since_ms: Option<i64>,
) -> Result<Vec<SpaceMessage>, CliError> {
    let mut messages = Vec::new();
    let mut before: Option<String> = None;
    loop {
        let page = client
            .list_space_messages(space_id, Some(50), before.as_deref())
            .await
            .map_err(runtime)?;
        let mut reached_since_boundary = false;
        for message in page.messages {
            if since_ms.is_some_and(|since| message.created_at_ms < since) {
                reached_since_boundary = true;
                break;
            }
            messages.push(message);
        }
        if reached_since_boundary {
            break;
        }
        match page.next_cursor {
            Some(next) => before = Some(next),
            None => break,
        }
    }
    // The API page order is newest first; a summary reads chronologically.
    messages.reverse();
    Ok(messages)
}

async fn list_inbox(
    client: &Client,
    included: &HashSet<TaskId>,
) -> Result<Vec<InboxTaskSummary>, CliError> {
    let mut inbox = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = client
            .list_inbox_summary(Some(100), cursor.as_deref())
            .await
            .map_err(runtime)?;
        for row in page.tasks {
            if included.contains(&row.task_id) {
                inbox.push(row);
            }
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => return Ok(inbox),
        }
    }
}
