//! Render untrusted Markdown as text, preserving the complete record in JSON mode.
use std::io::{self, Write};

use protocol::InboxMessage;

use super::{render, runtime};
use crate::output::{optional, sanitize_terminal};
use crate::CliError;

pub(super) async fn list<W: Write>(
    client: &client::Client,
    limit: Option<u8>,
    cursor: Option<String>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let page = client
        .list_messages(limit, cursor.as_deref())
        .await
        .map_err(runtime)?;
    render(stdout, &page, json, |out| {
        for item in &page.messages {
            let state = if item.read_at_ms.is_some() {
                "read"
            } else {
                "unread"
            };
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
                "message:{}  {state}  {}  {}",
                sanitize_terminal(&item.id),
                item.sender_worker_id,
                sanitize_terminal(&preview)
            )?;
        }
        if let Some(cursor) = &page.next_cursor {
            writeln!(out, "NextCursor: {}", sanitize_terminal(cursor))?;
        }
        Ok(())
    })
}

pub(super) fn message<W: Write>(
    out: &mut W,
    item: &InboxMessage,
    json: bool,
) -> Result<(), CliError> {
    render(out, item, json, |out| -> io::Result<()> {
        writeln!(out, "Message: message:{}", sanitize_terminal(&item.id))?;
        writeln!(out, "Sender: {}", item.sender_worker_id)?;
        writeln!(out, "Task: {}", optional(item.task_id.as_ref()))?;
        writeln!(out, "CreatedAtMs: {}", item.created_at_ms)?;
        writeln!(out, "UpdatedAtMs: {}", item.updated_at_ms)?;
        writeln!(out, "ReadAtMs: {}", optional(item.read_at_ms.as_ref()))?;
        writeln!(out, "\n{}", sanitize_terminal(&item.markdown))
    })
}
