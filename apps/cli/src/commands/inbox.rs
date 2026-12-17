//! Render untrusted Markdown as text, preserving the complete record in JSON mode.
//!
//! Human output leads with the originating Task title and ID, then the sending Worker's
//! name or short ID. Titles and names come only from separate authorized Hub reads.

use std::collections::HashMap;
use std::io::{self, Write};

use client::{Client, ClientError};
use protocol::{InboxMessage, TaskId, TaskReadResponse, WorkerId};

use super::{render, runtime};
use crate::output::{optional, sanitize_terminal};
use crate::CliError;

fn task_title(read: &TaskReadResponse) -> &str {
    match read {
        TaskReadResponse::Full { task, .. } => &task.task.title,
        TaskReadResponse::Related { summary } => &summary.title,
    }
}

async fn resolve_task_title(client: &Client, task_id: &TaskId) -> Result<String, CliError> {
    match client.get_task(task_id).await {
        Ok(read) => {
            let title = task_title(&read).trim();
            if title.is_empty() {
                Ok(task_id.to_string())
            } else {
                Ok(title.to_owned())
            }
        }
        Err(ClientError::Http {
            status: 403 | 404, ..
        }) => Ok(task_id.to_string()),
        Err(error) => Err(runtime(error)),
    }
}

fn worker_label(worker_id: &WorkerId, name: Option<&str>) -> String {
    let name = name.map(str::trim).unwrap_or_default();
    if name.is_empty() {
        let id = worker_id.as_str();
        id[id.len().saturating_sub(5)..].to_owned()
    } else {
        name.to_owned()
    }
}

async fn worker_names(client: &Client) -> Result<HashMap<WorkerId, Option<String>>, CliError> {
    match client.list_workers().await {
        Ok(response) => Ok(response
            .workers
            .into_iter()
            .map(|worker| (worker.worker_id, worker.name))
            .collect()),
        Err(ClientError::Http {
            status: 403 | 404, ..
        }) => Ok(HashMap::new()),
        Err(error) => Err(runtime(error)),
    }
}

pub(super) async fn list<W: Write>(
    client: &Client,
    limit: Option<u8>,
    cursor: Option<String>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let page = client
        .list_messages(limit, cursor.as_deref())
        .await
        .map_err(runtime)?;
    let mut titles = Vec::with_capacity(page.messages.len());
    for item in &page.messages {
        titles.push(resolve_task_title(client, &item.task_id).await?);
    }
    let workers = worker_names(client).await?;
    render(stdout, &page, json, |out| {
        for (item, title) in page.messages.iter().zip(&titles) {
            let state = if item.read_at_ms.is_some() {
                "read"
            } else {
                "unread"
            };
            let sender = worker_label(
                &item.sender_worker_id,
                workers
                    .get(&item.sender_worker_id)
                    .and_then(|name| name.as_deref()),
            );
            let preview: String = item
                .markdown
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(80)
                .collect();
            writeln!(
                out,
                "{} ({})  Worker: {}  {state}  message:{}  {}",
                sanitize_terminal(title),
                item.task_id,
                sanitize_terminal(&sender),
                sanitize_terminal(&item.id),
                sanitize_terminal(&preview)
            )?;
        }
        if let Some(cursor) = &page.next_cursor {
            writeln!(out, "NextCursor: {}", sanitize_terminal(cursor))?;
        }
        Ok(())
    })
}

pub(super) async fn message<W: Write>(
    client: &Client,
    out: &mut W,
    item: &InboxMessage,
    json: bool,
) -> Result<(), CliError> {
    let title = resolve_task_title(client, &item.task_id).await?;
    let sender = match client.get_worker(&item.sender_worker_id).await {
        Ok(detail) => worker_label(&item.sender_worker_id, detail.worker.name.as_deref()),
        Err(ClientError::Http {
            status: 403 | 404, ..
        }) => worker_label(&item.sender_worker_id, None),
        Err(error) => return Err(runtime(error)),
    };
    render(out, item, json, |out| -> io::Result<()> {
        writeln!(out, "Task: {}", sanitize_terminal(&title))?;
        writeln!(out, "TaskId: {}", item.task_id)?;
        writeln!(out, "Worker: {}", sanitize_terminal(&sender))?;
        writeln!(out, "WorkerId: {}", item.sender_worker_id)?;
        writeln!(out, "Message: message:{}", sanitize_terminal(&item.id))?;
        writeln!(out, "CreatedAtMs: {}", item.created_at_ms)?;
        writeln!(out, "ReadAtMs: {}", optional(item.read_at_ms.as_ref()))?;
        writeln!(out, "\n{}", sanitize_terminal(&item.markdown))
    })
}
