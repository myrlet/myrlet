//! `export --space <id> [--since <ms>] --output <path>`: one read-only Space summary.
//!
//! The command composes existing Hub read endpoints only, so the output can never include
//! credential tables or token material. JSONL writes one typed record per entity; Markdown
//! writes a human-readable retrospective summary.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use client::Client;
use protocol::{
    InboxTaskSummary, LinkMetadata, RoundSummary, Space, SpaceId, SpaceMessage, TaskId,
    TaskListQuery, TaskReadResponse, TaskRecord, TaskState, Usage,
};
use serde::Serialize;

use super::{render, runtime};
use crate::args::{ExportCommand, ExportFormat};
use crate::output::{self, ExportReceipt};
use crate::CliError;

/// Everything one Space export collects from the Hub read API.
struct Collected {
    space: Space,
    since_ms: Option<i64>,
    exported_at_ms: i64,
    tasks: Vec<TaskRecord>,
    rounds: Vec<(TaskId, RoundSummary)>,
    links: Vec<(TaskId, LinkMetadata)>,
    messages: Vec<SpaceMessage>,
    inbox: Vec<InboxTaskSummary>,
}

pub(super) async fn execute<W: Write>(
    client: &Client,
    command: ExportCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let collected = collect(client, &command.space_id, command.since_ms).await?;
    let rendered = match command.format {
        ExportFormat::Jsonl => render_jsonl(&collected)?,
        ExportFormat::Markdown => render_markdown(&collected),
    };
    write_output(&command.output, rendered.as_bytes())?;
    let receipt = ExportReceipt {
        space_id: command.space_id.as_str(),
        output: &command.output,
        format: command.format.as_str(),
        tasks: collected.tasks.len(),
        rounds: collected.rounds.len(),
        links: collected.links.len(),
        space_chat_messages: collected.messages.len(),
        inbox_summaries: collected.inbox.len(),
    };
    render(stdout, &receipt, json, |out| {
        output::export_receipt(out, &receipt)
    })
}

/// Gather the Space summary through public read endpoints with full pagination.
async fn collect(
    client: &Client,
    space_id: &SpaceId,
    since_ms: Option<i64>,
) -> Result<Collected, CliError> {
    let space = client.get_space(space_id).await.map_err(runtime)?;

    let mut task_summaries = Vec::new();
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
        task_summaries.extend(page.tasks);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }

    let mut tasks = Vec::new();
    let mut rounds = Vec::new();
    let mut links = Vec::new();
    let mut included: HashSet<TaskId> = HashSet::new();
    for summary in task_summaries {
        if let Some(since) = since_ms {
            if summary.updated_at_ms < since {
                continue;
            }
        }
        let read = client.get_task(&summary.id).await.map_err(runtime)?;
        let task = match read {
            TaskReadResponse::Full { task, .. } => task,
            TaskReadResponse::Related { .. } => {
                return Err(CliError::Runtime(format!(
                    "Task {} is readable only as a one-hop summary; a full read is required \
                     to export it",
                    summary.id
                )))
            }
        };
        included.insert(task.id.clone());
        let mut after = None;
        loop {
            let page = client
                .rounds(&task.id, after, Some(100))
                .await
                .map_err(runtime)?;
            for round in page.rounds {
                if let Some(since) = since_ms {
                    if round.started_at_ms < since {
                        continue;
                    }
                }
                rounds.push((task.id.clone(), round));
            }
            match page.next_after {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        for link in &task.deliverable.links {
            links.push((task.id.clone(), link.clone()));
        }
        tasks.push(task);
    }

    let mut messages = Vec::new();
    let mut before: Option<String> = None;
    loop {
        let page = client
            .list_space_messages(space_id, Some(50), before.as_deref())
            .await
            .map_err(runtime)?;
        messages.extend(page.messages);
        match page.next_cursor {
            Some(next) => before = Some(next),
            None => break,
        }
    }
    // The API page order is newest first; a summary reads chronologically.
    messages.reverse();
    if let Some(since) = since_ms {
        messages.retain(|message| message.created_at_ms >= since);
    }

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
            None => break,
        }
    }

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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HeaderLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    space_id: &'a str,
    since_ms: Option<i64>,
    exported_at_ms: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    space: &'a Space,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    task: &'a TaskRecord,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RoundLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    task_id: &'a TaskId,
    round: &'a RoundSummary,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    task_id: &'a TaskId,
    link: &'a LinkMetadata,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceChatLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    message: &'a SpaceMessage,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InboxSummaryLine<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    task_id: &'a TaskId,
    pending_decision_count: u64,
    unread_notice_count: u64,
}

fn render_jsonl(collected: &Collected) -> Result<String, CliError> {
    fn push_line<T: Serialize>(output: &mut String, value: &T) -> Result<(), CliError> {
        let line = serde_json::to_string(value)
            .map_err(|error| CliError::Runtime(format!("failed to encode JSONL: {error}")))?;
        let _ = writeln!(output, "{line}");
        Ok(())
    }
    let mut output = String::new();
    push_line(
        &mut output,
        &HeaderLine {
            kind: "header",
            space_id: collected.space.id.as_str(),
            since_ms: collected.since_ms,
            exported_at_ms: collected.exported_at_ms,
        },
    )?;
    push_line(
        &mut output,
        &SpaceLine {
            kind: "space",
            space: &collected.space,
        },
    )?;
    for task in &collected.tasks {
        push_line(&mut output, &TaskLine { kind: "task", task })?;
    }
    for (task_id, round) in &collected.rounds {
        push_line(
            &mut output,
            &RoundLine {
                kind: "round",
                task_id,
                round,
            },
        )?;
    }
    for (task_id, link) in &collected.links {
        push_line(
            &mut output,
            &LinkLine {
                kind: "link",
                task_id,
                link,
            },
        )?;
    }
    for message in &collected.messages {
        push_line(
            &mut output,
            &SpaceChatLine {
                kind: "spaceChatMessage",
                message,
            },
        )?;
    }
    for row in &collected.inbox {
        push_line(
            &mut output,
            &InboxSummaryLine {
                kind: "inboxSummary",
                task_id: &row.task_id,
                pending_decision_count: row.pending_decision_count,
                unread_notice_count: row.unread_notice_count,
            },
        )?;
    }
    Ok(output)
}

fn render_markdown(collected: &Collected) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Space export: {} (`{}`)",
        collected.space.name,
        collected.space.id.as_str()
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "- Exported at (ms): {}", collected.exported_at_ms);
    let _ = writeln!(
        out,
        "- Since (ms): {}",
        collected
            .since_ms
            .map_or_else(|| "beginning".to_string(), |since| since.to_string())
    );
    let _ = writeln!(
        out,
        "- Tasks: {}, Rounds: {}, Links: {}, Space Chat messages: {}, Inbox summaries: {}",
        collected.tasks.len(),
        collected.rounds.len(),
        collected.links.len(),
        collected.messages.len(),
        collected.inbox.len()
    );

    let _ = writeln!(out, "\n## Tasks");
    if collected.tasks.is_empty() {
        let _ = writeln!(out, "\n_No Tasks._");
    }
    for task in &collected.tasks {
        let title = &task.task.title;
        let kind = match task.state {
            TaskState::Execution(_) => "execution",
            TaskState::Coordination(_) => "coordination",
        };
        let _ = writeln!(out, "\n### `{}` — {title}", task.id.as_str());
        let _ = writeln!(out, "- Kind: {kind}, status: `{}`", task.state.as_str());
        let _ = writeln!(out, "- Created at (ms): {}", task.created_at_ms);
        let _ = writeln!(out, "- Updated at (ms): {}", task.updated_at_ms);
        if let Some(finished) = task.finished_at_ms {
            let _ = writeln!(out, "- Finished at (ms): {finished}");
        }
        let _ = writeln!(
            out,
            "- Rounds: {} observed, {} settled",
            task.rounds.observed, task.rounds.settled
        );
        let _ = writeln!(out, "- Usage: {}", format_usage(task.rounds.usage.as_ref()));

        let task_rounds: Vec<&RoundSummary> = collected
            .rounds
            .iter()
            .filter(|(task_id, _)| task_id == &task.id)
            .map(|(_, round)| round)
            .collect();
        if !task_rounds.is_empty() {
            let _ = writeln!(
                out,
                "\n| Round | Started (ms) | Ended (ms) | Reason | Usage |"
            );
            let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
            for round in task_rounds {
                let _ = writeln!(
                    out,
                    "| {} | {} | {} | {} | {} |",
                    round.number,
                    round.started_at_ms,
                    round
                        .ended_at_ms
                        .map_or_else(|| "open".to_string(), |ended| ended.to_string()),
                    round.reason.map_or("open", |reason| reason.as_str()),
                    format_usage(round.usage.as_ref())
                );
            }
        }

        let task_links: Vec<&LinkMetadata> = collected
            .links
            .iter()
            .filter(|(task_id, _)| task_id == &task.id)
            .map(|(_, link)| link)
            .collect();
        if !task_links.is_empty() {
            let _ = writeln!(out, "\nLinks:");
            for link in task_links {
                let label = link.title.as_deref().unwrap_or(link.url.as_str());
                let _ = writeln!(out, "- [{label}]({}) (`{}`)", link.url, link.id);
            }
        }

        if let Some(result) = &task.deliverable.result {
            let _ = writeln!(out, "\nResult (SHA-256 `{}`):\n", result.sha256);
            let _ = writeln!(out, "{}", result.markdown);
        }
    }

    let _ = writeln!(out, "\n## Space Chat");
    if collected.messages.is_empty() {
        let _ = writeln!(out, "\n_No Space Chat messages._");
    }
    for message in &collected.messages {
        let sender = match message.sender_kind {
            protocol::MessageSenderKind::Task => "task",
            protocol::MessageSenderKind::Owner => "owner",
            protocol::MessageSenderKind::Admin => "admin",
        };
        let _ = writeln!(
            out,
            "\n- `{}` ({}, {}): {}",
            message.id, sender, message.created_at_ms, message.markdown
        );
    }

    let _ = writeln!(out, "\n## Inbox summary");
    if collected.inbox.is_empty() {
        let _ = writeln!(out, "\n_No Inbox summary rows._");
    } else {
        let _ = writeln!(out, "\n| Task | Pending decisions | Unread notices |");
        let _ = writeln!(out, "| --- | --- | --- |");
        for row in &collected.inbox {
            let _ = writeln!(
                out,
                "| `{}` | {} | {} |",
                row.task_id.as_str(),
                row.pending_decision_count,
                row.unread_notice_count
            );
        }
    }
    out
}

fn format_usage(usage: Option<&Usage>) -> String {
    let Some(usage) = usage else {
        return "unreported".to_string();
    };
    let field =
        |value: Option<u64>| value.map_or_else(|| "unknown".to_string(), |value| value.to_string());
    format!(
        "input={}, output={}, cacheRead={}, cacheWrite={}, reasoning={}",
        field(usage.input_tokens),
        field(usage.output_tokens),
        field(usage.cache_read_tokens),
        field(usage.cache_write_tokens),
        field(usage.reasoning_tokens)
    )
}

/// Publish the export atomically without overwriting an existing destination.
fn write_output(path: &str, bytes: &[u8]) -> Result<(), CliError> {
    let destination = Path::new(path);
    if destination.exists() {
        return Err(CliError::Runtime(format!(
            "output path already exists: {path}"
        )));
    }
    let parent = match destination.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut temporary = tempfile::Builder::new()
        .prefix(".myrlet-export-")
        .tempfile_in(parent)
        .map_err(|error| {
            CliError::Runtime(format!(
                "failed to create a temporary file beside {path}: {error}"
            ))
        })?;
    temporary
        .write_all(bytes)
        .map_err(|error| CliError::Runtime(format!("failed to write {path}: {error}")))?;
    temporary
        .flush()
        .map_err(|error| CliError::Runtime(format!("failed to write {path}: {error}")))?;
    temporary.persist_noclobber(destination).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            CliError::Runtime(format!("output path already exists: {path}"))
        } else {
            CliError::Runtime(format!("failed to publish {path}: {}", error.error))
        }
    })?;
    Ok(())
}
