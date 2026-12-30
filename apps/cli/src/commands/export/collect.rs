//! Streaming paginated Hub reads for one Space export.

use std::collections::{HashMap, HashSet};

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

/// Only unread notices confirmed through the exported Space Chat have a known origin.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NoticeOrigins {
    pub space_chat: u64,
    pub unknown: u64,
}

/// Receives one Space export while it is paged from the Hub.
pub(super) trait ExportSink {
    fn start(
        &mut self,
        space: &Space,
        since_ms: Option<i64>,
        exported_at_ms: i64,
    ) -> Result<(), CliError>;
    fn task(&mut self, task: &TaskRecord) -> Result<(), CliError>;
    fn rounds(&mut self, task_id: &TaskId, rounds: &[RoundSummary]) -> Result<(), CliError>;
    fn task_done(&mut self, task: &TaskRecord) -> Result<(), CliError>;
    fn tasks_done(&mut self) -> Result<(), CliError> {
        Ok(())
    }
    fn message(&mut self, message: &SpaceMessage) -> Result<(), CliError>;
    fn messages_done(&mut self) -> Result<(), CliError> {
        Ok(())
    }
    fn inbox(&mut self, row: &InboxTaskSummary, origins: NoticeOrigins) -> Result<(), CliError>;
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
            included.insert(task.id.clone());
            counts.tasks += 1;
            counts.links += task.deliverable.links.len();
            sink.task(&task)?;
            let mut after = None;
            loop {
                let page = client
                    .rounds_since(&task.id, after, Some(100), since_ms)
                    .await
                    .map_err(runtime)?;
                if !page.rounds.is_empty() {
                    counts.rounds += page.rounds.len();
                    sink.rounds(&task.id, &page.rounds)?;
                }
                match page.next_after {
                    Some(next) => after = Some(next),
                    None => break,
                }
            }
            sink.task_done(&task)?;
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    sink.tasks_done()?;

    let mut summaries = Vec::new();
    let mut origins = HashMap::new();
    let mut cursor = None;
    loop {
        let page = client
            .list_inbox_summary_for_space(space_id, Some(100), cursor.as_deref())
            .await
            .map_err(runtime)?;
        for row in page.tasks {
            if !included.contains(&row.task_id) {
                continue;
            }
            origins.insert(
                row.task_id.clone(),
                NoticeOrigins {
                    space_chat: 0,
                    unknown: row.unread_notice_count,
                },
            );
            summaries.push(row);
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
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
            attribute_notice(client, &message, &mut origins).await?;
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

    counts.inbox = summaries.len();
    for row in summaries {
        let origin = origins.remove(&row.task_id).expect("one summary per Task");
        sink.inbox(&row, origin)?;
    }
    sink.finish(&counts)?;
    Ok(counts)
}

async fn attribute_notice(
    client: &Client,
    message: &SpaceMessage,
    origins: &mut HashMap<TaskId, NoticeOrigins>,
) -> Result<(), CliError> {
    if !message.in_inbox || message.decision.is_some() {
        return Ok(());
    }
    let Some(origin) = message.task_id.as_ref().and_then(|id| origins.get_mut(id)) else {
        return Ok(());
    };
    // Chat lacks the shared read marker. Stop looking up notices once the
    // summary total is accounted for, even if read state changes mid-export.
    if origin.unknown > 0 {
        let notice = client.get_message(&message.id).await.map_err(runtime)?;
        if notice.read_at_ms.is_none() {
            origin.space_chat += 1;
            origin.unknown -= 1;
        }
    }
    Ok(())
}
