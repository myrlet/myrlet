//! Streaming paginated Hub reads for one Space export.

use std::collections::HashSet;

use client::Client;
use protocol::{
    InboxTaskSummary, RoundSummary, Space, SpaceId, SpaceMessage, TaskId, TaskListQuery,
    TaskReadResponse, TaskRecord,
};

use super::super::runtime;
use crate::CliError;

/// Record counts reported by a completed export.
#[derive(Debug, Default)]
pub(super) struct Counts {
    pub tasks: usize,
    pub rounds: usize,
    pub links: usize,
    pub messages: usize,
    pub inbox: usize,
}

/// Receives one Space export while it is paged from the Hub.
pub(super) trait ExportSink {
    fn start(
        &mut self,
        space: &Space,
        since_ms: Option<i64>,
        exported_at_ms: i64,
    ) -> Result<(), CliError>;
    fn task(&mut self, task: &TaskRecord, rounds: &[RoundSummary]) -> Result<(), CliError>;
    fn tasks_done(&mut self) -> Result<(), CliError> {
        Ok(())
    }
    fn message(&mut self, message: &SpaceMessage) -> Result<(), CliError>;
    fn messages_done(&mut self) -> Result<(), CliError> {
        Ok(())
    }
    fn inbox(&mut self, row: &InboxTaskSummary) -> Result<(), CliError>;
    fn finish(&mut self, counts: &Counts) -> Result<(), CliError>;
}

/// Page the Space through public read endpoints and hand each section to `sink`.
pub(super) async fn stream<S: ExportSink>(
    client: &Client,
    space_id: &SpaceId,
    since_ms: Option<i64>,
    sink: &mut S,
) -> Result<Counts, CliError> {
    let space = client.get_space(space_id).await.map_err(runtime)?;
    sink.start(&space, since_ms, protocol::now_ms())?;
    let mut counts = Counts::default();
    let mut included = HashSet::new();

    let mut cursor = None;
    loop {
        let page = client
            .list_tasks(&TaskListQuery {
                space_id: Some(space_id.clone()),
                cursor,
                ..Default::default()
            })
            .await
            .map_err(runtime)?;
        for summary in page.tasks {
            if since_ms.is_some_and(|since| summary.updated_at_ms < since) {
                continue;
            }
            let TaskReadResponse::Full { task, .. } =
                client.get_task(&summary.id).await.map_err(runtime)?;
            let rounds = task_rounds(client, &task.id, since_ms).await?;
            included.insert(task.id.clone());
            counts.tasks += 1;
            counts.rounds += rounds.len();
            counts.links += task.deliverable.links.len();
            sink.task(&task, &rounds)?;
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    sink.tasks_done()?;

    let mut before = None;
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
            counts.messages += 1;
            sink.message(&message)?;
        }
        if reached_since_boundary {
            break;
        }
        match page.next_cursor {
            Some(next) => before = Some(next),
            None => break,
        }
    }
    sink.messages_done()?;

    let mut cursor = None;
    loop {
        let page = client
            .list_inbox_summary(Some(100), cursor.as_deref())
            .await
            .map_err(runtime)?;
        for row in page.tasks {
            if !included.contains(&row.task_id) {
                continue;
            }
            counts.inbox += 1;
            sink.inbox(&row)?;
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    sink.finish(&counts)?;
    Ok(counts)
}

async fn task_rounds(
    client: &Client,
    task_id: &TaskId,
    since_ms: Option<i64>,
) -> Result<Vec<RoundSummary>, CliError> {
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
            rounds.push(round);
        }
        match page.next_after {
            Some(next) => after = Some(next),
            None => return Ok(rounds),
        }
    }
}
