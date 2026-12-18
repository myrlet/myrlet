//! Human and `--json` rendering for `export`.

use std::io::{self, Write};

use serde::Serialize;

/// The compact receipt printed after one Space export.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReceipt<'a> {
    pub space_id: &'a str,
    pub output: &'a str,
    pub format: &'a str,
    pub tasks: usize,
    pub rounds: usize,
    pub links: usize,
    pub space_chat_messages: usize,
    pub inbox_summaries: usize,
}

/// Print the export receipt.
pub fn export_receipt<W: Write>(out: &mut W, receipt: &ExportReceipt<'_>) -> io::Result<()> {
    writeln!(out, "Space: {}", receipt.space_id)?;
    writeln!(out, "Output: {}", super::sanitize_terminal(receipt.output))?;
    writeln!(out, "Format: {}", receipt.format)?;
    writeln!(out, "Tasks: {}", receipt.tasks)?;
    writeln!(out, "Rounds: {}", receipt.rounds)?;
    writeln!(out, "Links: {}", receipt.links)?;
    writeln!(out, "Space Chat messages: {}", receipt.space_chat_messages)?;
    writeln!(out, "Inbox summaries: {}", receipt.inbox_summaries)
}
