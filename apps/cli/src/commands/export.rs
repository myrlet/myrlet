//! `export --space <id> [--since <ms>] --output <path>`: one read-only Space summary.
//!
//! The command composes existing Hub read endpoints only, so the output can never include
//! credential tables or token material. JSONL writes one typed record per entity; Markdown
//! writes a human-readable retrospective summary. Both formats stream through private
//! temporary files instead of retaining the Space or a full rendered document in memory.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use client::Client;

use super::render;
use crate::args::{ExportCommand, ExportFormat};
use crate::output::{self, ExportReceipt};
use crate::CliError;

mod collect;
mod jsonl;
mod markdown;
mod spool;

pub(super) async fn execute<W: Write>(
    client: &Client,
    command: ExportCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let mut output = ExportFile::create(&command.output)?;
    let counts = match command.format {
        ExportFormat::Jsonl => {
            jsonl::write(client, &command.space_id, command.since_ms, &mut output).await?
        }
        ExportFormat::Markdown => {
            markdown::write(client, &command.space_id, command.since_ms, &mut output).await?
        }
    };
    output.publish()?;
    let receipt = ExportReceipt {
        space_id: command.space_id.as_str(),
        output: &command.output,
        format: command.format.as_str(),
        tasks: counts.tasks,
        rounds: counts.rounds,
        links: counts.links,
        space_chat_messages: counts.messages,
        inbox_summaries: counts.inbox,
    };
    render(stdout, &receipt, json, |out| {
        output::export_receipt(out, &receipt)
    })
}

/// A private temporary file beside the destination, published atomically.
struct ExportFile {
    destination: String,
    parent: PathBuf,
    temporary: tempfile::NamedTempFile,
}

impl ExportFile {
    fn create(path: &str) -> Result<Self, CliError> {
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
        let temporary = tempfile::Builder::new()
            .prefix(".myrlet-export-")
            .tempfile_in(parent)
            .map_err(|error| {
                CliError::Runtime(format!(
                    "failed to create a temporary file beside {path}: {error}"
                ))
            })?;
        Ok(Self {
            destination: path.to_owned(),
            parent: parent.to_path_buf(),
            temporary,
        })
    }

    fn spool(&self) -> Result<spool::Spool, CliError> {
        spool::Spool::beside(&self.parent)
    }

    fn error(&self, error: io::Error) -> CliError {
        CliError::Runtime(format!("failed to write {}: {error}", self.destination))
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), CliError> {
        self.write_all(bytes).map_err(|error| self.error(error))
    }

    fn publish(mut self) -> Result<(), CliError> {
        self.flush().map_err(|error| self.error(error))?;
        let destination = self.destination;
        self.temporary
            .persist_noclobber(Path::new(&destination))
            .map_err(|error| {
                if error.error.kind() == io::ErrorKind::AlreadyExists {
                    CliError::Runtime(format!("output path already exists: {destination}"))
                } else {
                    CliError::Runtime(format!("failed to publish {destination}: {}", error.error))
                }
            })?;
        Ok(())
    }
}

impl Write for ExportFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.temporary.as_file_mut().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.temporary.as_file_mut().flush()
    }
}
