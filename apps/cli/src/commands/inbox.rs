//! Render untrusted Markdown as text, preserving the complete record in JSON mode.
//!
//! Human output leads with the originating Task title and ID, then the sending Worker's
//! name or short ID. Titles and names come only from separate authorized Hub reads.

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};

use client::Client;
use futures::StreamExt;
use protocol::{InboxMessage, TaskId, TaskReadResponse, WorkerId};

use super::{render, runtime};
use crate::output::{control_outcome, optional, sanitize_terminal};
use crate::CliError;

const MAX_TITLE_LOOKUPS: usize = 8;

fn task_title(read: &TaskReadResponse) -> &str {
    match read {
        TaskReadResponse::Full { task, .. } => &task.task.title,
        TaskReadResponse::Related { summary } => &summary.title,
    }
}

async fn resolve_task_title(client: &Client, task_id: &TaskId) -> String {
    let title = match client.get_task(task_id).await {
        Ok(read) => task_title(&read).trim().to_owned(),
        Err(_) => String::new(),
    };
    if title.is_empty() {
        task_id.to_string()
    } else {
        title
    }
}

async fn resolve_title_entry(client: &Client, task_id: TaskId) -> (TaskId, String) {
    let title = resolve_task_title(client, &task_id).await;
    (task_id, title)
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

async fn worker_names(client: &Client) -> HashMap<WorkerId, Option<String>> {
    match client.list_workers().await {
        Ok(response) => response
            .workers
            .into_iter()
            .map(|worker| (worker.worker_id, worker.name))
            .collect(),
        Err(_) => HashMap::new(),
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
    if json {
        return render(stdout, &page, true, |_| Ok(()));
    }
    let mut seen = HashSet::new();
    let mut distinct = Vec::new();
    for item in &page.messages {
        if seen.insert(item.task_id.clone()) {
            distinct.push(item.task_id.clone());
        }
    }
    let titles: HashMap<TaskId, String> = futures::stream::iter(distinct)
        .map(|task_id| resolve_title_entry(client, task_id))
        .buffer_unordered(MAX_TITLE_LOOKUPS)
        .collect()
        .await;
    let workers = worker_names(client).await;
    render(stdout, &page, false, |out| {
        for item in &page.messages {
            let title = titles
                .get(&item.task_id)
                .map_or_else(|| item.task_id.as_str(), String::as_str);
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

pub(super) async fn summary<W: Write>(
    client: &Client,
    limit: Option<u8>,
    cursor: Option<String>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let page = client
        .list_inbox_summary(limit, cursor.as_deref())
        .await
        .map_err(runtime)?;
    if json {
        return render(stdout, &page, true, |_| Ok(()));
    }
    render(stdout, &page, false, |out| {
        for item in &page.tasks {
            writeln!(
                out,
                "{}  PendingDecisions: {}  UnreadNotices: {}",
                item.task_id, item.pending_decision_count, item.unread_notice_count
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
    if json {
        return render(out, item, true, |_| Ok(()));
    }
    let title = resolve_task_title(client, &item.task_id).await;
    let sender = match client.get_worker(&item.sender_worker_id).await {
        Ok(detail) => worker_label(&item.sender_worker_id, detail.worker.name.as_deref()),
        Err(_) => worker_label(&item.sender_worker_id, None),
    };
    render(out, item, false, |out| -> io::Result<()> {
        writeln!(out, "Task: {}", sanitize_terminal(&title))?;
        writeln!(out, "TaskId: {}", item.task_id)?;
        writeln!(out, "Worker: {}", sanitize_terminal(&sender))?;
        writeln!(out, "WorkerId: {}", item.sender_worker_id)?;
        writeln!(out, "Message: message:{}", sanitize_terminal(&item.id))?;
        writeln!(out, "CreatedAtMs: {}", item.created_at_ms)?;
        writeln!(out, "ReadAtMs: {}", optional(item.read_at_ms.as_ref()))?;
        match &item.decision {
            None => {
                writeln!(out, "Intent: notice")?;
            }
            Some(decision) => {
                let state = if item.answer.is_some() {
                    "answered"
                } else if item.withdrawn_at_ms.is_some() {
                    "withdrawn"
                } else {
                    "pending"
                };
                writeln!(out, "Intent: decision ({state})")?;
                if decision.choices.is_empty() {
                    writeln!(out, "Choices: none (free text)")?;
                } else {
                    for choice in &decision.choices {
                        writeln!(
                            out,
                            "Choice: {} - {}",
                            sanitize_terminal(&choice.id),
                            sanitize_terminal(&choice.label)
                        )?;
                    }
                }
            }
        }
        if let Some(answer) = &item.answer {
            let response = match (&answer.choice_id, &answer.text) {
                (Some(choice), None) => format!("choice {choice}"),
                (None, Some(text)) => text.clone(),
                _ => String::new(),
            };
            writeln!(out, "Answer: {}", sanitize_terminal(&response))?;
            match &answer.answered_by {
                protocol::InboxResponder::Admin => {
                    writeln!(out, "AnsweredBy: Admin")?;
                }
                protocol::InboxResponder::Worker { worker_id } => {
                    writeln!(out, "AnsweredBy: Worker {worker_id}")?;
                }
            }
            writeln!(out, "AnsweredAtMs: {}", answer.answered_at_ms)?;
            writeln!(
                out,
                "AppendOutcome: {}",
                sanitize_terminal(&control_outcome(&answer.append_result))
            )?;
        }
        if let Some(withdrawn) = item.withdrawn_at_ms {
            writeln!(out, "WithdrawnAtMs: {withdrawn}")?;
        }
        writeln!(out, "\n{}", sanitize_terminal(&item.markdown))
    })
}
