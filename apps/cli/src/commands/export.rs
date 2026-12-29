//! `export --space <id> [--since <ms>] --output <path>`: one read-only Space summary.
//!
//! The command composes existing Hub read endpoints only, so the output can never include
//! credential tables or token material. JSONL writes one typed record per entity; Markdown
//! writes a human-readable retrospective summary.

use std::io::Write;
use std::path::Path;

use client::Client;
use protocol::{
    InboxTaskSummary, LinkMetadata, RoundSummary, Space, SpaceMessage, TaskId, TaskRecord,
};

use super::render;
use crate::args::{ExportCommand, ExportFormat};
use crate::output::{self, ExportReceipt};
use crate::CliError;

mod collect;
mod jsonl;
mod markdown;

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
    let collected = collect::collect(client, &command.space_id, command.since_ms).await?;
    let rendered = match command.format {
        ExportFormat::Jsonl => jsonl::render_jsonl(&collected)?,
        ExportFormat::Markdown => markdown::render_markdown(&collected),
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
